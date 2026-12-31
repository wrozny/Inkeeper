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

    /// Makes a new file for writing. Nothing with this name may exist.
    pub(crate) async fn create_file(&self, path: &[u8]) -> Result<SftpHandle, Problem> {
        let flags = OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE;
        let opened = self.sftp.open(path, flags, FileAttributes::empty()).await?;
        Ok(opened.handle)
    }

    pub(crate) async fn write(
        &self,
        handle: &SftpHandle,
        offset: u64,
        bytes: Vec<u8>,
    ) -> Result<(), Problem> {
        self.sftp.write(handle.clone(), offset, bytes).await?;
        Ok(())
    }

    /// After writing the answer matters: some file systems report a full disk only here.
    pub(crate) async fn close_written(&self, handle: SftpHandle) -> Result<(), Problem> {
        self.sftp.close(handle).await?;
        Ok(())
    }

    pub(crate) async fn make_folder(&self, path: &[u8]) -> Result<(), Problem> {
        self.sftp.mkdir(path, FileAttributes::empty()).await?;
        Ok(())
    }

    /// Fails when a file with the new name exists.
    pub(crate) async fn rename(&self, from: &[u8], to: &[u8]) -> Result<(), Problem> {
        self.sftp.rename(from, to).await?;
        Ok(())
    }

    /// Gives a file its name also when another one has it, which is gone then.
    pub(crate) async fn rename_over(&self, from: &[u8], to: &[u8]) -> Result<(), Problem> {
        match self.sftp.posix_rename(from, to).await {
            Err(Error::Status(status)) if status.status_code == StatusCode::OpUnsupported => {
                self.remove(to).await?;
                self.rename(from, to).await
            }
            result => Ok(result.map(drop)?),
        }
    }

    /// Whether a path leads to a folder, and who may do what with it.
    pub(crate) async fn folder_and_rights(
        &self,
        path: &[u8],
    ) -> Result<(bool, Option<u32>), Problem> {
        let attributes = self.sftp.stat(path).await?.attrs;
        Ok((attributes.is_dir(), attributes.permissions))
    }

    pub(crate) async fn set_rights(&self, path: &[u8], rights: u32) -> Result<(), Problem> {
        let mut attributes = FileAttributes::empty();
        attributes.permissions = Some(rights & 0o7777);
        self.sftp.setstat(path, attributes).await?;
        Ok(())
    }

    /// Whether this is a folder and no link to one. An error when there is nothing.
    pub(crate) async fn is_folder_itself(&self, path: &[u8]) -> Result<bool, Problem> {
        Ok(self.sftp.lstat(path).await?.attrs.is_dir())
    }

    /// Size and time of the last change.
    pub(crate) async fn size_and_time(&self, path: &[u8]) -> Result<(u64, u32), Problem> {
        let attributes = self.sftp.stat(path).await?.attrs;
        Ok((attributes.size.unwrap_or(0), attributes.mtime.unwrap_or(0)))
    }

    /// Brings size and time of files that were listed before up to date. One that is gone stays as it was.
    pub async fn refresh(&self, files: &mut [(Vec<u8>, Entry)]) {
        let all = files.iter_mut().map(async |(path, entry)| {
            if let Ok((size, modified)) = self.size_and_time(path).await {
                entry.size = size;
                entry.modified = Some(modified);
            }
        });
        futures_util::future::join_all(all).await;
    }

    /// Free bytes on the disk a folder is on, if the server tells.
    pub(crate) async fn room(&self, folder: &[u8]) -> Option<u64> {
        let disk = self.sftp.statvfs(folder).await.ok()?;
        Some(disk.blocks_avail.saturating_mul(disk.fragment_size))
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

    /// Where a path leads once all links are followed.
    pub async fn real_path(&self, path: &[u8]) -> Result<Vec<u8>, Problem> {
        let answer = self.sftp.realpath(path).await?;
        let real = answer.files.into_iter().next();
        Ok(real.map_or(path.to_vec(), |file| file.filename.into_bytes()))
    }

    /// The same for a path that may be new: then its folder has to be there. A link that leads nowhere
    /// is an error, because writing would make what it leads to.
    pub async fn resolve(&self, path: &[u8]) -> Result<Vec<u8>, Problem> {
        match self.sftp.lstat(path).await.map_err(Problem::from) {
            Ok(_) => {
                self.sftp.stat(path).await?;
                self.real_path(path).await
            }
            Err(Problem::Missing) => {
                let (folder, name) = split(path);
                self.sftp.stat(folder).await?;
                Ok(join(&self.real_path(folder).await?, name))
            }
            Err(problem) => Err(problem),
        }
    }

    /// Deletes a file or a link, but never what the link leads to.
    pub(crate) async fn remove(&self, path: &[u8]) -> Result<(), Problem> {
        self.sftp.remove(path).await?;
        Ok(())
    }

    /// Deletes an empty folder.
    pub(crate) async fn remove_folder(&self, path: &[u8]) -> Result<(), Problem> {
        self.sftp.rmdir(path).await?;
        Ok(())
    }

    /// What is in a folder, in no order. Links are described themselves and never count as folders.
    pub(crate) async fn list_itself(&self, folder: &[u8]) -> Result<Vec<Entry>, Problem> {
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
        Ok(entries)
    }

    /// What is in a folder: folders first, each group by name.
    pub async fn list(&self, folder: &[u8]) -> Result<Vec<Entry>, Problem> {
        let mut entries = self.list_itself(folder).await?;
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

/// The folder a path is in, and its own name.
pub fn split(path: &[u8]) -> (&[u8], &[u8]) {
    match path.iter().rposition(|byte| *byte == b'/') {
        Some(0) => (b"/", &path[1..]),
        Some(at) => (&path[..at], &path[at + 1..]),
        None => (b".", path),
    }
}

/// Whether the server or the login would stop working without this: the root, the folders every
/// Linux has there, and the home folder with those above it.
pub fn is_protected(path: &[u8], home: &[u8]) -> bool {
    const SYSTEM: &[&str] = &[
        "bin", "boot", "dev", "etc", "home", "lib", "lib32", "lib64", "libx32", "media", "mnt",
        "opt", "proc", "root", "run", "sbin", "snap", "srv", "sys", "tmp", "usr", "var",
    ];
    let parts = |path: &[u8]| -> Vec<Vec<u8>> {
        path.split(|byte| *byte == b'/')
            .filter(|part| !part.is_empty() && *part != b".")
            .map(<[u8]>::to_vec)
            .collect()
    };
    let (path, home) = (parts(path), parts(home));
    match path.as_slice() {
        [] => true,
        [name] if SYSTEM.iter().any(|system| system.as_bytes() == name) => true,
        path => home.starts_with(path) || path.contains(&b"..".to_vec()),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_has_to_stay() {
        let home = b"/home/ubuntu";
        for path in [
            "/",
            "//",
            "/etc",
            "/etc/",
            "/home",
            "/home/ubuntu",
            "/home/./ubuntu/",
            "/srv/..",
        ] {
            assert!(is_protected(path.as_bytes(), home), "{path}");
        }
        for path in [
            "/data",
            "/etc/nginx",
            "/home/ubuntu2",
            "/home/ubuntu/etc",
            "/home/ubuntu/..notes",
        ] {
            assert!(!is_protected(path.as_bytes(), home), "{path}");
        }
        assert_eq!(split(b"/a/b"), (&b"/a"[..], &b"b"[..]));
        assert_eq!(split(b"/a"), (&b"/"[..], &b"a"[..]));
    }
}
