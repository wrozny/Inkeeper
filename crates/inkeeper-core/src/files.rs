//! The files of a server, over SFTP. Paths and names are bytes, because Linux allows any.

use crate::connection::Connection;
use futures_util::future::join_all;
use russh_sftp::{
    client::{RawSftpSession, error::Error},
    protocol::{FileAttributes, OpenFlags, SftpHandle, StatusCode},
};

/// How many questions about links are on their way at once. Asking one by one would take a whole
/// round trip for each.
const AT_ONCE: usize = 256;

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub name: Vec<u8>,
    /// Also true for a link to a folder.
    pub folder: bool,
    pub link: bool,
    /// A device, a pipe or the like, which has no content to copy. Reading one could last forever.
    pub special: bool,
    /// Size and time belong to the target of a link, if there is one.
    pub size: u64,
    /// Seconds since 1970.
    pub modified: Option<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Problem {
    Denied,
    Missing,
    /// The server answered with another error.
    Other(String),
    /// No answer: this `Files` cannot be used any more, but the connection may be fine.
    Gone(String),
}

impl From<Error> for Problem {
    fn from(error: Error) -> Self {
        match error {
            Error::Status(status) => match status.status_code {
                StatusCode::PermissionDenied => Self::Denied,
                StatusCode::NoSuchFile => Self::Missing,
                _ => Self::Other(status.error_message),
            },
            other => Self::Gone(other.to_string()),
        }
    }
}

pub struct Files {
    sftp: RawSftpSession,
}

impl Files {
    pub async fn open(connection: &Connection) -> Result<Self, Problem> {
        let gone = |error: russh::Error| Problem::Gone(error.to_string());
        let channel = connection.channel().await.map_err(gone)?;
        channel
            .request_subsystem(true, "sftp")
            .await
            .map_err(gone)?;
        let sftp = RawSftpSession::new(channel.into_stream());
        // Counts for each request, and many wait for each other on a slow line. A dead connection is
        // noticed much earlier, by the connection itself.
        sftp.set_timeout(120);
        sftp.init().await?;
        Ok(Self { sftp })
    }

    /// The folder in which the user starts.
    pub async fn home(&self) -> Result<Vec<u8>, Problem> {
        let answer = self.sftp.realpath(".").await?;
        let home = answer.files.into_iter().next();
        Ok(home.map_or(b"/".to_vec(), |file| file.filename.into_bytes()))
    }

    pub(crate) async fn open_file(&self, path: &[u8]) -> Result<SftpHandle, Problem> {
        let attributes = FileAttributes::empty();
        let opened = self.sftp.open(path, OpenFlags::READ, attributes).await?;
        Ok(opened.handle)
    }

    pub(crate) async fn close_file(&self, handle: SftpHandle) {
        // Nothing depends on the answer after reading.
        let _ = self.sftp.close(handle).await;
    }

    /// Reads `length` bytes, or fewer where the file ends.
    pub(crate) async fn read(
        &self,
        handle: &SftpHandle,
        offset: u64,
        length: usize,
    ) -> Result<Vec<u8>, Problem> {
        let mut bytes = Vec::new();
        // The server may give less than it was asked for.
        while bytes.len() < length {
            let at = offset + bytes.len() as u64;
            let left = (length - bytes.len()) as u32;
            match self.sftp.read(handle.clone(), at, left).await {
                Ok(part) if part.data.is_empty() => break,
                Ok(part) => bytes.extend(part.data),
                Err(Error::Status(status)) if status.status_code == StatusCode::Eof => break,
                Err(error) => return Err(error.into()),
            }
        }
        Ok(bytes)
    }

    /// What is in a folder: folders first, each group by name.
    pub async fn list(&self, folder: &[u8]) -> Result<Vec<Entry>, Problem> {
        let handle = self.sftp.opendir(folder).await?.handle;
        let mut entries = Vec::new();
        let result = loop {
            match self.sftp.readdir(handle.clone()).await {
                Ok(part) => entries.extend(part.files.into_iter().filter_map(|file| {
                    let name = file.filename.into_bytes();
                    (name != b"." && name != b"..").then(|| entry(name, &file.attrs))
                })),
                Err(Error::Status(status)) if status.status_code == StatusCode::Eof => break Ok(()),
                Err(error) => break Err(error),
            }
        };
        // The answer does not matter: the list is complete, or the reason why not is known.
        let _ = self.sftp.close(handle).await;
        result?;

        // The list describes the links themselves. Whether they can be opened depends on the target.
        let mut links: Vec<_> = entries.iter_mut().filter(|entry| entry.link).collect();
        for some in links.chunks_mut(AT_ONCE) {
            join_all(some.iter_mut().map(|link| async {
                // A broken link, or one that leads to itself, stays what it is.
                if let Ok(target) = self.sftp.stat(join(folder, &link.name)).await {
                    let name = std::mem::take(&mut link.name);
                    **link = Entry {
                        link: true,
                        ..entry(name, &target.attrs)
                    };
                }
            }))
            .await;
        }
        entries.sort_by_cached_key(|entry| {
            let name = String::from_utf8_lossy(&entry.name).to_lowercase();
            (!entry.folder, name, entry.name.clone())
        });
        Ok(entries)
    }
}

fn entry(name: Vec<u8>, attributes: &FileAttributes) -> Entry {
    Entry {
        name,
        folder: attributes.is_dir(),
        link: attributes.is_symlink(),
        special: attributes.permissions.is_some()
            && !attributes.is_dir()
            && !attributes.is_regular()
            && !attributes.is_symlink(),
        size: attributes.size.unwrap_or(0),
        modified: attributes.mtime,
    }
}

pub fn join(folder: &[u8], name: &[u8]) -> Vec<u8> {
    let mut path = folder.to_vec();
    if !path.ends_with(b"/") {
        path.push(b'/');
    }
    path.extend_from_slice(name);
    path
}
