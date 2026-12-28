//! Copies files and whole folders from this computer to a server.
//!
//! As in the other direction everything gets its own name at the very end. Nothing that exists is
//! replaced, unless the user has said so.

use crate::{
    files::{self, Entry, Files, Problem},
    remove,
    transfer::{PART, Progress, numbered},
};
use futures_util::stream::{self, FuturesUnordered, StreamExt};
use russh_sftp::protocol::SftpHandle;
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    sync::atomic::Ordering,
};
use tokio::task::block_in_place;

const PARTS: usize = 32;
const FILES: usize = 4;
/// How many questions and short orders are on their way at once.
const AT_ONCE: usize = 16;

/// What happens when the server has something with the same name.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Taken {
    /// The new one gets a number.
    #[default]
    KeepBoth,
    /// A file takes the place of a file. Of a folder only the files that are in both are replaced. A
    /// file and a folder never replace each other.
    Replace,
}

#[derive(Debug, PartialEq)]
pub struct Sent {
    pub path: Vec<u8>,
    /// What is missing in a folder: files that could not be read here or replaced there, and links to
    /// other folders. Each with its way from the folder on.
    pub skipped: Vec<String>,
}

#[derive(Debug, PartialEq)]
pub enum Failure {
    Server(Problem),
    /// The disk of the server.
    DiskFull,
    /// The file on this computer cannot be read.
    Unreadable(String),
}

impl From<Problem> for Failure {
    fn from(problem: Problem) -> Self {
        Self::Server(problem)
    }
}

pub(crate) fn unreadable(error: io::Error) -> Failure {
    Failure::Unreadable(error.to_string())
}

/// The name something of this computer gets on the server.
pub fn name(from: &Path) -> Vec<u8> {
    shown_name(from).into_bytes()
}

pub(crate) fn shown_name(from: &Path) -> String {
    let name = from.file_name().unwrap_or(from.as_os_str());
    name.to_string_lossy().into_owned()
}

/// Which of these names a folder has already.
pub async fn taken(files: &Files, folder: &[u8], names: Vec<Vec<u8>>) -> Vec<Vec<u8>> {
    let questions = stream::iter(names).map(|name| async move {
        let there = files.is_folder_itself(&files::join(folder, &name)).await;
        there.is_ok().then_some(name)
    });
    let answers = questions.buffered(AT_ONCE);
    answers.filter_map(async |name| name).collect().await
}

/// The name under which an upload is on its way. The same `number` gives the same one, so that a
/// second attempt finds what the first has left.
pub fn draft(from: &Path, folder: &[u8], number: u64) -> Vec<u8> {
    let mut draft = b".".to_vec();
    // Linux allows 255 bytes.
    let name = name(from);
    draft.extend(&name[..name.len().min(200)]);
    draft.extend(format!(".{number:x}.inkeeper-part").as_bytes());
    files::join(folder, &draft)
}

/// Deletes what an upload that was stopped has left behind.
pub async fn discard(files: &Files, draft: &[u8]) -> Result<(), Problem> {
    let folder = match files.is_folder_itself(draft).await {
        Err(Problem::Missing) => return Ok(()),
        folder => folder?,
    };
    let entry = Entry {
        name: files::split(draft).1.to_vec(),
        folder,
        link: false,
        special: false,
        size: 0,
        modified: None,
    };
    match remove::remove(files, draft, &entry, &Progress::default()).await {
        Err(remove::Failure::Left { problem, .. }) => Err(problem),
        Err(remove::Failure::Gone(reason)) => Err(Problem::Gone(reason)),
        Err(remove::Failure::Protected) | Ok(()) => Ok(()),
    }
}

/// Copies a file or a folder of this computer into a folder of the server. Needs a runtime with
/// several threads.
pub async fn upload(
    files: &Files,
    from: &Path,
    folder: &[u8],
    number: u64,
    taken: Taken,
    progress: &Progress,
) -> Result<Sent, Failure> {
    let about = fs::metadata(from).map_err(unreadable)?;
    let draft = draft(from, folder, number);
    discard(files, &draft).await?;
    let sent = async {
        let mut skipped = if about.is_dir() {
            files.make_folder(&draft).await?;
            upload_folder(files, from, &draft, progress).await?
        } else {
            progress.total.store(about.len(), Ordering::Relaxed);
            let file = File::open(from).map_err(unreadable)?;
            copy(files, file, &draft, progress).await?;
            Vec::new()
        };
        let name = name(from);
        let path = match taken {
            Taken::KeepBoth => settle(files, &draft, folder, &name, !about.is_dir()).await?,
            Taken::Replace => {
                let is_file = !about.is_dir();
                put_over(files, &draft, folder, &name, is_file, &mut skipped).await?
            }
        };
        Ok(Sent { path, skipped })
    };
    let sent = sent.await;
    if let Err(failure) = sent {
        let full = is_full(files, folder, &failure).await;
        let _ = discard(files, &draft).await;
        return Err(if full { Failure::DiskFull } else { failure });
    }
    sent
}

