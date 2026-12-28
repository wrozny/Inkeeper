//! One SSH connection to a server. Files, commands and terminals all use it.

use crate::{host_keys, servers::Server};
use russh::{
    client,
    keys::{
        self, PrivateKey, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate,
        agent::{AgentIdentity, client::AgentClient},
    },
};
use std::{
    borrow::Cow,
    io,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{net::TcpStream, sync::watch, time::timeout};

/// How long to wait for an answer of the server, and then for the whole login.
const ANSWER: Duration = Duration::from_secs(10);
const LOGIN: Duration = Duration::from_secs(20);

/// Why there is no connection. Each kind needs something else from the user.
#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    KeyFileMissing,
    /// The file is no private key, or cannot be read.
    KeyFileUnusable(String),
    PassphraseNeeded,
    PassphraseWrong,
    HostNotFound,
    /// No answer at all, which usually means a firewall or a wrong address.
    NoAnswer,
    /// The computer is there, but nothing listens on this port.
    Refused,
    /// The first connection: the user has to confirm the key of the server.
    HostKeyUnknown(Box<PublicKey>),
    /// The server has another key than before.
    HostKeyChanged(Box<PublicKey>),
    /// The server does not accept this user with this key.
    LoginRejected,
    Other(String),
}

impl Failure {
    /// Whether the same attempt can succeed later without the user doing anything.
    pub fn may_pass(&self) -> bool {
        matches!(
            self,
            Self::HostNotFound | Self::NoAnswer | Self::Refused | Self::Other(_)
        )
    }
}

pub struct Connection {
    handle: client::Handle<Client>,
    /// Ends when the connection does.
    closed: watch::Receiver<()>,
}

impl Connection {
    pub fn is_over(&self) -> bool {
        self.closed.has_changed().is_err()
    }

    /// Waits until the connection is gone, whoever ended it.
    pub async fn ended(&self) {
        while self.closed.clone().changed().await.is_ok() {}
    }

    /// A channel of its own for one more thing to do over this connection.
    pub(crate) async fn channel(&self) -> Result<russh::Channel<client::Msg>, russh::Error> {
        self.handle.channel_open_session().await
    }

    /// Tells the server goodbye.
    pub async fn close(&self) {
        let _ = self
            .handle
            .disconnect(russh::Disconnect::ByApplication, "", "")
            .await;
    }
}

struct Client {
    known: Vec<PublicKey>,
    /// The key the server has shown, when it is not a known one.
    stranger: Arc<Mutex<Option<PublicKey>>>,
    /// Dropped together with this handler, which is when the connection ends.
    _alive: watch::Sender<()>,
}

impl client::Handler for Client {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        shown: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let PublicKeyOrCertificate::PublicKey { key, .. } = shown else {
            return Ok(false);
        };
        if self
            .known
            .iter()
            .any(|known| known.key_data() == key.key_data())
        {
            return Ok(true);
        }
        *self.stranger.lock().unwrap() = Some(key.clone());
        Ok(false)
    }
}

/// Connects and logs in. `passphrase` opens an encrypted key; without one the SSH agent of Windows
/// is asked first.
pub async fn connect(server: &Server, passphrase: Option<&str>) -> Result<Connection, Failure> {
    let key = read_key(&server.key, passphrase)?;
    let stream = reach(&server.host, server.port).await?;

    let known = host_keys::known(&server.host, server.port);
    let first_time = known.is_empty();
    let mut config = client::Config::default();
    config.keepalive_interval = Some(Duration::from_secs(15));
    config.keepalive_max = 3;
    config.nodelay = true;
    // A server has several keys. It has to show one of a kind that is known, otherwise it would look
    // like a stranger.
    let mut kinds = config.preferred.key.to_vec();
    kinds.sort_by_key(|kind| {
        !known
            .iter()
            .any(|key| host_keys::same_kind(&key.algorithm(), kind))
    });
    config.preferred.key = Cow::Owned(kinds);

    let stranger = Arc::new(Mutex::new(None));
    let (alive, closed) = watch::channel(());
    let client = Client {
        known,
        stranger: stranger.clone(),
        _alive: alive,
    };
    let login = async {
        let mut handle = match client::connect_stream(Arc::new(config), stream, client).await {
            Ok(handle) => handle,
            Err(error) => {
                return Err(match stranger.lock().unwrap().take() {
                    Some(key) if first_time => Failure::HostKeyUnknown(key.into()),
                    Some(key) => Failure::HostKeyChanged(key.into()),
                    None => Failure::Other(error.to_string()),
                });
            }
        };
        log_in(&mut handle, &server.user, key).await?;
        Ok(Connection { handle, closed })
    };
    timeout(LOGIN, login)
        .await
        .unwrap_or(Err(Failure::NoAnswer))
}

