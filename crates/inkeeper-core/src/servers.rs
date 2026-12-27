//! The servers the user has defined. No secrets: of a private key only the path is stored.

use crate::home::{self, Loaded};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, io, path::PathBuf};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Server {
    pub id: u32,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub key: PathBuf,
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
