//! Copies files and whole folders from this computer to a server.
//!
//! As in the other direction everything gets its own name at the very end, and nothing that exists
//! is ever replaced.

use crate::{
    files::{self, Entry, Files, Problem},
    remove,
    transfer::{PART, Progress, numbered},
};
use futures_util::stream::{self, FuturesUnordered, StreamExt};
use russh_sftp::protocol::SftpHandle;
use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    sync::atomic::Ordering,
};
use tokio::task::block_in_place;

const PARTS: usize = 32;
const FILES: usize = 4;

#[derive(Debug, PartialEq)]
pub struct Sent {
    pub path: Vec<u8>,
    /// Files in a folder that could not be read, and links to other folders.
    pub skipped: usize,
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

fn name(from: &Path) -> Vec<u8> {
    let name = from.file_name().unwrap_or(from.as_os_str());
    name.to_string_lossy().into_owned().into_bytes()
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
    progress: &Progress,
) -> Result<Sent, Failure> {
    let about = fs::metadata(from).map_err(unreadable)?;
    let draft = draft(from, folder, number);
    discard(files, &draft).await?;
    let sent = async {
        let skipped = if about.is_dir() {
            files.make_folder(&draft).await?;
            upload_folder(files, from, &draft, progress).await?
        } else {
            progress.total.store(about.len(), Ordering::Relaxed);
            let file = File::open(from).map_err(unreadable)?;
            copy(files, file, &draft, progress).await?;
            0
        };
        let path = settle(files, &draft, folder, &name(from), !about.is_dir()).await?;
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

/// Fills a folder on the server and tells how much had to be left out.
async fn upload_folder(
    files: &Files,
    from: &Path,
    to: &[u8],
    progress: &Progress,
) -> Result<usize, Failure> {
    let (mut jobs, mut skipped, mut size) = (Vec::new(), 0, 0);
    let mut folders = vec![(from.to_owned(), to.to_owned())];
    while let Some((from, to)) = folders.pop() {
        let entries = match block_in_place(|| fs::read_dir(&from)) {
            Ok(entries) => entries,
            Err(error) if folders.is_empty() && jobs.is_empty() && size == 0 && skipped == 0 => {
                return Err(unreadable(error));
            }
            Err(_) => {
                skipped += 1;
                continue;
            }
        };
        for entry in entries.flatten() {
            let (path, inner) = (entry.path(), files::join(&to, &name(&entry.path())));
            let link = entry.file_type().is_ok_and(|kind| kind.is_symlink());
            match fs::metadata(&path) {
                // Links to folders could lead round in circles.
                Ok(about) if about.is_dir() && !link => {
                    files.make_folder(&inner).await?;
                    folders.push((path, inner));
                }
                Ok(about) if about.is_file() => {
                    size += about.len();
                    jobs.push((path, inner));
                }
                _ => skipped += 1,
            }
        }
    }
    progress.total.store(size, Ordering::Relaxed);

    let mut copies = stream::iter(jobs)
        .map(|(from, to): (PathBuf, Vec<u8>)| async move {
            let file = File::open(from).map_err(unreadable)?;
            copy(files, file, &to, progress).await
        })
        .buffer_unordered(FILES);
    while let Some(result) = copies.next().await {
        match result {
            Err(Failure::Unreadable(_)) => skipped += 1,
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