/// Copies one file to a path that is free.
pub(crate) async fn send(
    files: &Files,
    from: &Path,
    folder: &[u8],
    to: &[u8],
    progress: &Progress,
) -> Result<(), Failure> {
    let file = File::open(from).map_err(unreadable)?;
    let size = file.metadata().map_err(unreadable)?.len();
    progress.total.store(size, Ordering::Relaxed);
    match copy(files, file, to, progress).await {
        Err(failure) if is_full(files, folder, &failure).await => Err(Failure::DiskFull),
        result => result,
    }
}

/// A full disk has no answer of its own in SFTP, only "failure".
async fn is_full(files: &Files, folder: &[u8], failure: &Failure) -> bool {
    matches!(failure, Failure::Server(Problem::Other(_)))
        && files.room(folder).await.is_some_and(|room| room < 1 << 20)
}

/// Gives the draft its name, or the next free one like `name (2)`.
async fn settle(
    files: &Files,
    draft: &[u8],
    folder: &[u8],
    name: &[u8],
    is_file: bool,
) -> Result<Vec<u8>, Problem> {
    let name = String::from_utf8_lossy(name);
    let mut number = 1;
    loop {
        let path = files::join(folder, numbered(&name, number, is_file).as_bytes());
        // Renaming a folder could take the place of an empty one, so the name has to be free.
        match files.is_folder_itself(&path).await {
            Err(Problem::Missing) => match files.rename(draft, &path).await {
                Ok(()) => return Ok(path),
                // Someone was faster and took the name.
                Err(Problem::Other(_)) if files.is_folder_itself(&path).await.is_ok() => {}
                Err(problem) => return Err(problem),
            },
            Err(problem) => return Err(problem),
            Ok(_) => {}
        }
        number += 1;
        if number > 10_000 {
            return Err(Problem::Other(String::new()));
        }
    }
}

/// Gives the draft its name, in the place of what has it now.
pub(crate) async fn put_over(
    files: &Files,
    draft: &[u8],
    folder: &[u8],
    name: &[u8],
    is_file: bool,
    skipped: &mut Vec<String>,
) -> Result<Vec<u8>, Problem> {
    let path = files::join(folder, name);
    match files.folder_and_rights(&path).await {
        Ok((is_folder, rights)) if is_folder != is_file => {
            if is_file {
                replace(files, draft, &path, rights).await?;
            } else {
                let shown = String::from_utf8_lossy(name).into_owned();
                merge(files, draft, &path, shown, skipped).await?;
                // Everything is where it belongs, whether this works or not.
                let _ = discard(files, draft).await;
            }
            Ok(path)
        }
        Ok(_) | Err(Problem::Missing) => settle(files, draft, folder, name, is_file).await,
        Err(problem) => Err(problem),
    }
}

/// Puts a file in the place of another one, which hands on its rights. A link stays, and what it
/// leads to is replaced.
async fn replace(
    files: &Files,
    from: &[u8],
    to: &[u8],
    rights: Option<u32>,
) -> Result<(), Problem> {
    let to = files.real_path(to).await?;
    if let Some(rights) = rights {
        // Not every file system knows them.
        if let Err(Problem::Gone(reason)) = files.set_rights(from, rights).await {
            return Err(Problem::Gone(reason));
        }
    }
    files.rename_over(from, &to).await
}

/// Moves what is in a folder into another one that is there already.
async fn merge(
    files: &Files,
    from: &[u8],
    to: &[u8],
    shown: String,
    skipped: &mut Vec<String>,
) -> Result<(), Problem> {
    let mut folders = vec![(from.to_vec(), to.to_vec(), shown)];
    while let Some((from, to, shown)) = folders.pop() {
        let there = match files.list(&to).await {
            Ok(entries) => entries,
            Err(Problem::Gone(reason)) => return Err(Problem::Gone(reason)),
            Err(_) => {
                skipped.push(shown);
                continue;
            }
        };
        let is_folder: HashMap<Vec<u8>, bool> = (there.into_iter())
            .map(|entry| (entry.name, entry.folder))
            .collect();
        let mut moves = stream::iter(files.list_itself(&from).await?)
            .map(|entry| {
                let (from, to) = (&from, &to);
                let there = is_folder.get(&entry.name).copied();
                async move {
                    let path = files::join(from, &entry.name);
                    if there == Some(true) && entry.folder {
                        return (entry.name, Ok(true));
                    }
                    let moved = put_over_one(files, &path, to, &entry, there).await;
                    (entry.name, moved.map(|()| false))
                }
            })
            .buffer_unordered(AT_ONCE);
        while let Some((name, moved)) = moves.next().await {
            let inner = format!("{shown}/{}", String::from_utf8_lossy(&name));
            match moved {
                Ok(false) => {}
                Ok(true) => {
                    folders.push((files::join(&from, &name), files::join(&to, &name), inner));
                }
                Err(Problem::Gone(reason)) => return Err(Problem::Gone(reason)),
                Err(_) => skipped.push(inner),
            }
        }
    }
    Ok(())
}

