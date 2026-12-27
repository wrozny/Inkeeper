//! Hands files of a server to another program of this computer, which stores them itself.

use crate::{
    files::{self, Entry, Files, Problem},
    transfer::{Failure, Progress, copy, local_name, numbered},
};
use std::{collections::HashSet, io::Write};

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// On the server.
    pub path: Vec<u8>,
    /// Where it belongs on this computer: names of folders and its own. Each is safe there.
    pub place: Vec<String>,
    pub folder: bool,
    pub size: u64,
    /// Seconds since 1970.
    pub modified: Option<u32>,
}

/// The file, or the folder with everything in it. A folder comes before its content.
pub async fn items(files: &Files, path: &[u8], entry: &Entry) -> Result<Vec<Item>, Problem> {
    let first = item(entry, path.to_vec(), Vec::new(), files::split(path).1);
    let mut folders = Vec::from_iter(entry.folder.then(|| first.clone()));
    let mut items = vec![first];
    while let Some(folder) = folders.pop() {
        let entries = match files.list(&folder.path).await {
            Ok(entries) => entries,
            Err(Problem::Gone(reason)) => return Err(Problem::Gone(reason)),
            Err(problem) if items.len() == 1 => return Err(problem),
            Err(_) => continue,
        };
        let mut taken = HashSet::new();
        for entry in entries {
            // Links to folders could lead round in circles or through the whole server.
            if entry.special || (entry.folder && entry.link) {
                continue;
            }
            let path = files::join(&folder.path, &entry.name);
            let mut item = item(&entry, path, folder.place.clone(), &entry.name);
            let name = item.place.pop().unwrap_or_default();
            // Windows does not tell `a` from `A`.
            let free = (1..)
                .map(|number| numbered(&name, number, !entry.folder))
                .find(|name| taken.insert(name.to_lowercase()));
            item.place.extend(free);
            if item.folder {
                folders.push(item.clone());
            }
            items.push(item);
        }
    }
    Ok(items)
}

/// A single file, or a folder that arrives as a zip.
pub fn one(path: &[u8], entry: &Entry) -> Item {
    let mut item = item(entry, path.to_vec(), Vec::new(), files::split(path).1);
    if entry.folder {
        item.folder = false;
        item.size = 0;
        item.modified = None;
        item.place = vec![format!("{}.zip", item.place.concat())];
    }
    item
}

fn item(entry: &Entry, path: Vec<u8>, mut place: Vec<String>, name: &[u8]) -> Item {
    place.push(local_name(name));
    Item {
        path,
        place,
        folder: entry.folder,
        size: entry.size,
        modified: entry.modified,
    }
}

/// Writes the content of a file. Needs a runtime with several threads.
pub async fn read(files: &Files, item: &Item, to: impl Write) -> Result<(), Failure> {
    copy(files, &item.path, item.size, to, &Progress::default()).await
}
