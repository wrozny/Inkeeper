//! Copies files and whole folders from a server to this computer.
//!
//! Everything is written under a temporary name and gets its own at the very end, so an interrupted
//! copy never looks like a complete one. Nothing that exists is ever replaced.

use crate::files::{self, Entry, Files, Problem};
use futures_util::stream::{self, FuturesOrdered, StreamExt};
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, AtomicU64, Ordering},
};
use tokio::task::block_in_place;

/// How much is read at once, and how many such parts of a file are on their way. More of them make
/// up for a line with a long way.
pub(crate) const PART: usize = 32 * 1024;
const PARTS: usize = 32;
const FILES: usize = 4;

/// Bytes, for whoever shows how far it is. The total is 0 until it is known.
#[derive(Default)]
pub struct Progress {
    pub done: AtomicU64,
    pub total: AtomicU64,
    /// Which part of a longer work this is, for those that have several.
    pub step: AtomicU32,
}

#[derive(Debug)]
pub struct Copied {
    pub path: PathBuf,
    /// Files in a folder that could not be read, and links that were not followed.
    pub skipped: usize,
}

#[derive(Debug, PartialEq)]
pub enum Failure {
    Server(Problem),
    /// A device or the like.
    NoContent,
    DiskFull,
    Disk(String),
}

impl From<Problem> for Failure {
    fn from(problem: Problem) -> Self {
        Self::Server(problem)
    }
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => Self::DiskFull,
            _ => Self::Disk(error.to_string()),
        }
    }
}

/// Removes what is not finished, also when the copy is cancelled by dropping it.
struct Draft(PathBuf);

impl Drop for Draft {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0).or_else(|_| fs::remove_dir_all(&self.0));
    }
}

/// Which links in a folder to copy. Those to other folders never are.
#[derive(Clone, Copy, PartialEq)]
pub enum Links {
    /// As the files they lead to.
    Files,
    /// None, because they could lead out of the folder.
    None,
}