/// Moves a file or a folder into another folder, over a file with the same name.
async fn put_over_one(
    files: &Files,
    from: &[u8],
    folder: &[u8],
    entry: &Entry,
    there: Option<bool>,
) -> Result<(), Problem> {
    let to = files::join(folder, &entry.name);
    match there {
        None => files.rename(from, &to).await,
        Some(false) if !entry.folder => {
            let rights = files.folder_and_rights(&to).await;
            replace(files, from, &to, rights.ok().and_then(|about| about.1)).await
        }
        Some(_) => settle(files, from, folder, &entry.name, !entry.folder)
            .await
            .map(drop),
    }
}

/// Fills a folder on the server and tells what had to be left out.
async fn upload_folder(
    files: &Files,
    from: &Path,
    to: &[u8],
    progress: &Progress,
) -> Result<Vec<String>, Failure> {
    let (mut jobs, mut skipped, mut size) = (Vec::new(), Vec::new(), 0);
    let mut folders = vec![(from.to_owned(), to.to_owned(), shown_name(from))];
    while let Some((from, to, shown)) = folders.pop() {
        let entries = match block_in_place(|| fs::read_dir(&from)) {
            Ok(entries) => entries,
            Err(error) if folders.is_empty() && jobs.is_empty() && skipped.is_empty() => {
                return Err(unreadable(error));
            }
            Err(_) => {
                skipped.push(shown);
                continue;
            }
        };
        for entry in entries.flatten() {
            let (path, inner) = (entry.path(), files::join(&to, &name(&entry.path())));
            let shown = format!("{shown}/{}", shown_name(&path));
            let link = entry.file_type().is_ok_and(|kind| kind.is_symlink());
            match fs::metadata(&path) {
                // Links to folders could lead round in circles.
                Ok(about) if about.is_dir() && !link => {
                    files.make_folder(&inner).await?;
                    folders.push((path, inner, shown));
                }
                Ok(about) if about.is_file() => {
                    size += about.len();
                    jobs.push((path, inner, shown));
                }
                _ => skipped.push(shown),
            }
        }
    }
    progress.total.store(size, Ordering::Relaxed);

    let mut copies = stream::iter(jobs)
        .map(|(from, to, shown): (PathBuf, Vec<u8>, String)| async move {
            let sent = async {
                let file = File::open(from).map_err(unreadable)?;
                copy(files, file, &to, progress).await
            };
            (shown, sent.await)
        })
        .buffer_unordered(FILES);
    while let Some((shown, result)) = copies.next().await {
        match result {
            Err(Failure::Unreadable(_)) => skipped.push(shown),
            result => result?,
        }
    }
    Ok(skipped)
}

async fn copy(
    files: &Files,
    mut from: File,
    to: &[u8],
    progress: &Progress,
) -> Result<(), Failure> {
    let handle = files.create_file(to).await?;
    let result = write(files, &mut from, &handle, progress).await;
    let closed = files.close_written(handle).await;
    result?;
    Ok(closed?)
}

async fn write(
    files: &Files,
    from: &mut File,
    handle: &SftpHandle,
    progress: &Progress,
) -> Result<(), Failure> {
    let mut parts = FuturesUnordered::new();
    let (mut offset, mut ended) = (0, false);
    loop {
        while parts.len() < PARTS && !ended {
            let mut part = Vec::with_capacity(PART);
            block_in_place(|| from.by_ref().take(PART as u64).read_to_end(&mut part))
                .map_err(unreadable)?;
            ended = part.len() < PART;
            if part.is_empty() {
                break;
            }
            let (at, length) = (offset, part.len() as u64);
            offset += length;
            parts.push(async move {
                files.write(handle, at, part).await?;
                Ok::<_, Problem>(length)
            });
        }
        match parts.next().await {
            Some(length) => {
                progress.done.fetch_add(length?, Ordering::Relaxed);
            }
            None => return Ok(()),
        }
    }
}
