//! Sets up Minecraft on a server, starts and stops it and adds mods.
//!
//! Each one has a folder of its own in `~/minecraft` with a file `inkeeper.json`, which is all that is
//! known about it: so it also shows on another computer. Everything is made in a draft beside it that
//! gets its name at the very end. Java comes into the home folder, so nothing needs an administrator.

use super::{
    curseforge::{self, File},
    machine, script,
    versions::{self, Greg, Kind, Program, Remote},
};
use crate::{command, connection::Connection, extract, transfer::Progress, web};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io::{self, Write},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

pub(super) const PORT: u16 = 25565;

/// What the user wants.
#[derive(Clone, Debug)]
pub struct Order {
    /// Also the name of the folder, as far as its letters allow it.
    pub name: String,
    /// In megabytes.
    pub memory: u32,
    pub from: From,
}

#[derive(Clone, Debug)]
pub enum From {
    Plain {
        kind: Kind,
        game: String,
    },
    /// A modpack of CurseForge, by the number of its project.
    /// Without a file it is the newest.
    Pack {
        project: u32,
        file: Option<u32>,
    },
    /// Without a version it is the newest.
    TerraFirmaGreg {
        version: Option<String>,
    },
}

/// The parts of the work, as `Progress::step` counts them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    Look = 0,
    Java = 1,
    Pack = 2,
    Program = 3,
    Mods = 4,
    Finish = 5,
    Stop = 6,
    Copy = 7,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    /// Neither CurseForge nor the others can be reached from this computer.
    Offline(String),
    /// There is no key for CurseForge, or it does not accept it.
    Key,
    /// The server lacks this program. It can be installed like those for archives.
    ToolMissing(String),
    /// There is no Java for its processor.
    Processor(String),
    /// Nobody offers this version, or the modpack uses a loader that is not known here.
    NoVersion,
    /// Only a browser may download these mods.
    Blocked(Vec<String>),
    /// The server could not download something. With what it was.
    Download(String),
    DiskFull,
    /// Another service or program of the server uses this port.
    PortTaken,
    Other(String),
    Gone(String),
}

impl std::convert::From<web::Failure> for Failure {
    fn from(failure: web::Failure) -> Self {
        match failure {
            web::Failure::NoAnswer(reason) => Self::Offline(reason),
            web::Failure::Refused => Self::Key,
            web::Failure::Missing => Self::NoVersion,
            web::Failure::Other(reason) => Self::Other(reason),
        }
    }
}

impl std::convert::From<russh::Error> for Failure {
    fn from(error: russh::Error) -> Self {
        Self::Gone(error.to_string())
    }
}

/// What is kept about a Minecraft beside it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct About {
    pub setup: String,
    pub name: String,
    pub kind: Kind,
    pub game: String,
    #[serde(default)]
    pub loader: String,
    #[serde(default)]
    pub java: u32,
    #[serde(default)]
    pub port: u16,
    /// The modpack with its version.
    #[serde(default)]
    pub pack: String,
    /// The modpack on CurseForge and the file of it that is installed. 0 when it comes from elsewhere.
    #[serde(default, skip_serializing_if = "is_none")]
    pub project: u32,
    #[serde(default, skip_serializing_if = "is_none")]
    pub file: u32,
    /// Projects of CurseForge that are in it, as far as they are known.
    #[serde(default)]
    pub mods: Vec<u32>,
    /// Which of them a file belongs to.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub names: BTreeMap<String, u32>,
    /// How many copies of it are kept, 0 for all of them.
    #[serde(default, skip_serializing_if = "is_none")]
    pub copies: u32,
    /// What only a newer Inkeeper knows is kept.
    #[serde(flatten)]
    pub other: BTreeMap<String, serde_json::Value>,
}

impl About {
    /// What can be brought up to date: the modpack, or else what the game runs on.
    pub fn version(&self) -> String {
        match (self.pack.as_str(), self.kind) {
            ("", Kind::Vanilla) => format!("Minecraft {}", self.game),
            ("", kind) => format!("{} {}", kind.name(), self.loader),
            (pack, _) => pack.to_owned(),
        }
    }
}