/// A key that is ready to use, or the public half of one that only the agent can use.
enum Key {
    Open(Box<PrivateKey>),
    Locked(PublicKey),
}

fn read_key(path: &Path, passphrase: Option<&str>) -> Result<Key, Failure> {
    let text = std::fs::read_to_string(path).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => Failure::KeyFileMissing,
        // A key is text; anything else is some other file.
        _ => Failure::KeyFileUnusable(error.to_string()),
    })?;
    match keys::decode_secret_key(&text, passphrase) {
        Ok(key) => Ok(Key::Open(Box::new(key))),
        Err(_) if passphrase.is_some() => Err(Failure::PassphraseWrong),
        Err(error) => {
            let locked = matches!(error, keys::Error::KeyIsEncrypted)
                || PrivateKey::from_openssh(&text).is_ok_and(|key| key.is_encrypted());
            if !locked {
                return Err(Failure::KeyFileUnusable(error.to_string()));
            }
            // The public half is not encrypted in the format of OpenSSH. Others have it beside them.
            PrivateKey::from_openssh(&text)
                .map(|key| key.public_key().clone())
                .or_else(|_| keys::load_public_key(path.with_added_extension("pub")))
                .map(Key::Locked)
                .map_err(|_| Failure::PassphraseNeeded)
        }
    }
}

async fn reach(host: &str, port: u16) -> Result<TcpStream, Failure> {
    let addresses = match timeout(ANSWER, tokio::net::lookup_host((host, port))).await {
        Ok(Ok(addresses)) => addresses,
        Ok(Err(_)) => return Err(Failure::HostNotFound),
        Err(_) => return Err(Failure::NoAnswer),
    };
    let mut failure = Failure::HostNotFound;
    for address in addresses {
        failure = match timeout(ANSWER, TcpStream::connect(address)).await {
            Ok(Ok(stream)) => return Ok(stream),
            Ok(Err(error)) => match error.kind() {
                io::ErrorKind::ConnectionRefused => Failure::Refused,
                io::ErrorKind::TimedOut
                | io::ErrorKind::HostUnreachable
                | io::ErrorKind::NetworkUnreachable => Failure::NoAnswer,
                _ => Failure::Other(error.to_string()),
            },
            Err(_) => Failure::NoAnswer,
        };
    }
    Err(failure)
}

async fn log_in(handle: &mut client::Handle<Client>, user: &str, key: Key) -> Result<(), Failure> {
    let other = |error: russh::Error| Failure::Other(error.to_string());
    let hash = handle
        .best_supported_rsa_hash()
        .await
        .map_err(other)?
        .flatten();
    let result = match key {
        Key::Open(key) => {
            let key = PrivateKeyWithHashAlg::new(Arc::new(*key), hash);
            handle
                .authenticate_publickey(user, key)
                .await
                .map_err(other)?
        }
        Key::Locked(public) => {
            let Some(mut agent) = agent_with(&public).await else {
                return Err(Failure::PassphraseNeeded);
            };
            let hash = public.algorithm().is_rsa().then_some(hash).flatten();
            let signed = handle
                .authenticate_publickey_with(user, public, hash, &mut agent)
                .await;
            signed.map_err(|_| Failure::PassphraseNeeded)?
        }
    };
    if result.success() {
        Ok(())
    } else {
        Err(Failure::LoginRejected)
    }
}

#[cfg(windows)]
type AgentStream = tokio::net::windows::named_pipe::NamedPipeClient;
#[cfg(unix)]
type AgentStream = tokio::net::UnixStream;

/// The SSH agent of this computer, if it runs and has this key.
async fn agent_with(key: &PublicKey) -> Option<AgentClient<AgentStream>> {
    #[cfg(windows)]
    let connect = AgentClient::connect_named_pipe(r"\\.\pipe\openssh-ssh-agent");
    #[cfg(unix)]
    let connect = AgentClient::connect_env();
    let mut agent = timeout(Duration::from_secs(2), connect).await.ok()?.ok()?;
    let has_key = agent.request_identities().await.ok()?.iter().any(|identity| {
        matches!(identity, AgentIdentity::PublicKey { key: known, .. } if known.key_data() == key.key_data())
    });
    has_key.then_some(agent)
}
