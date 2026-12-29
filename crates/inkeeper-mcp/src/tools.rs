//! What an agent can do.

use crate::servers::{self, Link, Links, Need, Reach};
use inkeeper_core::{
    command,
    edit::{self, Format, NotOpened, NotSaved, Rights},
    files::{Entry, Problem, join, split},
    grants::Granted,
    remove::{self, remove},
    servers::Access,
    transfer::{self, Links as Follow, Progress, download},
    upload::{self, upload},
};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// Longer answers would fill the context of an agent.
const ROOM: usize = 40_000;
const FILES: usize = 500;

type Answer = Result<String, String>;

#[derive(Default)]
pub struct Tools {
    links: Links,
}

/// The arguments of a call, with messages an agent can act on.
struct Arguments<'a>(&'a Value);

impl Arguments<'_> {
    fn text(&self, name: &str) -> Result<&str, String> {
        self.0[name]
            .as_str()
            .ok_or_else(|| format!("`{name}` is missing, or is no text"))
    }

    fn number(&self, name: &str, otherwise: u64) -> Result<u64, String> {
        match &self.0[name] {
            Value::Null => Ok(otherwise),
            value => value
                .as_u64()
                .ok_or_else(|| format!("`{name}` has to be a whole number")),
        }
    }

    fn yes(&self, name: &str) -> bool {
        self.0[name].as_bool().unwrap_or_default()
    }
}

/// Every tool with the permission it needs. The only list of them, so none can be without one.
fn need(tool: &str) -> Option<Need> {
    Some(match tool {
        "list_servers" => Need::Nothing,
        "list_files" | "read_file" | "download" => Need::Read,
        "write_file" | "edit_file" | "upload" | "delete" => Need::Write,
        "run_command" => Need::Everything,
        _ => return None,
    })
}

pub fn definitions() -> Value {
    let text = |about: &str| json!({ "type": "string", "description": about });
    let number = |about: &str| json!({ "type": "integer", "minimum": 1, "description": about });
    let yes = |about: &str| json!({ "type": "boolean", "description": about });
    let tool = |name: &str, about: &str, mut properties: Value, needed: &[&str]| {
        let mut required = needed.to_vec();
        if need(name) != Some(Need::Nothing) {
            properties["server"] = text("Name from list_servers");
            required.insert(0, "server");
        }
        let reads = need(name) < Some(Need::Write);
        json!({
            "name": name,
            "description": about,
            "inputSchema": {
                "type": "object",
                "properties": properties,
                "required": required,
                "additionalProperties": false,
            },
            "annotations": {
                "readOnlyHint": reads && name != "download",
                "destructiveHint": !reads && name != "upload",
                "openWorldHint": true,
            },
        })
    };
    let path = || text("Absolute, or from the home folder on");
    json!([
        tool(
            "list_servers",
            "The servers you may use, and what you may do there.",
            json!({}),
            &[]
        ),
        tool(
            "list_files",
            "What is in a folder of a server.",
            json!({ "path": text("Absolute, or from the home folder on. Without it the home folder") }),
            &[]
        ),
        tool(
            "read_file",
            "The text of a file on a server, up to 1 MB. Long ones come in parts.",
            json!({ "path": path(), "first_line": number("Where to start, 1 without it"),
                "lines": number("How many at most, 1000 without it") }),
            &["path"]
        ),
        tool(
            "edit_file",
            "Replaces a piece of text in a file on a server and keeps the rest as it is, line ends \
            included.",
            json!({ "path": path(), "old": text("Exactly as in the file, and only once in it"),
                "new": text("What takes its place"), "all": yes("Replace it everywhere instead of once") }),
            &["path", "old", "new"]
        ),
        tool(
            "write_file",
            "Writes a whole text file on a server. A new one, unless `overwrite` is set.",
            json!({ "path": path(), "text": text("The whole content"),
                "overwrite": yes("Replace the file that is there") }),
            &["path", "text"]
        ),
        tool(
            "delete",
            "Deletes a file, or a folder with everything in it. There is no way back.",
            json!({ "path": path() }),
            &["path"]
        ),
        tool(
            "run_command",
            "Runs a command in the shell of the user on a server. Tells its exit status and output.",
            json!({ "command": text("One line or a script"), "folder": text("Where to run it, the home folder without it"),
                "seconds": number("How long to wait at most, 60 without it, up to 600") }),
            &["command"]
        ),
        tool(
            "download",
            "Copies a file or a folder from a server into a folder of this computer. Replaces nothing.",
            json!({ "path": path(), "to": text("Absolute path of a folder on this computer") }),
            &["path", "to"]
        ),
        tool(
            "upload",
            "Copies a file or a folder of this computer into a folder of a server. Replaces nothing.",
            json!({ "from": text("Absolute path on this computer"), "folder": text("The folder on the server") }),
            &["from", "folder"]
        ),
    ])
}