fn is_none(number: &u32) -> bool {
    *number == 0
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum State {
    Off,
    /// The game is loading, which takes minutes with many mods.
    Starting,
    On,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Minecraft {
    pub folder: String,
    pub state: State,
    pub about: About,
}

/// What the server is like.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Host {
    pub processor: String,
    pub musl: bool,
    /// Both in megabytes, 0 when unknown.
    pub memory: u32,
    pub room: u32,
    pub lacks: Vec<String>,
    /// Services can start together with the machine, because it has systemd.
    pub can_boot: bool,
    /// The folders of those that do.
    pub boots: Vec<String>,
    /// Ports that were opened from here.
    pub opened: Vec<u16>,
    pub servers: Vec<Minecraft>,
    /// How many copies there are whose server is gone.
    pub left_copies: u32,
}

pub async fn look(connection: &Connection) -> Result<Host, Failure> {
    let line = command::script(
        &[script::RUNNING, script::COPIES, machine::UNIT, script::LOOK].concat(),
        &[],
    );
    let output = command::run(connection, &line, None, command::LIMIT).await?;
    let text = String::from_utf8_lossy(&output.out);
    if !text.contains("that is all") {
        let said = String::from_utf8_lossy(&output.errors);
        return Err(Failure::Other(said.trim().to_owned()));
    }
    Ok(read_host(&text))
}

fn read_host(text: &str) -> Host {
    let mut host = Host::default();
    for line in text.lines() {
        let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
        match word {
            "processor" => host.processor = rest.to_owned(),
            "musl" => host.musl = true,
            "memory" => host.memory = rest.parse().unwrap_or(0),
            "room" => host.room = rest.parse().unwrap_or(0),
            "lacks" => host.lacks.push(rest.to_owned()),
            "can-boot" => host.can_boot = true,
            "boots" => host.boots.push(rest.to_owned()),
            "opened" => host.opened.extend(rest.parse::<u16>().ok()),
            "server" => host.servers.extend(read_server(rest)),
            "left-copies" => host.left_copies = rest.parse().unwrap_or(0),
            _ => {}
        }
    }
    host
}

fn read_server(line: &str) -> Option<Minecraft> {
    let mut parts = line.splitn(3, '\t');
    let state = match parts.next()? {
        "on" => State::On,
        "starting" => State::Starting,
        _ => State::Off,
    };
    let folder = parts.next()?.to_owned();
    let about: About = serde_json::from_str(parts.next()?).ok()?;
    (about.setup == "minecraft").then_some(Minecraft {
        folder,
        state,
        about,
    })
}

/// The letters that are safe everywhere: in Java, in scripts and in the paths of mods.
pub(super) fn safe_name(name: &str, otherwise: &str) -> String {
    let safe = |one: char| one.is_ascii_alphanumeric() || matches!(one, '.' | '_' | '-');
    let name: String = (name.chars())
        .map(|one| if safe(one) { one } else { '-' })
        .collect();
    match name.trim_matches(['-', '.']) {
        // The copies of others are in the last one.
        "" | "backups" => otherwise.into(),
        name => name.into(),
    }
}

/// Takes what a step says, line by line.
struct Lines<'a> {
    progress: &'a Progress,
    /// What was there before this step.
    open: Vec<u8>,
    said: Vec<String>,
}

impl Write for Lines<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.open.extend_from_slice(bytes);
        while let Some(end) = self.open.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = self.open.drain(..=end).collect();
            let line = String::from_utf8_lossy(&line).trim_end().to_owned();
            let number = |word: &str| line.strip_prefix(word)?.parse().ok();
            if let Some(done) = number("at ") {
                self.progress.done.store(done, Ordering::Relaxed);
            } else if let Some(total) = number("of ") {
                self.progress.total.store(total, Ordering::Relaxed);
            } else {
                self.said.push(line);
            }
        }
        // No step has that much to say.
        if self.open.len() > 16 * 1024 * 1024 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// A draft on the server, and how to work on it.
