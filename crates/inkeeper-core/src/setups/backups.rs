//! Copies of whole Minecraft servers, with their worlds. They lie in `~/minecraft/backups`, each named after
//! the folder of its server and the day. An update leaves one behind, and the user can make more.

use super::{
    minecraft::{self, About, Failure, Minecraft, Site, State, Step, draft_name, home, written},
    script,
};
use crate::{command, connection::Connection, transfer::Progress};
use std::sync::atomic::Ordering;

#[derive(Clone, Debug, PartialEq)]
pub struct Backup {
    pub folder: String,
    /// The day, with the time if it is known. Earlier versions have not noted it.
    pub when: String,
    /// In bytes.
    pub size: u64,
    pub about: About,
}

/// The copies of the server in this folder, the newest first. Without a folder they are those whose
/// server is gone.
pub async fn list(connection: &Connection, folder: &str) -> Result<Vec<Backup>, Failure> {
    let output = run(connection, script::COPIES_LIST, &[folder], "").await?;
    let mut found: Vec<_> = output.lines().filter_map(read).collect();
    found.sort_by(|a, b| b.0.cmp(&a.0));
    Ok(found.into_iter().map(|one| one.1).collect())
}

/// With what tells the order: the day and the number on that day.
fn read(line: &str) -> Option<((String, u32), Backup)> {
    let mut parts = line.strip_prefix("copy ")?.splitn(6, '\t');
    let mut next = || parts.next();
    let (size, day, number) = (next()?.parse::<u64>().ok()?, next()?, next()?);
    let (time, folder, about) = (next()?, next()?, next()?);
    let number = number.parse().unwrap_or(0);
    let when = match number {
        _ if time.starts_with(day) => time.to_owned(),
        0 | 1 => day.to_owned(),
        // What tells it from the others of the day.
        number => format!("{day} ({number})"),
    };
    let backup = Backup {
        folder: folder.to_owned(),
        when,
        size: size * 1024,
        about: serde_json::from_str(about).ok()?,
    };
    Some(((day.to_owned(), number), backup))
}

/// Copies a server as it is now. While it runs, it only stops writing for that time. Dropping this leaves
/// nothing behind.
pub async fn make(
    connection: &Connection,
    server: &Minecraft,
    progress: &Progress,
) -> Result<(), Failure> {
    let base = format!("{}/minecraft", home(connection).await?);
    let site = Site {
        connection,
        progress,
        key: "",
        draft: format!("{base}/{}", draft_name()),
    };
    progress.step.store(Step::Copy as u32, Ordering::Relaxed);
    // The user may have changed it a moment ago.
    let kept = minecraft::look(connection).await?;
    let kept = kept.servers.iter().find(|one| one.folder == server.folder);
    let kept = kept.unwrap_or(server).about.copies.to_string();
    site.run("begin", &[], &[]).await?;
    let made = site.run("backup", &[&server.folder, &kept], &[]).await;
    if made.is_err() {
        let _ = site.run("drop", &[], &[]).await;
    }
    made.map(drop)
}

/// Puts a copy in the place of the server, which becomes a copy itself. What the world outside knows about it
/// stays: its port, and how many copies are kept. Returns why it does not start any more, if it ran before.
pub async fn restore(
    connection: &Connection,
    server: &Minecraft,
    backup: &Backup,
) -> Result<Option<String>, Failure> {
    if server.state != State::Off {
        minecraft::switch(connection, &server.folder, false).await?;
    }
    let about = About {
        port: server.about.port,
        copies: server.about.copies,
        ..backup.about.clone()
    };
    let port = about.port.to_string();
    let arguments = [&server.folder, &backup.folder, &port].map(String::as_str);
    let restored = run(connection, script::RESTORE, &arguments, &written(&about)?).await;
    // Whether it is the copy or still the old one.
    let mut problem = None;
    if server.state != State::Off
        && let Err(failure) = minecraft::switch(connection, &server.folder, true).await
    {
        problem = Some(match failure {
            Failure::Other(reason) => reason,
            failure => format!("{failure:?}"),
        });
    }
    restored.map(|_| problem)
}

pub async fn delete(connection: &Connection, backup: &str) -> Result<(), Failure> {
    let deleted = run(connection, script::DELETE_COPY, &[backup], "").await;
    deleted.map(drop)
}

/// Keeps no more than this many copies of a server from now on, 0 for all of them. The oldest go at once.
pub async fn keep(connection: &Connection, server: &Minecraft, most: u32) -> Result<(), Failure> {
    let about = About {
        copies: most,
        ..server.about.clone()
    };
    let most = most.to_string();
    let arguments = [&server.folder, &most].map(String::as_str);
    let kept = run(
        connection,
        script::KEEP_COPIES,
        &arguments,
        &written(&about)?,
    )
    .await;
    kept.map(drop)
}

/// `about` is what `inkeeper.json` will say.
async fn run(
    connection: &Connection,
    program: &str,
    arguments: &[&str],
    about: &str,
) -> Result<String, Failure> {
    let program = [script::RUNNING, script::COPIES, program].concat();
    let arguments: Vec<_> = arguments.iter().map(|one| one.as_bytes()).collect();
    let line = command::script(&program, &arguments);
    let output = command::run(connection, &line, Some(about.as_bytes()), command::LIMIT).await?;
    if output.status == Some(0) && !output.cut {
        return Ok(String::from_utf8_lossy(&output.out).into_owned());
    }
    let said = String::from_utf8_lossy(&output.errors);
    Err(Failure::Other(said.trim().to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_in_their_order() {
        let about = r#"{"setup":"minecraft","name":"X","kind":"paper","game":"1.20.1"}"#;
        let line = |day: &str, number: u32, time: &str| {
            format!("copy 2\t{day}\t{number}\t{time}\t/home/a/minecraft/backups/x\t{about}")
        };
        let (key, first) = read(&line("2026-12-31", 10, "2026-12-31 14:05")).unwrap();
        assert_eq!(
            (first.when.as_str(), first.size),
            ("2026-12-31 14:05", 2048)
        );
        let (other, second) = read(&line("2026-12-31", 9, "")).unwrap();
        assert_eq!(second.when, "2026-12-31 (9)");
        assert!(key > other);
        assert!(read("copy 2\t2026-12-31\t1\t\t/x\tbroken").is_none());
    }
}