impl Tools {
    /// None for a tool that does not exist. `worked_on` gets to know the server.
    pub async fn call(
        &self,
        name: &str,
        arguments: &Value,
        worked_on: impl Fn(u32),
    ) -> Option<Answer> {
        let need = need(name)?;
        Some(self.work(name, need, Arguments(arguments), worked_on).await)
    }

    async fn work(
        &self,
        name: &str,
        need: Need,
        arguments: Arguments<'_>,
        worked_on: impl Fn(u32),
    ) -> Answer {
        if name == "list_servers" {
            return list_servers();
        }
        let server = servers::find(arguments.text("server")?, need)?;
        worked_on(server.id);
        let work = async {
            let link = self.links.get(&server).await?;
            let reach = Reach::find(&server, &link).await?;
            match name {
                "list_files" => list_files(&link, &reach, &arguments).await,
                "read_file" => read_file(&link, &reach, &arguments).await,
                "edit_file" => edit_file(&link, &reach, &arguments).await,
                "write_file" => write_file(&link, &reach, &arguments).await,
                "delete" => delete(&link, &reach, &arguments).await,
                "run_command" => run_command(&link, &arguments).await,
                "download" => fetch(&link, &reach, &arguments).await,
                _ => send(&link, &reach, &arguments).await,
            }
        };
        tokio::select! {
            answer = work => answer,
            why = servers::taken_away(&server, need) => Err(why),
        }
    }

    pub async fn close(&self) {
        self.links.close().await;
    }
}

fn list_servers() -> Answer {
    let (open, closed) = servers::allowed()?;
    let mut lines: Vec<String> = open
        .iter()
        .map(|server| {
            let may = match server.agents {
                Access::Full => "you may do everything".into(),
                Access::Folders => format!("you may: {}. No commands", servers::folders(server)),
                _ => "you may only read".into(),
            };
            let port = match server.port {
                22 => String::new(),
                port => format!(":{port}"),
            };
            let (name, user, host) = (servers::shown(server), &server.user, &server.host);
            format!("{name} – {user}@{host}{port}, {may}")
        })
        .collect();
    if open.is_empty() && closed == 0 {
        lines.push(
            "There is no server yet. The user adds servers in the window of Inkeeper.".into(),
        );
    } else if closed > 0 {
        lines.push(format!(
            "{closed} more that you may not use. The user can change that in Inkeeper: Settings, Agents."
        ));
    }
    Ok(lines.join("\n"))
}

/// A path as an agent writes it, on the server.
fn place(link: &Link, path: &str) -> Vec<u8> {
    let path = path.trim_end_matches('/');
    match path {
        "" => b"/".to_vec(),
        "~" | "." => link.home.clone(),
        path if path.starts_with('/') => path.into(),
        path => join(&link.home, path.trim_start_matches("~/").as_bytes()),
    }
}

fn readable(path: &[u8]) -> String {
    String::from_utf8_lossy(path).into_owned()
}

fn problem(path: &[u8], problem: &Problem) -> String {
    let path = readable(path);
    match problem {
        Problem::Denied => format!("No permission: {path}"),
        Problem::Missing => format!("Not found: {path}"),
        Problem::Other(reason) => format!("{path}: {reason}"),
        Problem::Gone(reason) => format!("The connection is lost: {reason}"),
    }
}

