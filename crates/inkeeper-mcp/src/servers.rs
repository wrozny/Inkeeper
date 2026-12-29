//! Which servers an agent may use, and the connections to them.

use inkeeper_core::{
    connection::{Connection, Failure, connect},
    files::{self, Files, Problem},
    grants::{Granted, Level, absolute},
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

/// What a tool needs.
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
pub enum Need {
    Nothing,
    Read,
    Write,
    /// The whole server.
    Everything,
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

/// Whether a tool with this need can be of use on a server. With folders only, each path is checked
/// as well, see `Reach`, and a command could go anywhere.
fn permits(server: &Server, need: Need) -> bool {
    match need {
        Need::Nothing => true,
        Need::Read => server.agents > Access::None,
        Need::Write => matches!(server.agents, Access::Folders | Access::Full),
        Need::Everything => server.agents == Access::Full,
    }
}

/// The server with this name, if an agent may do this there. Asked before every single step, so
/// that a permission that is taken away ends at once.
pub fn find(name: &str, need: Need) -> Result<Server, String> {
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
    if !permits(server, need) {
        return Err(if server.agents == Access::Folders {
            format!(
                "On {name} you may only work in some folders, so there are no commands. {WHERE}"
            )
        } else {
            format!("On {name} you may only read. {WHERE}")
        });
    }
    Ok(server.clone())
}

/// Waits until the user takes this permission away, and tells the agent so. What is going on ends then
/// as well.
pub async fn taken_away(before: &Server, need: Need) -> String {
    let still = |now: &Server| {
        let same = (now.agents, &now.agent_folders) == (before.agents, &before.agent_folders);
        permits(now, need) && (now.agents != Access::Folders || same)
    };
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
        // A list that cannot be read right now is no answer.
        if let Ok(all) = servers::peek()
            && !all.get(before.id).is_some_and(still)
        {
            return format!(
                "The user has taken the permission away or changed it, so this was stopped halfway. {WHERE}"
            );
        }
    }
}

/// Where an agent may work on a server during one call.
pub enum Reach {
    Whole,
    Folders { granted: Granted, names: String },
}

impl Reach {
    pub async fn find(server: &Server, link: &Link) -> Result<Self, String> {
        if server.agents != Access::Folders {
            return Ok(Self::Whole);
        }
        let granted = Granted::find(&link.files, &link.home, &server.agent_folders).await;
        Ok(Self::Folders {
            granted: granted.map_err(|why| format!("The connection is lost: {why:?}"))?,
            names: folders(server),
        })
    }

    /// The path to work with, if the folders allow it. It is without links then, so that none leads
    /// out of them.
    pub async fn check(
        &self,
        link: &Link,
        path: Vec<u8>,
        may: impl Fn(&Granted, &[u8]) -> bool,
    ) -> Result<Vec<u8>, String> {
        let Self::Folders { granted, names } = self else {
            return Ok(path);
        };
        let path = absolute(&path, &link.home);
        let real = link.files.resolve(&path).await;
        Self::judge(granted, names, &path, real, may)
    }

    /// The same for a file or link itself, whatever it leads to.
    pub async fn check_itself(
        &self,
        link: &Link,
        path: Vec<u8>,
        may: impl Fn(&Granted, &[u8]) -> bool,
    ) -> Result<Vec<u8>, String> {
        let Self::Folders { granted, names } = self else {
            return Ok(path);
        };
        let path = absolute(&path, &link.home);
        let (folder, name) = files::split(&path);
        let real = link.files.resolve(folder).await;
        let real = real.map(|folder| files::join(&folder, name));
        Self::judge(granted, names, &path, real, may)
    }

    fn judge(
        granted: &Granted,
        names: &str,
        path: &[u8],
        real: Result<Vec<u8>, Problem>,
        may: impl Fn(&Granted, &[u8]) -> bool,
    ) -> Result<Vec<u8>, String> {
        let path = String::from_utf8_lossy(path);
        match real {
            Ok(real) if may(granted, &real) => Ok(real),
            Ok(real) if granted.may_read(&real) => Err(format!(
                "You may look at {path}, but not do this with it. You may: {names}. {WHERE}"
            )),
            Err(Problem::Gone(reason)) => Err(format!("The connection is lost: {reason}")),
            // Nobody learns here what there is in other places.
            _ => Err(format!(
                "{path} is not there or not in a folder you may use. You may: {names}. {WHERE}"
            )),
        }
    }

    pub fn is_whole(&self) -> bool {
        matches!(self, Self::Whole)
    }
}

/// The folders an agent may use, and for what.
pub fn folders(server: &Server) -> String {
    let all: Vec<String> = (server.agent_folders.iter())
        .map(|grant| {
            let may = match grant.level {
                Level::Nothing => "nothing",
                Level::Read => "read",
                Level::Settings => "read, and write text files with settings",
                Level::Change => "read, write, upload and delete",
            };
            format!("in {} {may}", grant.path)
        })
        .collect();
    if all.is_empty() {
        "nothing, because the user has chosen no folder yet".into()
    } else {
        all.join("; ")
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