pub(super) struct Site<'a> {
    pub connection: &'a Connection,
    pub progress: &'a Progress,
    pub key: &'a str,
    pub draft: String,
}

pub(super) struct Fetch {
    name: String,
    remote: Remote,
}

impl Site<'_> {
    pub fn begins(&self, step: Step, files: &[Fetch]) {
        let total = files.iter().map(|file| file.remote.size).sum();
        self.progress.done.store(0, Ordering::Relaxed);
        self.progress.total.store(total, Ordering::Relaxed);
        self.progress.step.store(step as u32, Ordering::Relaxed);
    }

    /// Returns the lines the step has said.
    pub async fn run(
        &self,
        step: &str,
        arguments: &[&str],
        files: &[Fetch],
    ) -> Result<Vec<String>, Failure> {
        self.run_with(step, arguments, files, "").await
    }

    /// The same with what `inkeeper.json` will say. It can be too long for an argument.
    async fn run_with(
        &self,
        step: &str,
        arguments: &[&str],
        files: &[Fetch],
        about: &str,
    ) -> Result<Vec<String>, Failure> {
        let mut input = format!("{}\n{about}\n", self.key);
        for file in files {
            let Remote { url, sum, .. } = &file.remote;
            let flag = if may_have_key(url) { "key" } else { "-" };
            // An empty column would vanish.
            let sum = if sum.is_empty() { "-" } else { sum };
            let line = [flag, sum, &file.name, &web::address(url)].join("\t");
            if line.contains(['\n', '\r']) || file.name.contains(['/', '\t']) {
                return Err(Failure::Download(file.name.clone()));
            }
            input += &line;
            input.push('\n');
        }
        input += ".\n";
        let mut all = vec![step.as_bytes(), self.draft.as_bytes()];
        all.extend(arguments.iter().map(|one| one.as_bytes()));
        let program = [
            extract::PYTHON,
            script::UPDATE,
            script::RUNNING,
            script::COPIES,
            script::SETUP,
        ];
        let line = command::script(&program.concat(), &all);
        let mut lines = Lines {
            progress: self.progress,
            open: Vec::new(),
            said: Vec::new(),
        };
        let output =
            command::run_watched(self.connection, &line, input.as_bytes(), &mut lines).await?;
        let errors = String::from_utf8_lossy(&output.errors).trim().to_owned();
        match output.status {
            Some(0) => Ok(lines.said),
            _ if errors.contains("No space left") => Err(Failure::DiskFull),
            Some(92) if errors.contains(" 401") || errors.contains(" 403") => Err(Failure::Key),
            Some(92) => Err(Failure::Download(errors)),
            _ => Err(Failure::Other(errors)),
        }
    }

    /// Writes the scripts and what is known about it.
    pub async fn describe(&self, about: &About, memory: u32, starts: &str) -> Result<(), Failure> {
        let (start, stop) = scripts(memory, about.java, starts);
        let about = written(about)?;
        self.run_with("scripts", &[&start, &stop], &[], &about)
            .await
            .map(drop)
    }
}

pub(super) fn written(about: &About) -> Result<String, Failure> {
    serde_json::to_string(about).map_err(|error| Failure::Other(error.to_string()))
}

/// What stands behind a word in the lines a step has said.
pub(super) fn said(lines: &[String], word: &str) -> Option<String> {
    lines
        .iter()
        .find_map(|line| Some(line.strip_prefix(word)?.trim().to_owned()))
}

/// The key is only for CurseForge, whatever address somebody has written into a pack.
fn may_have_key(url: &str) -> bool {
    let host = url.strip_prefix("https://").unwrap_or_default();
    let host = host.split('/').next().unwrap_or_default();
    let plain = |one: char| one.is_ascii_alphanumeric() || matches!(one, '.' | '-');
    host.ends_with(".forgecdn.net") && host.chars().all(plain)
}