async fn list_files(link: &Link, reach: &Reach, arguments: &Arguments<'_>) -> Answer {
    let path = place(link, arguments.0["path"].as_str().unwrap_or("~"));
    let path = reach.check(link, path, Granted::may_read).await?;
    let mut entries = link
        .files
        .list(&path)
        .await
        .map_err(|p| problem(&path, &p))?;
    entries.sort_by(|a, b| (b.folder, &a.name).cmp(&(a.folder, &b.name)));
    let mut lines = vec![format!("{} – {} entries", readable(&path), entries.len())];
    lines.extend(entries.iter().take(FILES).map(|entry| {
        let name = readable(&entry.name);
        match entry {
            Entry {
                folder: true,
                link: true,
                ..
            } => format!("{name}/ (link)"),
            Entry { folder: true, .. } => format!("{name}/"),
            Entry { special: true, .. } => format!("{name} (special)"),
            Entry {
                link: true, size, ..
            } => format!("{name} (link, {size} bytes)"),
            Entry { size, .. } => format!("{name} ({size} bytes)"),
        }
    }));
    if entries.len() > FILES {
        lines.push(format!("… and {} more", entries.len() - FILES));
    }
    Ok(lines.join("\n"))
}

async fn open(link: &Link, path: &[u8]) -> Result<edit::Text, String> {
    edit::open(&link.files, path)
        .await
        .map_err(|why| match why {
            NotOpened::TooBig => format!("{} is larger than 1 MB", readable(path)),
            NotOpened::NoText => format!("{} is not a text in UTF-8", readable(path)),
            NotOpened::Server(why) => problem(path, &why),
        })
}

async fn read_file(link: &Link, reach: &Reach, arguments: &Arguments<'_>) -> Answer {
    let path = place(link, arguments.text("path")?);
    let path = reach.check(link, path, Granted::may_read).await?;
    let first = arguments.number("first_line", 1)?.max(1) as usize;
    let count = arguments.number("lines", 1000)?.max(1) as usize;
    let text = open(link, &path).await?.text;
    let all = text.lines().count();
    if first > all.max(1) {
        return Err(format!("The file has only {all} lines"));
    }
    let mut part = String::new();
    let mut last = first - 1;
    for line in text.split_inclusive('\n').skip(first - 1).take(count) {
        if part.len() + line.len() > ROOM {
            if part.is_empty() {
                // One endless line, as in minified files.
                part.push_str(&line[..line.floor_char_boundary(ROOM)]);
                part.push_str(" […]\n");
                last += 1;
            }
            break;
        }
        part.push_str(line);
        last += 1;
    }
    if first > 1 || last < all {
        let next = if last < all {
            format!(", go on with first_line {}", last + 1)
        } else {
            String::new()
        };
        part = format!("[Lines {first} to {last} of {all}{next}]\n{part}");
    }
    Ok(part)
}

fn not_saved(path: &[u8], why: NotSaved) -> String {
    let path = readable(path);
    match why {
        NotSaved::Changed => {
            format!("{path} was changed by somebody else just now. Read it again.")
        }
        NotSaved::Denied => format!("The user of this server may not write to {path}"),
        NotSaved::DiskFull => "The disk of the server is full".into(),
        NotSaved::Other(reason) => format!("{path}: {reason}"),
        NotSaved::Gone(reason) => {
            format!("The connection was lost, so {path} may or may not be saved: {reason}")
        }
        // Agents never save through sudo.
        NotSaved::PasswordNeeded | NotSaved::PasswordWrong | NotSaved::NoAdmin => {
            format!("No permission: {path}")
        }
    }
}

