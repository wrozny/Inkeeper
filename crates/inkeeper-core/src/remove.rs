//! Deletes files and folders on a server. There is no bin to get them back from.

use crate::{
    files::{self, Entry, Files, Problem},
    transfer::Progress,
};
use futures_util::stream::{self, StreamExt};
use std::{collections::HashSet, sync::atomic::Ordering};

/// How many folders are read and how many things are deleted at once. One by one would take a round
/// trip for each.
const FOLDERS: usize = 16;
const FILES: usize = 64;

#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    /// The server or the login would not work without it.
    Protected,
    /// The rest is deleted. Names the first thing that is left, and why.
    Left {
        path: Vec<u8>,
        problem: Problem,
        count: usize,
    },
    /// The connection is lost, so nobody knows how far it got.
    Gone(String),
}

/// Deletes a file, a link or a folder with everything in it. Links are never followed. `progress`
/// counts what is deleted.
pub async fn remove(
    files: &Files,
    path: &[u8],
    entry: &Entry,
    progress: &Progress,
) -> Result<(), Failure> {
    // A link in the path could lead to a place that has to stay.
    let home = files.home().await.map_err(whole(path))?;
    let (parent, name) = files::split(path);
    let parent = files.real_path(parent).await.map_err(whole(path))?;
    if files::is_protected(&files::join(&parent, name), &home) {
        return Err(Failure::Protected);
    }

    let mut left = Left::default();
    if entry.link || !entry.folder {
        left.check(path, files.remove(path).await)?;
        progress.done.fetch_add(1, Ordering::Relaxed);
        return left.result();
    }

    // Level by level down, deleting the files, and then up again, deleting the empty folders.
    let mut levels = vec![vec![path.to_vec()]];
    while let Some(level) = levels.last().filter(|level| !level.is_empty()) {
        let (mut doomed, mut below) = (Vec::new(), Vec::new());
        let mut lists = stream::iter(level.clone())
            .map(|folder: Vec<u8>| async move {
                let entries = files.list_itself(&folder).await;
                (folder, entries)
            })
            .buffer_unordered(FOLDERS);
        while let Some((folder, entries)) = lists.next().await {
            match entries {
                Ok(entries) => {
                    for entry in entries {
                        let path = files::join(&folder, &entry.name);
                        if entry.folder {
                            below.push(path);
                        } else {
                            doomed.push(path);
                        }
                    }
                }
                Err(problem) => left.check(&folder, Err(problem))?,
            }
        }
        drop(lists);
        left.delete(doomed, progress, |path| async move {
            let result = files.remove(&path).await;
            (path, result)
        })
        .await?;
        levels.push(below);
    }
    for level in levels.into_iter().rev() {
        let empty = level
            .into_iter()
            .filter(|folder| !left.above.contains(folder))
            .collect();
        left.delete(empty, progress, |path| async move {
            let result = files.remove_folder(&path).await;
            (path, result)
        })
        .await?;
    }
    left.result()
}

fn whole(path: &[u8]) -> impl Fn(Problem) -> Failure {
    move |problem| match problem {
        Problem::Gone(reason) => Failure::Gone(reason),
        problem => Failure::Left {
            path: path.to_vec(),
            problem,
            count: 1,
        },
    }
}

/// What could not be deleted.
#[derive(Default)]
struct Left {
    first: Option<(Vec<u8>, Problem)>,
    count: usize,
    /// These folders cannot be deleted either, which is no news.
    above: HashSet<Vec<u8>>,
}

impl Left {
    async fn delete<F: Future<Output = (Vec<u8>, Result<(), Problem>)>>(
        &mut self,
        paths: Vec<Vec<u8>>,
        progress: &Progress,
        delete: impl Fn(Vec<u8>) -> F,
    ) -> Result<(), Failure> {
        let mut results = stream::iter(paths).map(delete).buffer_unordered(FILES);
        while let Some((path, result)) = results.next().await {
            if result.is_ok() {
                progress.done.fetch_add(1, Ordering::Relaxed);
            }
            self.check(&path, result)?;
        }
        Ok(())
    }

    fn check(&mut self, path: &[u8], result: Result<(), Problem>) -> Result<(), Failure> {
        match result {
            // Someone else was faster.
            Ok(()) | Err(Problem::Missing) => {}
            Err(Problem::Gone(reason)) => return Err(Failure::Gone(reason)),
            Err(problem) => {
                self.count += 1;
                self.first.get_or_insert((path.to_vec(), problem));
                let mut folder = path;
                while self.above.insert(folder.to_vec()) && folder != b"/" {
                    folder = files::split(folder).0;
                }
            }
        }
        Ok(())
    }

    fn result(self) -> Result<(), Failure> {
        match self.first {
            None => Ok(()),
            Some((path, problem)) => Err(Failure::Left {
                path,
                problem,
                count: self.count,
            }),
        }
    }
}