fn fetch(name: &str, remote: Remote) -> Vec<Fetch> {
    vec![Fetch {
        name: name.to_owned(),
        remote,
    }]
}

/// Different for each, also when two are made at once.
pub(super) fn draft_name() -> String {
    static LAST: AtomicU64 = AtomicU64::new(0);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let number = LAST.fetch_add(1, Ordering::Relaxed);
    format!(".inkeeper-{}-{number}", now.as_millis())
}

/// The path of the home folder, which the scripts need written out.
pub(super) async fn home(connection: &Connection) -> Result<String, Failure> {
    let output = command::run(connection, b"echo \"home:$HOME\"", None, command::LIMIT).await?;
    let text = String::from_utf8_lossy(&output.out);
    // The shell of the user may greet before.
    let line = text.lines().find_map(|line| line.strip_prefix("home:"));
    line.filter(|home| home.starts_with('/'))
        .map(str::to_owned)
        .ok_or_else(|| Failure::Other(text.trim().to_owned()))
}

/// Sets up what was ordered. The user has accepted the terms of Minecraft before. Returns the folder.
/// Dropping this stops it, and nothing is left behind but Java.
pub async fn install(
    connection: &Connection,
    order: &Order,
    key: Option<&str>,
    progress: &Progress,
) -> Result<Minecraft, Failure> {
    progress.step.store(Step::Look as u32, Ordering::Relaxed);
    if matches!(order.from, From::Pack { .. }) && key.is_none() {
        return Err(Failure::Key);
    }
    let host = look(connection).await?;
    // Only modpacks have to be unpacked with Python. The user is asked about one after the other.
    let plain = matches!(order.from, From::Plain { .. });
    let mut lacks = host.lacks.iter();
    if let Some(tool) = lacks.find(|tool| !plain || *tool != "python3") {
        return Err(Failure::ToolMissing(tool.clone()));
    }
    let home = home(connection).await?;
    let site = Site {
        connection,
        progress,
        key: key
            .filter(|key| curseforge::is_key(key))
            .unwrap_or_default(),
        draft: format!("{home}/minecraft/{}", draft_name()),
    };
    site.run("begin", &[], &[]).await?;
    let made = make(&site, &host, order).await;
    if made.is_err() {
        // When the connection is lost, the server does it alone.
        let _ = site.run("drop", &[], &[]).await;
    }
    made
}

/// A version of a modpack that can be downloaded.
pub(super) enum Release {
    Greg(Box<Greg>),
    /// Its file for players, and the one for servers if there is one.
    Curse(Box<(File, Option<File>)>),
    /// No modpack, only the game with its loader.
    Plain(Box<Program>),
}

pub(super) const GREG: &str = "TerraFirmaGreg ";

impl Release {
    pub async fn curse(
        key: &str,
        project: u32,
        game: Option<&str>,
        file: Option<u32>,
    ) -> Result<Self, Failure> {
        let found = curseforge::pack(key, project, game, file).await?;
        Ok(Self::Curse(Box::new(found)))
    }

    pub async fn greg(version: Option<&str>) -> Result<Self, Failure> {
        let found = versions::terrafirmagreg(version).await?;
        Ok(Self::Greg(Box::new(found)))
    }

    /// With its version.
    pub fn name(&self) -> String {
        match self {
            Self::Greg(greg) => format!("{GREG}{}", greg.version),
            Self::Curse(found) => found.0.display_name.clone(),
            Self::Plain(_) => String::new(),
        }
    }

    /// Its number on CurseForge, 0 when it is not from there.
    pub fn file(&self) -> u32 {
        match self {
            Self::Greg(_) | Self::Plain(_) => 0,
            Self::Curse(found) => found.0.id,
        }
    }
}

/// What a modpack has put into the draft.
#[derive(Default)]
pub(super) struct Pack {
    pub name: String,
    pub file: u32,
    /// Projects of CurseForge, and which files belong to them.
    pub mods: Vec<u32>,
    pub names: BTreeMap<String, u32>,
}

