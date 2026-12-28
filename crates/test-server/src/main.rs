//! `test-server <port> <host key file> <public key file of the only user> [folder] [delay in ms]`
//!
//! Listens on this computer only and prints `ready` once it does. The user is called `ubuntu`.
//! The folder plays the file system, see `files.rs`.

mod files;
mod shell;

use russh::{
    ChannelId,
    keys::{self, PublicKey},
    server::{self, Auth, Msg, Server as _, Session, VerifiedPublicKey},
};
use std::{collections::HashMap, net::SocketAddr, path::PathBuf, sync::Arc, time::Duration};
use tokio::{net::TcpListener, sync::Mutex};

#[derive(Clone)]
struct TestServer {
    user_key: PublicKey,
    folder: Option<PathBuf>,
    delay: Duration,
    channels: Arc<Mutex<HashMap<ChannelId, russh::Channel<Msg>>>>,
    /// Those that are a terminal, with their size.
    terminals: Arc<Mutex<HashMap<ChannelId, (u32, u32)>>>,
}

impl server::Server for TestServer {
    type Handler = Self;

    fn new_client(&mut self, _: Option<SocketAddr>) -> Self {
        Self {
            channels: Arc::default(),
            terminals: Arc::default(),
            ..self.clone()
        }
    }
}

impl server::Handler for TestServer {
    type Error = russh::Error;

    async fn auth_publickey(
        &mut self,
        user: &str,
        key: VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        let welcome = user == "ubuntu" && key.public_key.key_data() == self.user_key.key_data();
        Ok(if welcome {
            Auth::Accept
        } else {
            Auth::reject()
        })
    }

    async fn channel_open_session(
        &mut self,
        channel: russh::Channel<Msg>,
        reply: server::ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        self.channels.lock().await.insert(channel.id(), channel);
        reply.accept().await;
        Ok(())
    }

    async fn exec_request(
        &mut self,
        id: ChannelId,
        command: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let Some((channel, root)) = self.take(id).await else {
            return session.channel_failure(id);
        };
        session.channel_success(id)?;
        let command = String::from_utf8_lossy(command).into_owned();
        let terminal = self.terminals.lock().await.contains_key(&id);
        tokio::spawn(shell::run(channel, command, root, terminal));
        Ok(())
    }

    async fn pty_request(
        &mut self,
        id: ChannelId,
        _: &str,
        columns: u32,
        lines: u32,
        _: u32,
        _: u32,
        _: &[(russh::Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.terminals.lock().await.insert(id, (columns, lines));
        session.channel_success(id)
    }

    async fn shell_request(
        &mut self,
        id: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let Some((channel, root)) = self.take(id).await else {
            return session.channel_failure(id);
        };
        session.channel_success(id)?;
        let size = self.terminals.lock().await.get(&id).copied();
        let (columns, lines) = size.unwrap_or_default();
        let command = format!("echo welcome {columns}x{lines}; exec sh");
        tokio::spawn(shell::run(channel, command, root, true));
        Ok(())
    }

    async fn subsystem_request(
        &mut self,
        id: ChannelId,
        name: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let channel = self.channels.lock().await.remove(&id);
        let (Some(channel), Some(root), "sftp") = (channel, self.folder.clone(), name) else {
            return session.channel_failure(id);
        };
        session.channel_success(id)?;
        let files = files::Files {
            root,
            delay: self.delay,
            open: HashMap::new(),
            reading: HashMap::new(),
        };
        russh_sftp::server::run(channel.into_stream(), files).await;
        Ok(())
    }
}

/// Runs a command as a server would, see `shell.rs`.
impl TestServer {
    async fn take(&self, id: ChannelId) -> Option<(russh::Channel<Msg>, PathBuf)> {
        let channel = self.channels.lock().await.remove(&id)?;
        Some((channel, self.folder.clone()?))
    }
}

#[tokio::main]
async fn main() {
    let arguments: Vec<_> = std::env::args().skip(1).collect();
    let [port, host_key, user_key, more @ ..] = arguments.as_slice() else {
        panic!("expected port, host key and user key")
    };
    let mut config = server::Config::default();
    config.keys = vec![keys::load_secret_key(host_key, None).expect("host key")];
    config.auth_rejection_time = Duration::from_millis(100);
    config.auth_rejection_time_initial = Some(Duration::ZERO);
    let mut server = TestServer {
        user_key: keys::load_public_key(user_key).expect("user key"),
        folder: more.first().map(PathBuf::from),
        delay: Duration::from_millis(more.get(1).map_or(0, |ms| ms.parse().expect("delay"))),
        channels: Arc::default(),
        terminals: Arc::default(),
    };
    let socket = TcpListener::bind(("127.0.0.1", port.parse().expect("port")))
        .await
        .expect("free port");
    println!("ready");
    server
        .run_on_socket(Arc::new(config), &socket)
        .await
        .expect("server");
}
