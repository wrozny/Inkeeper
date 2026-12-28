//! Which servers an agent may use, and the connections to them.

use inkeeper_core::{
    connection::{Connection, Failure, connect},
    files::Files,
    servers::{self, Access, Server},
};
use std::{collections::HashMap, sync::Arc, time::Duration};
use tokio::sync::Mutex;

/// Connected to one server.
pub struct Link {
    server: Server,
    pub connection: Connection,
    pub files: Files,
    pub home: Vec<u8>,
}

type Place = Mutex<Option<Arc<Link>>>;

#[derive(Default)]
pub struct Links {
    /// Each server has its own lock, so that one that does not answer holds up only itself.
    open: Mutex<HashMap<u32, Arc<Place>>>,
}

const WHERE: &str = "The user can change that in Inkeeper: Settings, Agents.";

/// The servers agents may use at all, and how many others there are.
pub fn allowed() -> Result<(Vec<Server>, usize), String> {
    let all = servers::peek().map_err(|error| format!("Inkeeper's servers: {error}"))?;
    let count = all.servers.len();
    let open: Vec<Server> = (all.servers.into_iter())
        .filter(|server| server.agents > Access::None)
        .collect();
    let closed = count - open.len();
    Ok((open, closed))
}

/// The server with this name, if an agent may do this there. Asked before every single step, so
/// that a permission that is taken away ends at once.
pub fn find(name: &str, access: Access) -> Result<Server, String> {
    let (open, _) = allowed()?;
    // A server without a name is shown with its address.
    let mut same = (open.iter()).filter(|server| shown(server).eq_ignore_ascii_case(name.trim()));
    let server = match (same.next(), same.next()) {
        (Some(server), None) => server,
        (Some(_), Some(_)) => {
            return Err(format!(
                "Several servers are called {name}. Ask the user to rename one."
            ));
        }
        _ => {
            let names: Vec<&str> = open.iter().map(shown).collect();
            return Err(if names.is_empty() {
                format!("You may not use any server yet. {WHERE}")
            } else {
                format!(
                    "There is no server {name} for you. There are: {}",
                    names.join(", ")
                )
            });
        }
    };
    if server.agents < access {
        return Err(format!("On {name} you may only read. {WHERE}"));
    }
    Ok(server.clone())
}

/// Waits until the user takes this permission away, and tells the agent so. What is going on ends then
/// as well.
pub async fn taken_away(id: u32, access: Access) -> String {
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
        // A list that cannot be read right now is no answer.
        if let Ok(all) = servers::peek()
            && all.get(id).is_none_or(|server| server.agents < access)
        {
            return format!(
                "The user has taken the permission away, so this was stopped halfway. {WHERE}"
            );
        }
    }
}

pub fn shown(server: &Server) -> &str {
    if server.name.is_empty() {
        &server.host
    } else {
        &server.name
    }
}

impl Links {
    /// The connection to a server, a new one if there is none.
    pub async fn get(&self, server: &Server) -> Result<Arc<Link>, String> {
        let place = self.open.lock().await.entry(server.id).or_default().clone();
        let mut link = place.lock().await;
        let same = |old: &Server| {
            (&old.host, old.port, &old.user, &old.key)
                == (&server.host, server.port, &server.user, &server.key)
        };
        if let Some(link) = &*link
            && !link.connection.is_over()
            && same(&link.server)
        {
            return Ok(link.clone());
        }
        let connection = connect(server, None).await.map_err(explain)?;
        let files = Files::open(&connection).await;
        let files = files.map_err(|problem| format!("No access to files: {problem:?}"))?;
        let home = files.home().await;
        let home = home.map_err(|problem| format!("No home folder: {problem:?}"))?;
        let new = Arc::new(Link {
            server: server.clone(),
            connection,
            files,
            home,
        });
        *link = Some(new.clone());
        Ok(new)
    }

    pub async fn close(&self) {
        for link in self.open.lock().await.values() {
            if let Ok(link) = link.try_lock()
                && let Some(link) = &*link
            {
                link.connection.close().await;
            }
        }
    }
}

fn explain(failure: Failure) -> String {
    match failure {
        Failure::KeyFileMissing => "The file with the private key is gone.".into(),
        Failure::KeyFileUnusable(reason) => format!("The private key cannot be used: {reason}"),
        // It is never stored, and an agent must not get to know it.
        Failure::PassphraseNeeded | Failure::PassphraseWrong => {
            "The private key has a passphrase, and Inkeeper stores none. Ask the user to add the \
             key to the SSH agent of the system with `ssh-add`. Do not ask for the passphrase."
                .into()
        }
        Failure::HostNotFound => "There is no computer with this address.".into(),
        Failure::NoAnswer => "The server does not answer.".into(),
        Failure::Refused => "Nothing listens on this port of the server.".into(),
        Failure::HostKeyUnknown(_) => {
            "Nobody has confirmed the key of this server yet. Ask the user to connect once in the \
             window of Inkeeper."
                .into()
        }
        Failure::HostKeyChanged(_) => {
            "The server has another key than before, so it may be another computer. Stop, and ask \
             the user to look at it in the window of Inkeeper."
                .into()
        }
        Failure::LoginRejected => "The server does not accept this user with this key.".into(),
        Failure::Other(reason) => format!("No connection: {reason}"),
    }
}