/// Copies a file or a folder at `path` into the folder `to`. Needs a runtime with several threads.
pub async fn download(
    files: &Files,
    path: &[u8],
    entry: &Entry,
    to: &Path,
    links: Links,
    progress: &Progress,
) -> Result<Copied, Failure> {
    if entry.special {
        return Err(Failure::NoContent);
    }
    fs::create_dir_all(to)?;
    let last = path.rsplit(|byte| *byte == b'/').next();
    let name = local_name(last.unwrap_or_default());
    let draft_name = format!("{name}.inkeeper-part");
    if entry.folder {
        let draft = Draft(unique(to, &draft_name, false, |path| fs::create_dir(path))?.0);
        let skipped = download_folder(files, path, &draft.0, links, progress).await?;
        let path = unique(to, &name, false, |path| {
            if path.exists() {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            fs::rename(&draft.0, path)
        })?
        .0;
        Ok(Copied { path, skipped })
    } else {
        progress.total.store(entry.size, Ordering::Relaxed);
        let (place, file) = unique(to, &draft_name, false, |path| File::create_new(path))?;
        let draft = Draft(place);
        // The copy owns the open file, so it is closed before the draft is renamed or removed.
        copy(files, path, entry.size, file, progress).await?;
        let path = settle(&draft.0, to, &name)?;
        Ok(Copied { path, skipped: 0 })
    }
}

/// Gives a finished file its name, or the next free one.
fn settle(draft: &Path, to: &Path, name: &str) -> io::Result<PathBuf> {
    // Renaming would replace a file, so an empty one takes the name first.
    let path = unique(to, name, true, |path| File::create_new(path))?.0;
    fs::rename(draft, &path).inspect_err(|_| {
        let _ = fs::remove_file(&path);
    })?;
    Ok(path)
}

/// Moves a finished file into a folder, perhaps on another disk.
pub(crate) fn bring(from: &Path, to: &Path, name: &str) -> io::Result<PathBuf> {
    fs::create_dir_all(to)?;
    if let Ok(path) = settle(from, to, name) {
        return Ok(path);
    }
    let draft = unique(to, &format!("{name}.inkeeper-part"), false, |path| {
        File::create_new(path)
    })?;
    let draft = Draft(draft.0);
    fs::copy(from, &draft.0)?;
    settle(&draft.0, to, name)
}

struct Job {
    path: Vec<u8>,
    size: u64,
    folder: PathBuf,
    name: String,
}

/// Fills the folder `to` and tells how much had to be left out.
async fn download_folder(
    files: &Files,
    path: &[u8],
    to: &Path,
    links: Links,
    progress: &Progress,
) -> Result<usize, Failure> {
    let (mut jobs, mut skipped, mut size) = (Vec::new(), 0, 0);
    let mut folders = vec![(path.to_vec(), to.to_owned())];
    while let Some((path, to)) = folders.pop() {
        let entries = match files.list(&path).await {
            Ok(entries) => entries,
            Err(Problem::Gone(reason)) => return Err(Problem::Gone(reason).into()),
            // Without the folder itself there is nothing to copy.
            Err(problem) if folders.is_empty() && jobs.is_empty() && size == 0 && skipped == 0 => {
                return Err(problem.into());
            }
            Err(_) => {
                skipped += 1;
                continue;
            }
        };
        for entry in entries {
            let inner = files::join(&path, &entry.name);
            let name = local_name(&entry.name);
            // Links to folders could lead round in circles or through the whole server.
            let leads_out = entry.link && (entry.folder || links == Links::None);
            if entry.special || leads_out {
                skipped += 1;
            } else if entry.folder {
                let (folder, ()) = unique(&to, &name, false, |path| fs::create_dir(path))?;
                folders.push((inner, folder));
            } else {
                size += entry.size;
                jobs.push(Job {
                    path: inner,
                    size: entry.size,
                    folder: to.clone(),
                    name,
                });
            }
        }
    }
    progress.total.store(size, Ordering::Relaxed);

    let mut copies = stream::iter(jobs)
        .map(|job: Job| async move {
            let (path, file) = unique(&job.folder, &job.name, true, |path| File::create_new(path))?;
            let result = copy(files, &job.path, job.size, file, progress).await;
            if result.is_err() {
                let _ = fs::remove_file(path);
            }
            result
        })
        .buffer_unordered(FILES);
    while let Some(result) = copies.next().await {
        match result {
            Ok(()) => {}
            Err(Failure::Server(Problem::Gone(reason))) => {
                return Err(Problem::Gone(reason).into());
            }
            Err(Failure::Server(_)) => skipped += 1,
            Err(failure) => return Err(failure),
        }
    }
    Ok(skipped)
}

/// Copies the content of one file. Its size is only a hint: the file may be growing, and those the
/// system makes up in `/proc` claim to be empty.
pub(crate) async fn copy(
    files: &Files,
    path: &[u8],
    size: u64,
    mut to: impl Write,
    progress: &Progress,
) -> Result<(), Failure> {
    let handle = files.open_file(path).await?;
    let mut parts = FuturesOrdered::new();
    let mut next = 0;
    loop {
        while parts.len() < PARTS && (next <= size || parts.is_empty()) {
            parts.push_back(files.read(&handle, next, PART));
            next += PART as u64;
        }
        let Some(part) = parts.next().await else {
            break;
        };
        let part = part?;
        block_in_place(|| to.write_all(&part))?;
        progress
            .done
            .fetch_add(part.len() as u64, Ordering::Relaxed);
        if part.len() < PART {
            break;
        }
    }
    drop(parts);
    files.close_file(handle).await;
    Ok(())
}

/// A name, or from the second one on the name with a number like `name (2)`. That of a `file` goes
/// before the ending.
pub(crate) fn numbered(name: &str, number: usize, file: bool) -> String {
    if number == 1 {
        return name.to_owned();
    }
    let (stem, ending) = match name.rfind('.') {
        Some(dot) if file && dot > 0 => {
            let dot = if name[..dot].ends_with(".tar") && dot > 4 {
                dot - 4
            } else {
                dot
            };
            name.split_at(dot)
        }
        _ => (name, ""),
    };
    format!("{stem} ({number}){ending}")
}

/// Makes something under this name, or under the next free one like `name (2)`. With `file` the
/// number goes before the ending.
fn unique<T>(
    folder: &Path,
    name: &str,
    file: bool,
    make: impl Fn(&Path) -> io::Result<T>,
) -> io::Result<(PathBuf, T)> {
    let mut number = 1;
    loop {
        let path = folder.join(numbered(name, number, file));
        match make(&path) {
            Ok(made) => return Ok((path, made)),
            // Windows refuses instead when a folder has the name of the file.
            Err(_) if number < 10_000 && path.exists() => number += 1,
            Err(error) => return Err(error),
        }
    }
}

/// The name a file gets on this computer. Names come from the server and are not trusted: the result
/// is always a single name, never a path, a device such as `CON` or a stream such as `a:b`.
pub fn local_name(name: &[u8]) -> String {
    let text = String::from_utf8_lossy(name);
    let mut name: String = text
        .chars()
        .map(|c| {
            if c.is_control() || r#"<>:"/\|?*"#.contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    // Windows allows 255, and a number or an ending may be added.
    if name.chars().map(char::len_utf16).sum::<usize>() > 200 {
        let ending = match name.rfind('.') {
            Some(dot) if name.len() - dot <= 16 => name[dot..].to_owned(),
            _ => String::new(),
        };
        let mut room = 200 - ending.chars().map(char::len_utf16).sum::<usize>();
        let fits = |c: &char| {
            let fits = c.len_utf16() <= room;
            room = room.saturating_sub(c.len_utf16());
            fits
        };
        name = name.chars().take_while(fits).collect::<String>() + &ending;
    }
    // Windows drops these at the end, which would also turn `..` into something else.
    name.truncate(name.trim_end_matches(['.', ' ']).len());
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_uppercase();
    let device = match stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
    {
        Some(number) => {
            let mut digits = number.chars();
            matches!(digits.next(), Some('0'..='9' | '¹' | '²' | '³')) && digits.next().is_none()
        }
        None => ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem.as_str()),
    };
    if name.is_empty() || device {
        name.insert(0, '_');
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_stay_inside() {
        for (server, here) in [
            ("notes.txt", "notes.txt"),
            (".bashrc", ".bashrc"),
            ("..", "_"),
            ("", "_"),
            ("...", "_"),
            ("a/../b", "a_.._b"),
            (r"..\..\evil.exe", ".._.._evil.exe"),
            ("C:evil", "C_evil"),
            ("a:stream", "a_stream"),
            ("what?*.txt", "what__.txt"),
            ("con", "_con"),
            ("CON.txt", "_CON.txt"),
            ("nul .txt", "_nul .txt"),
            ("com1", "_com1"),
            ("COM².log", "_COM².log"),
            ("com10", "com10"),
            ("console", "console"),
            ("end. .", "end"),
            ("line\nbreak", "line_break"),
        ] {
            assert_eq!(local_name(server.as_bytes()), here, "{server:?}");
        }
        assert_eq!(local_name(b"\xBF.txt"), "\u{fffd}.txt");
        let long = local_name(format!("{}.txt", "ż🦀".repeat(150)).as_bytes());
        assert!(long.ends_with(".txt"));
        assert!((198..=200).contains(&long.encode_utf16().count()));
    }

    #[test]
    fn taken_names_get_a_number() {
        let folder = std::env::temp_dir().join(format!("inkeeper-unique-{}", std::process::id()));
        fs::create_dir_all(folder.join("dir.d")).unwrap();
        let _draft = Draft(folder.clone());
        let made = |name: &str| {
            let (path, _) = unique(&folder, name, true, |path| File::create_new(path)).unwrap();
            path.file_name().unwrap().to_str().unwrap().to_owned()
        };
        assert_eq!(made("a.txt"), "a.txt");
        // To Windows this is the same name.
        let same = if cfg!(windows) { "A" } else { "a" };
        assert_eq!(made(&format!("{same}.txt")), format!("{same} (2).txt"));
        assert_eq!(made("a.txt"), "a (3).txt");
        assert_eq!(made("b.tar.gz"), "b.tar.gz");
        assert_eq!(made("b.tar.gz"), "b (2).tar.gz");
        assert_eq!(made(".env"), ".env");
        assert_eq!(made(".env"), ".env (2)");
        assert_eq!(made("dir.d"), "dir (2).d");
        let (path, ()) = unique(&folder, "dir.d", false, |path| fs::create_dir(path)).unwrap();
        assert!(path.ends_with("dir.d (2)"));
    }
}