async fn edit_file(link: &Link, reach: &Reach, arguments: &Arguments<'_>) -> Answer {
    let path = place(link, arguments.text("path")?);
    let path = reach.check(link, path, Granted::may_write).await?;
    // The text comes with plain line ends, whatever the file has.
    let plain = |name| arguments.text(name).map(|text| text.replace("\r\n", "\n"));
    let (old, new) = (plain("old")?, plain("new")?);
    if old.is_empty() {
        return Err("`old` is empty".into());
    }
    let file = open(link, &path).await?;
    let count = file.text.matches(&old).count();
    let text = match count {
        0 => return Err("`old` is not in the file. Read the file and copy it exactly.".into()),
        1 => file.text.replacen(&old, &new, 1),
        _ if arguments.yes("all") => file.text.replace(&old, &new),
        _ => {
            return Err(format!(
                "`old` is in the file {count} times. Take more text around it, or set `all`."
            ));
        }
    };
    let bytes = edit::encode(&text, file.format);
    edit::save(
        &link.connection,
        &path,
        &bytes,
        Some(&file.version),
        &Rights::User,
    )
    .await
    .map_err(|why| not_saved(&path, why))?;
    Ok(format!("Replaced {count} in {}", readable(&path)))
}

async fn write_file(link: &Link, reach: &Reach, arguments: &Arguments<'_>) -> Answer {
    let path = place(link, arguments.text("path")?);
    let path = reach.check(link, path, Granted::may_write).await?;
    let text = arguments.text("text")?;
    let mut format = Format::default();
    match entry(link, &path).await {
        Ok(there) if there.folder => return Err(format!("{} is a folder", readable(&path))),
        Ok(_) if !arguments.yes("overwrite") => {
            return Err(format!(
                "{} exists already. Use edit_file, or set `overwrite`.",
                readable(&path)
            ));
        }
        Err(why) if !why.starts_with("Not found") => return Err(why),
        // An agent reads plain line ends, so it does not know what the file had.
        Ok(_) if !text.contains("\r\n") => {
            if let Ok(old) = edit::open(&link.files, &path).await {
                format = old.format;
            }
        }
        _ => {}
    }
    let bytes = edit::encode(text, format);
    edit::save(&link.connection, &path, &bytes, None, &Rights::User)
        .await
        .map_err(|why| not_saved(&path, why))?;
    Ok(format!(
        "Wrote {} bytes to {}",
        bytes.len(),
        readable(&path)
    ))
}

/// What the server knows about a file.
async fn entry(link: &Link, path: &[u8]) -> Result<Entry, String> {
    let (folder, name) = split(path);
    if name.is_empty() || name == b".." || name == b"." {
        return Err("This is no path of a file".into());
    }
    let entries = link
        .files
        .list(folder)
        .await
        .map_err(|p| problem(folder, &p))?;
    let found = entries.into_iter().find(|entry| entry.name == name);
    found.ok_or_else(|| problem(path, &Problem::Missing))
}

async fn delete(link: &Link, reach: &Reach, arguments: &Arguments<'_>) -> Answer {
    let path = place(link, arguments.text("path")?);
    let path = reach.check_itself(link, path, Granted::may_delete).await?;
    let about = entry(link, &path).await?;
    match remove(&link.files, &path, &about, &Progress::default()).await {
        Ok(()) => Ok(format!("Deleted {}", readable(&path))),
        Err(remove::Failure::Protected) => {
            Err(format!("The server needs {}, so it stays", readable(&path)))
        }
        Err(remove::Failure::Left {
            path,
            problem: why,
            count,
        }) => Err(format!(
            "{count} could not be deleted, the rest is gone. The first one: {}",
            problem(&path, &why)
        )),
        Err(remove::Failure::Gone(reason)) => Err(format!(
            "The connection was lost, so only a part may be deleted: {reason}"
        )),
    }
}

/// The start and the end of a long output, because errors are usually at the end.
fn shorten(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    if text.len() <= ROOM {
        return text.trim_end().to_owned();
    }
    let start = &text[..text.floor_char_boundary(ROOM / 4)];
    let end = &text[text.ceil_char_boundary(text.len() - ROOM * 3 / 4)..];
    let left_out = text.len() - start.len() - end.len();
    format!(
        "{start}\n[… {left_out} bytes left out …]\n{}",
        end.trim_end()
    )
}

