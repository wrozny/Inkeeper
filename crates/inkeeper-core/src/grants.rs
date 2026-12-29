//! Folders of a server in which agents may work while the rest of it stays closed to them.

use crate::{
    arrange::is_inside,
    files::{self, Files, Problem},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// What agents may do in a folder. Each level includes those before it.
#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Level {
    #[default]
    Nothing,
    Read,
    /// Change text files with settings, but no programs and scripts, and delete nothing.
    Settings,
    /// Change, add and delete whatever is in it.
    Change,
}

impl<'a> Deserialize<'a> for Level {
    /// What this version does not know is no permission.
    fn deserialize<D: serde::Deserializer<'a>>(from: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(from)?;
        Ok(match value.as_str() {
            Some("read") => Self::Read,
            Some("settings") => Self::Settings,
            Some("change") => Self::Change,
            _ => Self::Nothing,
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Grant {
    /// Absolute, or from the home folder on with `~`.
    pub path: String,
    #[serde(default)]
    pub level: Level,
    /// What only a newer Inkeeper knows is kept.
    #[serde(flatten)]
    pub other: BTreeMap<String, serde_json::Value>,
}

/// Endings of files that hold settings. Whatever is not here could be run by something.
const SETTINGS: [&str; 14] = [
    "properties",
    "toml",
    "json",
    "json5",
    "jsonc",
    "yml",
    "yaml",
    "cfg",
    "conf",
    "config",
    "ini",
    "txt",
    "snbt",
    "md",
];

/// Settings that decide which programs are started, or that only the user may give.
const NOT_FOR_AGENTS: [&str; 4] = ["eula.txt", "spigot.yml", "package.json", "composer.json"];

/// Whether this is a file with settings that cannot make the server run something else.
fn is_setting(path: &[u8]) -> bool {
    let path = String::from_utf8_lossy(path).to_lowercase();
    let mut parts = path.rsplit('/');
    let name = parts.next().unwrap_or_default();
    let ending = name.rsplit_once('.').filter(|(stem, _)| !stem.is_empty());
    ending.is_some_and(|(_, ending)| SETTINGS.contains(&ending))
        // Java reads these as its command line.
        && !name.ends_with("args.txt")
        && !NOT_FOR_AGENTS.contains(&name)
        && !parts.any(|folder| matches!(folder, "libraries" | "versions" | "node_modules"))
}

/// What Inkeeper itself knows about a service. It decides what is started there.
fn is_ours(path: &[u8]) -> bool {
    let name = files::split(path).1;
    name.eq_ignore_ascii_case(b"inkeeper.json") || name.starts_with(b".inkeeper")
}

/// The folders as they really are on the server, without links in their paths.
pub struct Granted(Vec<(Vec<u8>, Level)>);

impl Granted {
    pub async fn find(files: &Files, home: &[u8], grants: &[Grant]) -> Result<Self, Problem> {
        let mut found = Vec::new();
        for grant in grants {
            match files.resolve(&absolute(grant.path.as_bytes(), home)).await {
                Ok(path) => found.push((path, grant.level)),
                Err(Problem::Gone(reason)) => return Err(Problem::Gone(reason)),
                // It is gone for now, so it allows nothing.
                Err(_) => {}
            }
        }
        Ok(Self(found))
    }

    /// The folder that is closest to a path decides. The path has to come from `Files::resolve`.
    fn level(&self, path: &[u8]) -> Level {
        let around = self.0.iter().filter(|grant| is_inside(path, &grant.0));
        let closest = around.max_by_key(|grant| grant.0.len());
        closest.map_or(Level::Nothing, |grant| grant.1)
    }

    pub fn may_read(&self, path: &[u8]) -> bool {
        self.level(path) >= Level::Read
    }

    /// Whether everything in a folder may be read, also in those inside of it with a level of their own.
    pub fn may_read_all(&self, path: &[u8]) -> bool {
        self.may_read(path) && self.all_inside(path, Level::Read)
    }

    pub fn may_write(&self, path: &[u8]) -> bool {
        !is_ours(path)
            && match self.level(path) {
                Level::Change => true,
                Level::Settings => is_setting(path),
                _ => false,
            }
    }

    /// Whether files can be put into this folder.
    pub fn may_add_to(&self, path: &[u8]) -> bool {
        self.level(path) >= Level::Change
    }

    /// Never one of the folders themselves, which would take the permission along.
    pub fn may_delete(&self, path: &[u8]) -> bool {
        self.level(path) >= Level::Change
            && !is_ours(path)
            && !self.0.iter().any(|grant| grant.0 == path)
            && self.all_inside(path, Level::Change)
    }

    fn all_inside(&self, path: &[u8], least: Level) -> bool {
        let mut inside = self.0.iter().filter(|grant| is_inside(&grant.0, path));
        inside.all(|grant| grant.1 >= least)
    }
}

/// A path as somebody writes it: absolute, or from the home folder on.
pub fn absolute(path: &[u8], home: &[u8]) -> Vec<u8> {
    let path = path.trim_ascii();
    let rest = match path {
        [b'/', ..] => return normal(path),
        [b'~'] => b"",
        [b'~', b'/', rest @ ..] => rest,
        rest => rest,
    };
    normal(&files::join(home, rest))
}

/// Without `.`, `..` and slashes that are not needed.
fn normal(path: &[u8]) -> Vec<u8> {
    let mut parts: Vec<&[u8]> = Vec::new();
    for part in path.split(|byte| *byte == b'/') {
        match part {
            b"" | b"." => {}
            b".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    [b"/", parts.join(&b'/').as_slice()].concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_plain() {
        for (written, meant) in [
            ("~", "/home/me"),
            ("", "/home/me"),
            ("a/./b/", "/home/me/a/b"),
            ("~/a/../../you", "/home/you"),
            ("/../../etc//nginx", "/etc/nginx"),
            ("/", "/"),
        ] {
            let path = absolute(written.as_bytes(), b"/home/me");
            assert_eq!(String::from_utf8(path).unwrap(), meant, "{written}");
        }
    }

    #[test]
    fn the_closest_folder_decides() {
        let granted = Granted(vec![
            (b"/srv".to_vec(), Level::Change),
            (b"/srv/game".to_vec(), Level::Settings),
            (b"/srv/secret".to_vec(), Level::Nothing),
            (b"/home/me/notes".to_vec(), Level::Read),
        ]);
        assert!(
            granted.may_read(b"/home/me/notes/a") && !granted.may_write(b"/home/me/notes/a.txt")
        );
        assert!(!granted.may_read(b"/home/me/notes2") && !granted.may_read(b"/home/me"));
        assert!(!granted.may_read(b"/srv/secret/a") && granted.may_read(b"/srv/x"));
        assert!(!granted.may_read_all(b"/srv") && granted.may_read_all(b"/srv/x"));
        assert!(granted.may_write(b"/srv/run.sh") && granted.may_delete(b"/srv/x"));
        // Neither the folder itself nor one with less permission inside of it.
        assert!(!granted.may_delete(b"/srv") && !granted.may_delete(b"/srv/game"));
        assert!(!granted.may_add_to(b"/srv/game") && granted.may_add_to(b"/srv/x"));
    }

    #[test]
    fn settings_start_no_programs() {
        let granted = Granted(vec![(b"/g".to_vec(), Level::Settings)]);
        for path in [
            "/g/server.properties",
            "/g/config/a b.toml",
            "/g/ops.json",
            "/g/CONFIG.YML",
        ] {
            assert!(granted.may_write(path.as_bytes()), "{path}");
        }
        for path in [
            "/g/start.sh",
            "/g/mods/a.jar",
            "/g/user_jvm_args.txt",
            "/g/libraries/x/unix_args.txt",
            "/g/libraries/x/a.json",
            "/g/eula.txt",
            "/g/spigot.yml",
            "/g/inkeeper.json",
            "/g/.inkeeper-files",
            "/g/server",
            "/g/.txt",
        ] {
            assert!(!granted.may_write(path.as_bytes()), "{path}");
        }
        let all = Granted(vec![(b"/g".to_vec(), Level::Change)]);
        assert!(!all.may_write(b"/g/inkeeper.json") && all.may_write(b"/g/start.sh"));
    }

    #[test]
    fn unknown_levels_allow_nothing() {
        let grant: Grant = serde_json::from_str(r#"{"path":"/a","level":"rule","new":1}"#).unwrap();
        assert_eq!(grant.level, Level::Nothing);
        assert!(serde_json::to_string(&grant).unwrap().contains("\"new\":1"));
    }
}