/// Puts a modpack into the draft, and tells what it runs on.
pub(super) async fn unpack(
    site: &Site<'_>,
    host: &Host,
    release: Release,
) -> Result<(Program, Pack), Failure> {
    let mut pack = Pack {
        name: release.name(),
        file: release.file(),
        ..Default::default()
    };
    let program = match release {
        Release::Greg(greg) => {
            let program = versions::program(Kind::Forge, &greg.game, Some(&greg.forge)).await?;
            greg_pack(site, host, greg.pack).await?;
            program
        }
        Release::Curse(found) => curse_pack(site, host, found.0, found.1, &mut pack).await?,
        Release::Plain(program) => return Ok((*program, pack)),
    };
    site.run("remember", &[], &[]).await?;
    Ok((program, pack))
}

pub(super) async fn greg_pack(site: &Site<'_>, host: &Host, pack: Remote) -> Result<(), Failure> {
    enough_room(host, pack.size)?;
    let files = fetch("pack.zip", pack);
    site.begins(Step::Pack, &files);
    let lines = site.run("serverpack", &[], &files).await?;
    said(&lines, "has mods")
        .map(drop)
        .ok_or_else(|| Failure::Other("no mods in the server pack".into()))
}

async fn make(site: &Site<'_>, host: &Host, order: &Order) -> Result<Minecraft, Failure> {
    let release = match &order.from {
        From::Plain { kind, game } => {
            Release::Plain(versions::program(*kind, game, None).await?.into())
        }
        From::TerraFirmaGreg { version } => Release::greg(version.as_deref()).await?,
        From::Pack { project, file } => Release::curse(site.key, *project, None, *file).await?,
    };
    let (program, pack) = unpack(site, host, release).await?;
    let starts = install_all(site, host, &program).await?;

    site.begins(Step::Finish, &[]);
    let taken: HashSet<u16> = host.servers.iter().map(|one| one.about.port).collect();
    let port = (PORT..).find(|port| !taken.contains(port)).unwrap_or(PORT);
    let about = About {
        setup: "minecraft".into(),
        name: order.name.trim().to_owned(),
        kind: program.kind,
        game: program.game,
        loader: program.loader,
        java: program.java,
        port,
        pack: pack.name,
        project: match order.from {
            From::Pack { project, .. } => project,
            _ => 0,
        },
        file: pack.file,
        mods: pack.mods,
        names: pack.names,
        copies: 0,
        other: BTreeMap::new(),
    };
    site.describe(&about, order.memory, &starts).await?;
    let name = safe_name(&order.name, "minecraft");
    let lines = site.run("finish", &[&name, &port.to_string()], &[]).await?;
    Ok(Minecraft {
        folder: said(&lines, "place ").ok_or_else(|| Failure::Other(String::new()))?,
        state: State::Off,
        about,
    })
}

/// Java and the game itself. Returns what stands between Java and the end of the line that starts it.
pub(super) async fn install_all(
    site: &Site<'_>,
    host: &Host,
    program: &Program,
) -> Result<String, Failure> {
    let java = versions::java(program.java, &host.processor, host.musl).await?;
    let java = java.ok_or_else(|| Failure::Processor(host.processor.clone()))?;
    let files = fetch("java.tar.gz", java);
    site.begins(Step::Java, &files);
    let major = program.java.to_string();
    site.run("java", &[&major], &files).await?;
    install_program(site, program, &major).await
}

/// The zip, what is in it, and the game that grows from it.
fn enough_room(host: &Host, pack: u64) -> Result<(), Failure> {
    let needed = pack / (1024 * 1024) * 3 + 1024;
    if host.room != 0 && u64::from(host.room) < needed {
        return Err(Failure::DiskFull);
    }
    Ok(())
}

