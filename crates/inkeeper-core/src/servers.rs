//! The servers the user has defined. No secrets: of a private key only the path is stored.

use crate::{
    grants::Grant,
    home::{self, Loaded},
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, io, path::PathBuf};

/// What agents may do on a server. Only the user can change it, in the settings of the window.
#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Access {
    #[default]
    None,
    /// Only what the folders in `Server::agent_folders` allow.
    Folders,
    /// Look at files and download them.
    Read,
    /// Everything the user of the server may do.
    Full,
}

impl<'a> Deserialize<'a> for Access {
    /// What this version does not know is no permission.
    fn deserialize<D: serde::Deserializer<'a>>(from: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(from)?;
        Ok(match value.as_str() {
            Some("folders") => Self::Folders,
            Some("read") => Self::Read,
            Some("full") => Self::Full,
            _ => Self::None,
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Server {
    pub id: u32,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub key: PathBuf,
    #[serde(default)]
    pub agents: Access,
    /// They stay when the user allows more or nothing, to be there again afterwards.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agent_folders: Vec<Grant>,
    /// What only a newer Inkeeper knows is kept.
    #[serde(flatten)]
    pub other: BTreeMap<String, serde_json::Value>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Servers {
    pub servers: Vec<Server>,
    /// The server that was used last. The app connects to it when it starts.
    pub last: u32,
    #[serde(flatten)]
    pub other: BTreeMap<String, serde_json::Value>,
}

fn path() -> PathBuf {
    home::folder().join("servers.json")
}

pub fn load() -> io::Result<Loaded<Servers>> {
    home::load(&path())
}

/// Only looks, for agents: an unreadable file is left to the window, which tells the user.
pub fn peek() -> io::Result<Servers> {
    match std::fs::read(path()) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Servers::default()),
        Err(error) => Err(error),
    }
}

pub fn save(servers: &Servers) -> io::Result<()> {
    home::save(&path(), servers)
}

impl Servers {
    pub fn get(&self, id: u32) -> Option<&Server> {
        self.servers.iter().find(|server| server.id == id)
    }

    /// The server to start with: the one used last, or the first one if that is gone.
    pub fn current(&self) -> Option<&Server> {
        self.get(self.last).or(self.servers.first())
    }

    /// Adds a server without an id, or replaces the one with the same id. Returns the id.
    pub fn put(&mut self, mut server: Server) -> u32 {
        if let Some(old) = self.servers.iter_mut().find(|old| old.id == server.id) {
            server.other = std::mem::take(&mut old.other);
            server.agents = old.agents;
            server.agent_folders = std::mem::take(&mut old.agent_folders);
            *old = server;
            return old.id;
        }
        server.id = self
            .servers
            .iter()
            .map(|server| server.id)
            .max()
            .unwrap_or(0)
            + 1;
        let id = server.id;
        self.servers.push(server);
        id
    }

    pub fn remove(&mut self, id: u32) {
        self.servers.retain(|server| server.id != id);
    }
}