async fn run_command(link: &Link, arguments: &Arguments<'_>) -> Answer {
    let command = arguments.text("command")?;
    let seconds = arguments.number("seconds", 60)?.clamp(1, 600);
    let folder = place(link, arguments.0["folder"].as_str().unwrap_or("~"));
    // The shell of the user runs it, in a folder that has to exist.
    let line = command::script(
        r#"cd -- "$1" || exit 1; exec "${SHELL:-/bin/sh}" -c "$2""#,
        &[&folder, command.as_bytes()],
    );
    let run = command::run(&link.connection, &line, Some(b""), command::LIMIT);
    let output = match tokio::time::timeout(Duration::from_secs(seconds), run).await {
        Ok(output) => output.map_err(|error| format!("The connection was lost: {error}"))?,
        Err(_) => {
            return Err(format!(
                "Still running after {seconds} s, so nobody waits for it any more. It may go on on the server."
            ));
        }
    };
    let status = match output.status {
        Some(status) => format!("Exit status {status}"),
        None => "Ended by a signal".into(),
    };
    let mut text = status;
    for (name, bytes) in [("Output", &output.out), ("Errors", &output.errors)] {
        if !bytes.is_empty() {
            text.push_str(&format!("\n\n{name}:\n{}", shorten(bytes)));
        }
    }
    if output.cut {
        text.push_str("\n\n[More than 1 MB came, the rest is dropped]");
    }
    Ok(text)
}

/// A path on this computer. Where this program was started is not where the agent thinks it is.
fn here(path: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(path);
    if path.is_absolute() {
        Ok(path)
    } else {
        Err(format!(
            "{} is not an absolute path on this computer",
            path.display()
        ))
    }
}

async fn fetch(link: &Link, reach: &Reach, arguments: &Arguments<'_>) -> Answer {
    let path = place(link, arguments.text("path")?);
    let path = reach.check(link, path, Granted::may_read_all).await?;
    let to = here(arguments.text("to")?)?;
    let about = entry(link, &path).await?;
    let follow = if reach.is_whole() {
        Follow::Files
    } else {
        Follow::None
    };
    let progress = Progress::default();
    let copied = download(&link.files, &path, &about, &to, follow, &progress).await;
    let copied = copied.map_err(|why| match why {
        transfer::Failure::Server(why) => problem(&path, &why),
        transfer::Failure::NoContent => format!("{} has no content", readable(&path)),
        transfer::Failure::DiskFull => "The disk of this computer is full".into(),
        transfer::Failure::Disk(reason) => format!("{}: {reason}", to.display()),
    })?;
    Ok(done(copied.path.display().to_string(), copied.skipped))
}

async fn send(link: &Arc<Link>, reach: &Reach, arguments: &Arguments<'_>) -> Answer {
    let from = here(arguments.text("from")?)?;
    let folder = place(link, arguments.text("folder")?);
    let folder = reach.check(link, folder, Granted::may_add_to).await?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let number = now.unwrap_or_default().as_nanos() as u64;
    let progress = Progress::default();
    // A cancelled call must not leave half a file behind.
    let mut unfinished = Unfinished(Some((link.clone(), upload::draft(&from, &folder, number))));
    let both = upload::Taken::KeepBoth;
    let sent = upload(&link.files, &from, &folder, number, both, &progress).await;
    unfinished.0 = None;
    let sent = sent.map_err(|why| match why {
        upload::Failure::Server(why) => problem(&folder, &why),
        upload::Failure::DiskFull => "The disk of the server is full".into(),
        upload::Failure::Unreadable(reason) => format!("{}: {reason}", from.display()),
    })?;
    let mut said = done(readable(&sent.path), sent.skipped.len());
    for name in sent.skipped {
        said.push('\n');
        said.push_str(&name);
    }
    Ok(said)
}

struct Unfinished(Option<(Arc<Link>, Vec<u8>)>);

impl Drop for Unfinished {
    fn drop(&mut self) {
        if let (Some((link, draft)), Ok(runtime)) =
            (self.0.take(), tokio::runtime::Handle::try_current())
        {
            runtime.spawn(async move {
                let _ = upload::discard(&link.files, &draft).await;
            });
        }
    }
}

fn done(path: String, skipped: usize) -> String {
    if skipped > 0 {
        format!("Copied to {path}. Left out {skipped}: without permission, special files or links.")
    } else {
        format!("Copied to {path}")
    }
}