async fn curse_pack(
    site: &Site<'_>,
    host: &Host,
    file: File,
    server: Option<File>,
    pack: &mut Pack,
) -> Result<Program, Failure> {
    let blocked = |file: &File| Failure::Blocked(vec![file.display_name.clone()]);
    let remote = file.remote().ok_or_else(|| blocked(&file))?;
    enough_room(host, remote.size)?;
    let files = fetch("pack.zip", remote);
    site.begins(Step::Pack, &files);
    let lines = site.run("pack", &[], &files).await?;
    let text = said(&lines, "manifest ");
    let manifest = text.as_deref().and_then(curseforge::manifest);
    let manifest = manifest.ok_or(Failure::NoVersion)?;
    let (kind, loader) = manifest.loader.ok_or(Failure::NoVersion)?;
    let program = versions::program(kind, &manifest.game, Some(&loader)).await?;

    let mut has_mods = false;
    if let Some(remote) = server.as_ref().and_then(File::remote) {
        enough_room(host, remote.size)?;
        let files = fetch("pack.zip", remote);
        site.begins(Step::Pack, &files);
        let lines = site.run("serverpack", &[], &files).await?;
        has_mods = said(&lines, "has mods").is_some();
    }
    let listed = curseforge::mods_of_pack(site.key, &manifest.files).await?;
    for file in &listed.files {
        pack.mods.push(file.mod_id);
        pack.names.insert(file.file_name.clone(), file.mod_id);
    }
    if has_mods {
        site.run("overrides", &["none"], &[]).await?;
    } else {
        if !listed.blocked.is_empty() {
            return Err(Failure::Blocked(listed.blocked));
        }
        let files = fetches(listed.files);
        site.begins(Step::Mods, &files);
        site.run("overrides", &["all"], &[]).await?;
        site.run("mods", &[], &files).await?;
    }
    Ok(program)
}

fn fetches(files: Vec<File>) -> Vec<Fetch> {
    let fetch = |file: File| {
        let remote = file.remote()?;
        Some(Fetch {
            name: file.file_name,
            remote,
        })
    };
    files.into_iter().filter_map(fetch).collect()
}

/// Returns what stands between Java and the end of the line that starts it.
async fn install_program(
    site: &Site<'_>,
    program: &Program,
    java: &str,
) -> Result<String, Failure> {
    let installs = matches!(program.kind, Kind::Forge | Kind::NeoForge);
    let (step, name) = if installs {
        ("loader", "installer.jar")
    } else {
        ("program", "server.jar")
    };
    let files = fetch(name, program.file.clone());
    site.begins(Step::Program, &files);
    let lines = site.run(step, &[java], &files).await?;
    let starts = said(&lines, "starts ").unwrap_or_default();
    // It becomes a part of a script.
    let safe = |one: char| one.is_ascii_alphanumeric() || " @./_-+=:".contains(one);
    if starts.trim() == "-jar" || starts.is_empty() || !starts.chars().all(safe) {
        return Err(Failure::Other(format!("start: {starts}")));
    }
    Ok(starts)
}

/// `start.sh` and `stop.sh`, which also work without Inkeeper.
fn scripts(memory: u32, java: u32, starts: &str) -> (String, String) {
    let head = |what: &str, values: &str| {
        format!(
            "#!/bin/sh\n# {what} Made by Inkeeper, and yours to change.\n{values}\ncd \"$(dirname \"$0\")\" || exit 1\n{}",
            script::RUNNING
        )
    };
    let values =
        format!("MEMORY={memory}M\nJAVA=\"$HOME/.local/share/inkeeper/java/{java}/bin/java\"\n");
    (
        head("Starts this Minecraft in the background.", &values)
            + &script::START.replace("@STARTS@", starts),
        head("Saves the world and stops this Minecraft.", "") + script::STOP,
    )
}

/// Starts or stops one. Stopping waits until the world is saved.
pub async fn switch(connection: &Connection, folder: &str, on: bool) -> Result<(), Failure> {
    let name = if on { "start.sh" } else { "stop.sh" };
    let line = command::script(
        "cd \"$1\" && exec sh \"./$2\"",
        &[folder.as_bytes(), name.as_bytes()],
    );
    let output = command::run(connection, &line, None, command::LIMIT).await?;
    if output.status == Some(0) {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&output.errors);
    Err(Failure::Other(said.trim().to_owned()))
}

