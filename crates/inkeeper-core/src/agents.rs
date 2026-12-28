//! The agents that are using Inkeeper right now. Each MCP server tells it with a small file, which it
//! touches again and again, so that one that has crashed is not taken for present.

use crate::home;
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

/// How often an agent says that it is still there.
pub const EVERY: Duration = Duration::from_secs(5);
/// How long it may be silent.
const PATIENCE: Duration = Duration::from_secs(20);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Agent {
    /// As the program calls itself, for example `claude-code`.
    pub name: String,
    pub version: String,
    /// The server it has worked on last, or 0.
    pub server: u32,
}

fn folder() -> PathBuf {
    home::folder().join("agents")
}

fn own() -> PathBuf {
    folder().join(format!("{}.json", std::process::id()))
}

/// This process is an agent, or still is one.
pub fn announce(agent: &Agent) -> io::Result<()> {
    home::save(&own(), agent)
}

pub fn leave() {
    let _ = fs::remove_file(own());
}

/// The MCP server, which is installed next to the program that runs now.
pub fn program() -> PathBuf {
    let own = std::env::current_exe().unwrap_or_default();
    own.with_file_name(format!("inkeeper-mcp{}", std::env::consts::EXE_SUFFIX))
}

/// Registers it with Claude Code.
pub fn command(program: &Path) -> String {
    format!(
        "claude mcp add --scope user inkeeper -- \"{}\"",
        program.display()
    )
}

/// The entry that most other clients take in their settings.
pub fn entry(program: &Path) -> String {
    let program = program.display().to_string();
    let entry = serde_json::json!({
        "mcpServers": { "inkeeper": { "command": program, "args": [] } }
    });
    serde_json::to_string_pretty(&entry).expect("JSON of texts")
}

/// Those that are there, in the order in which they have started. Forgets the others.
pub fn present() -> Vec<Agent> {
    let mut found = Vec::new();
    for file in fs::read_dir(folder()).into_iter().flatten().flatten() {
        let about = file.metadata();
        let Ok(seen) = about
            .as_ref()
            .map_err(drop)
            .and_then(|m| m.modified().map_err(drop))
        else {
            continue;
        };
        let silent = SystemTime::now().duration_since(seen).unwrap_or_default();
        if silent > PATIENCE {
            let _ = fs::remove_file(file.path());
        } else if let Ok(agent) = fs::read(file.path())
            && let Ok(agent) = serde_json::from_slice::<Agent>(&agent)
        {
            let started = about.and_then(|m| m.created()).unwrap_or(seen);
            found.push((started, agent));
        }
    }
    found.sort_by_key(|(started, _)| *started);
    found.into_iter().map(|(_, agent)| agent).collect()
}