/// Stops one and deletes it with its world. Copies of earlier versions stay.
pub async fn delete(connection: &Connection, folder: &str) -> Result<(), Failure> {
    let program = [script::RUNNING, script::DELETE].concat();
    let line = command::script(&program, &[folder.as_bytes()]);
    let output = command::run(connection, &line, None, command::LIMIT).await?;
    if output.status == Some(0) {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&output.errors);
    Err(Failure::Other(said.trim().to_owned()))
}

/// The command for a terminal that shows what the game says and sends it what is typed. Leaving it does
/// nothing to the game. `off` is the answer to what is typed while the game does not run.
pub fn console(folder: &str, off: &str) -> Vec<u8> {
    let program = [script::RUNNING, script::CONSOLE].concat();
    let arguments = [&program, folder, off].map(str::as_bytes);
    command::script(script::IN_BASH, &arguments)
}

/// A file in the folder of the mods.
#[derive(Clone, Debug, PartialEq)]
pub struct Mod {
    pub file: String,
    /// It was taken out and lies beside the others, so that it can be put back.
    pub removed: bool,
}

/// The mods of a Minecraft in the order of their names, those that were taken out as well.
pub async fn mods(connection: &Connection, folder: &str) -> Result<Vec<Mod>, Failure> {
    let line = command::script(
        r#"cd "$1" || exit 1
for file in mods/*.jar mods-removed/*.jar; do [ -e "$file" ] && echo "$file"; done
echo "that is all""#,
        &[folder.as_bytes()],
    );
    let output = command::run(connection, &line, None, command::LIMIT).await?;
    if output.status != Some(0) {
        let said = String::from_utf8_lossy(&output.errors);
        return Err(Failure::Other(said.trim().to_owned()));
    }
    let text = String::from_utf8_lossy(&output.out);
    let mods = text.lines().filter_map(|line| {
        let (folder, file) = line.split_once('/')?;
        let (removed, file) = (folder == "mods-removed", file.to_owned());
        (removed || folder == "mods").then_some(Mod { file, removed })
    });
    let mut mods: Vec<Mod> = mods.collect();
    mods.sort_by_cached_key(|one| (one.file.to_lowercase(), one.removed));
    Ok(mods)
}

/// Takes a mod out, or puts it back. A game that runs notices it at its next start.
pub async fn switch_mod(
    connection: &Connection,
    folder: &str,
    file: &str,
    on: bool,
) -> Result<(), Failure> {
    let (from, to) = if on {
        ("mods-removed", "mods")
    } else {
        ("mods", "mods-removed")
    };
    let line = command::script(
        r#"cd "$1" && mkdir -p "$3" || exit 1
[ ! -e "$3/$4" ] || { echo "$3/$4 is there already" >&2; exit 1; }
mv -- "$2/$4" "$3/$4""#,
        &[folder, from, to, file].map(str::as_bytes),
    );
    let output = command::run(connection, &line, None, command::LIMIT).await?;
    if output.status == Some(0) {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&output.errors);
    Err(Failure::Other(said.trim().to_owned()))
}

/// Adds a mod with everything it needs, in the version of this file or in the newest one. Another
/// version of it that is there is taken out. Returns the names of the new files, none when it is there
/// already.
pub async fn add_mod(
    connection: &Connection,
    server: &Minecraft,
    project: u32,
    file: Option<u32>,
    key: &str,
    progress: &Progress,
) -> Result<Vec<String>, Failure> {
    let all = mods(connection, &server.folder).await?;
    let (off, on): (Vec<Mod>, Vec<Mod>) = all.into_iter().partition(|one| one.removed);
    let names: Vec<String> = on.into_iter().map(|one| one.file).collect();
    // As it is now: the window may have looked a while ago.
    let host = look(connection).await?;
    let fresh = host
        .servers
        .into_iter()
        .find(|one| one.folder == server.folder);
    let mut about = fresh.ok_or(Failure::NoVersion)?.about;
    // Without those that were taken out meanwhile.
    let mut files: HashMap<u32, bool> = HashMap::new();
    for (name, project) in &about.names {
        *files.entry(*project).or_default() |= names.contains(name);
    }
    about.mods.retain(|id| files.get(id) != Some(&false));
    let has: HashSet<u32> = about.mods.iter().copied().collect();
    let (game, kind) = (about.game.clone(), about.kind);
    let mut found = curseforge::with_needs(key, project, file, &game, kind, &has, &names).await?;
    found.files.retain(|file| !names.contains(&file.file_name));
    if !found.blocked.is_empty() {
        return Err(Failure::Blocked(found.blocked));
    }
    if found.files.is_empty() {
        return Ok(Vec::new());
    }
    // Two versions of a mod at once keep the game from starting.
    let mut other: Vec<String> = Vec::new();
    if let Some(new) = found.files.iter().find(|file| file.mod_id == project) {
        let stem = curseforge::stem(&new.file_name);
        let same = |name: &&String| {
            about.names.get(*name) == Some(&project) || curseforge::stem(name) == stem
        };
        other.extend(names.iter().filter(same).cloned());
    }
    for file in &found.files {
        if !about.mods.contains(&file.mod_id) {
            about.mods.push(file.mod_id);
        }
        about.names.insert(file.file_name.clone(), file.mod_id);
    }
    // They would come back beside the new ones.
    let new: HashSet<String> = (found.files.iter())
        .map(|file| curseforge::stem(&file.file_name))
        .collect();
    let old = off.into_iter().map(|one| one.file);
    let old: Vec<String> = old
        .filter(|name| new.contains(&curseforge::stem(name)))
        .collect();
    let json = written(&about)?;
    let site = Site {
        connection,
        progress,
        key,
        draft: format!("{}/{}", server.folder, draft_name()),
    };
    let files = fetches(found.files);
    site.begins(Step::Mods, &files);
    let names = files.iter().map(|file| file.name.clone()).collect();
    let added = site
        .run_with(
            "add",
            &[&server.folder, &old.join("\n"), &other.join("\n")],
            &files,
            &json,
        )
        .await;
    if added.is_err() {
        let _ = site.run("drop", &[], &[]).await;
    }
    added.map(|_| names)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_server_says() {
        assert_eq!(safe_name("TerraFirmaGreg", "minecraft"), "TerraFirmaGreg");
        assert_eq!(safe_name(" Mój serwer! ", "minecraft"), "M-j-serwer");
        assert_eq!(safe_name("../..", "minecraft"), "minecraft");
        let host = read_host(
            "Welcome\nprocessor aarch64\nmemory 23988\nroom 9000\nlacks python3\n\
             server on\t/home/a/minecraft/x\t{\"setup\":\"minecraft\",\"name\":\"X\",\"kind\":\"forge\",\"game\":\"1.20.1\",\"new\":1}\n\
             server off\t/home/a/minecraft/y\tbroken\nthat is all\n",
        );
        assert_eq!((host.memory, host.lacks.len()), (23988, 1));
        let [server] = host.servers.as_slice() else {
            panic!("{:?}", host.servers)
        };
        assert_eq!((server.state, server.about.kind), (State::On, Kind::Forge));
        assert!(
            serde_json::to_string(&server.about)
                .unwrap()
                .contains("\"new\":1")
        );
        assert!(may_have_key("https://edge.forgecdn.net/files/1/2/a.jar"));
        for other in [
            "https://a.com#.forgecdn.net/",
            "https://a.com/.forgecdn.net",
            "http://edge.forgecdn.net/",
        ] {
            assert!(!may_have_key(other), "{other}");
        }
        assert_eq!(enough_room(&host, 5_000_000_000), Err(Failure::DiskFull));
    }
}
