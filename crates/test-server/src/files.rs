//! SFTP on a folder of this computer, which plays the whole file system of a server.
//!
//! Windows cannot hold everything Linux can, so some names stand for something else:
//! `%BF` in a name is that byte, `locked…` may not be opened or deleted, `fixed` not replaced, `x.@link` is the link `x` to the path
//! in the file, and `x.@many` is a folder `x` with as many files as the number in the file.

use russh_sftp::{
    protocol::{
        Attrs, Data, File, FileAttributes, FileMode, Handle, Name, OpenFlags, Packet, SftpHandle,
        SftpString, Status, StatusCode, Version,
    },
    server::Handler,
};
use std::{
    collections::HashMap,
    fs,
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::Duration,
};

const HOME: &str = "/home/ubuntu";
/// As many as OpenSSH puts into one answer.
const PART: usize = 100;

pub struct Files {
    pub root: PathBuf,
    /// Plays a slow line.
    pub delay: Duration,
    pub open: HashMap<Vec<u8>, Vec<File>>,
    pub reading: HashMap<Vec<u8>, fs::File>,
}

enum Found {
    Folder(PathBuf),
    File(PathBuf),
    Many(usize),
}

fn encode(name: &[u8]) -> String {
    String::from_utf8(name.to_vec())
        .unwrap_or_else(|_| name.iter().map(|byte| encoded(*byte)).collect())
}

fn encoded(byte: u8) -> String {
    if byte.is_ascii() {
        char::from(byte).to_string()
    } else {
        format!("%{byte:02X}")
    }
}

fn decode(name: &str) -> Vec<u8> {
    let (mut bytes, mut rest) = (Vec::new(), name.as_bytes());
    while let Some((&first, after)) = rest.split_first() {
        let code = after
            .get(..2)
            .and_then(|code| std::str::from_utf8(code).ok());
        match code.and_then(|code| u8::from_str_radix(code, 16).ok()) {
            Some(byte) if first == b'%' => {
                bytes.push(byte);
                rest = &after[2..];
            }
            _ => {
                bytes.push(first);
                rest = after;
            }
        }
    }
    bytes
}

fn is_locked(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.to_string_lossy().starts_with("locked"))
}

fn beside(path: &Path, ending: &str) -> PathBuf {
    path.with_file_name(format!(
        "{}{ending}",
        path.file_name().unwrap_or_default().display()
    ))
}

impl Files {
    async fn wait(&self) {
        // On Windows even no time at all would be some milliseconds.
        if !self.delay.is_zero() {
            tokio::time::sleep(self.delay).await;
        }
    }

    /// Follows the path and all links in it.
    fn find(&self, path: &[u8], hops: u8) -> Result<Found, StatusCode> {
        let mut at = Found::Folder(self.root.clone());
        for part in path
            .split(|byte| *byte == b'/')
            .filter(|part| !part.is_empty())
        {
            let place = match at {
                Found::Folder(folder) => folder.join(encode(part)),
                Found::Many(_) => {
                    at = Found::File(self.root.clone());
                    continue;
                }
                Found::File(_) => return Err(StatusCode::NoSuchFile),
            };
            at = if let Ok(target) = fs::read_to_string(beside(&place, ".@link")) {
                if hops == 0 {
                    return Err(StatusCode::Failure);
                }
                self.find(target.trim().as_bytes(), hops - 1)?
            } else if let Ok(count) = fs::read_to_string(beside(&place, ".@many")) {
                Found::Many(count.trim().parse().expect("a number"))
            } else if place.is_dir() {
                Found::Folder(place)
            } else if place.exists() {
                Found::File(place)
            } else {
                return Err(StatusCode::NoSuchFile);
            };
        }
        Ok(at)
    }

    /// Where a file, a folder or a link itself is on this computer.
    fn place(&self, path: &[u8]) -> Result<PathBuf, StatusCode> {
        let at = path.iter().rposition(|byte| *byte == b'/').unwrap_or(0);
        match self.find(&path[..at], 8)? {
            Found::Folder(folder) => Ok(folder.join(encode(&path[at + 1..]))),
            _ => Err(StatusCode::NoSuchFile),
        }
    }

    fn list(&self, path: &[u8]) -> Result<Vec<File>, StatusCode> {
        let folder = match self.find(path, 8)? {
            Found::Folder(folder) => folder,
            Found::Many(count) => {
                let files = (0..count).map(|at| {
                    File::new(
                        format!("file-{at:05}.txt"),
                        attributes(FileMode::REG, at as u64, 0),
                    )
                });
                return Ok(files.collect());
            }
            Found::File(_) => return Err(StatusCode::Failure),
        };
        if is_locked(&folder) {
            return Err(StatusCode::PermissionDenied);
        }
        let entries = fs::read_dir(folder)
            .map_err(|_| StatusCode::Failure)?
            .flatten();
        let mut files = vec![
            File::new(".", attributes(FileMode::DIR, 0, 0)),
            File::new("..", attributes(FileMode::DIR, 0, 0)),
        ];
        files.extend(entries.map(|entry| {
            let name = entry.file_name().into_string().expect("a readable name");
            if let Some(name) = name.strip_suffix(".@link") {
                File::new(decode(name), attributes(FileMode::LNK, 9, 0))
            } else if let Some(name) = name.strip_suffix(".@many") {
                File::new(decode(name), attributes(FileMode::DIR, 0, 0))
            } else {
                File::new(decode(&name), real(&entry.path()))
            }
        }));
        Ok(files)
    }
}

fn attributes(kind: FileMode, size: u64, modified: u32) -> FileAttributes {
    let mut attributes = FileAttributes::empty();
    attributes.size = Some(size);
    attributes.permissions = Some(0o644);
    attributes.atime = Some(modified);
    attributes.mtime = Some(modified);
    attributes.set_type(kind);
    attributes
}

fn real(path: &Path) -> FileAttributes {
    let about = fs::metadata(path).expect("a file that exists");
    let modified = about
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok());
    let mut found = attributes(
        if about.is_dir() {
            FileMode::DIR
        } else {
            FileMode::REG
        },
        about.len(),
        modified.map_or(0, |time| time.as_secs() as u32),
    );
    // Of the rights only the one to write is played.
    if about.permissions().readonly() {
        found.permissions = found.permissions.map(|rights| rights & !0o200);
    }
    found
}

impl Handler for Files {
    type Error = StatusCode;

    fn unimplemented(&self) -> StatusCode {
        StatusCode::OpUnsupported
    }

    async fn init(&mut self, _: u32, _: HashMap<String, String>) -> Result<Version, StatusCode> {
        Ok(Version::new())
    }

    async fn realpath(&mut self, id: u32, path: SftpString) -> Result<Name, StatusCode> {
        let path = match self.find(path.as_bytes(), 8) {
            _ if path == "." => HOME.into(),
            Ok(Found::Folder(real) | Found::File(real)) => {
                let inside = real.strip_prefix(&self.root).expect("below the root");
                let mut path = Vec::new();
                for part in inside {
                    path.push(b'/');
                    path.extend(decode(part.to_str().expect("a readable name")));
                }
                SftpString::from(if path.is_empty() { b"/".to_vec() } else { path })
            }
            _ => path,
        };
        Ok(Name {
            id,
            files: vec![File::dummy(path)],
        })
    }

    async fn stat(&mut self, id: u32, path: SftpString) -> Result<Attrs, StatusCode> {
        let attrs = match self.find(path.as_bytes(), 8)? {
            Found::Folder(path) | Found::File(path) => real(&path),
            Found::Many(_) => attributes(FileMode::DIR, 0, 0),
        };
        Ok(Attrs { id, attrs })
    }

    async fn opendir(&mut self, id: u32, path: SftpString) -> Result<Handle, StatusCode> {
        let mut files = self.list(path.as_bytes())?;
        files.reverse();
        let handle = id.to_string().into_bytes();
        self.open.insert(handle.clone(), files);
        Ok(Handle {
            id,
            handle: handle.into(),
        })
    }

    async fn readdir(&mut self, id: u32, handle: SftpHandle) -> Result<Name, StatusCode> {
        self.wait().await;
        let left = self
            .open
            .get_mut(handle.as_bytes())
            .ok_or(StatusCode::Failure)?;
        if left.is_empty() {
            return Err(StatusCode::Eof);
        }
        let mut files = left.split_off(left.len().saturating_sub(PART));
        files.reverse();
        Ok(Name { id, files })
    }

    async fn remove(&mut self, _: u32, path: SftpString) -> Result<Status, StatusCode> {
        self.wait().await;
        let place = self.place(path.as_bytes())?;
        if is_locked(&place) {
            return Err(StatusCode::PermissionDenied);
        }
        let link = beside(&place, ".@link");
        if place.is_dir() {
            return Err(StatusCode::Failure);
        }
        fs::remove_file(if link.exists() { link } else { place })
            .map_err(|_| StatusCode::NoSuchFile)?;
        Err(StatusCode::Ok)
    }

    async fn rmdir(&mut self, _: u32, path: SftpString) -> Result<Status, StatusCode> {
        let place = self.place(path.as_bytes())?;
        if is_locked(&place) {
            return Err(StatusCode::PermissionDenied);
        }
        fs::remove_dir(place).map_err(|_| StatusCode::Failure)?;
        Err(StatusCode::Ok)
    }

    async fn close(&mut self, _: u32, handle: SftpHandle) -> Result<Status, StatusCode> {
        self.open.remove(handle.as_bytes());
        self.reading.remove(handle.as_bytes());
        Err(StatusCode::Ok)
    }

    async fn open(
        &mut self,
        id: u32,
        path: SftpString,
        flags: OpenFlags,
        _: FileAttributes,
    ) -> Result<Handle, StatusCode> {
        let file = if flags.contains(OpenFlags::WRITE) {
            let place = self.place(path.as_bytes())?;
            if is_locked(&place) || is_locked(place.parent().unwrap_or(&place)) {
                return Err(StatusCode::PermissionDenied);
            }
            fs::File::create_new(place).map_err(|_| StatusCode::Failure)?
        } else {
            let Found::File(path) = self.find(path.as_bytes(), 8)? else {
                return Err(StatusCode::Failure);
            };
            if is_locked(&path) {
                return Err(StatusCode::PermissionDenied);
            }
            fs::File::open(path).map_err(|_| StatusCode::NoSuchFile)?
        };
        let handle = id.to_string().into_bytes();
        self.reading.insert(handle.clone(), file);
        Ok(Handle {
            id,
            handle: handle.into(),
        })
    }

    async fn write(
        &mut self,
        _: u32,
        handle: SftpHandle,
        offset: u64,
        data: Vec<u8>,
    ) -> Result<Status, StatusCode> {
        self.wait().await;
        let file = self
            .reading
            .get_mut(handle.as_bytes())
            .ok_or(StatusCode::Failure)?;
        file.seek(SeekFrom::Start(offset))
            .and_then(|_| file.write_all(&data))
            .map_err(|_| StatusCode::Failure)?;
        Err(StatusCode::Ok)
    }

    async fn lstat(&mut self, id: u32, path: SftpString) -> Result<Attrs, StatusCode> {
        let place = self.place(path.as_bytes())?;
        let attrs = if beside(&place, ".@link").exists() {
            attributes(FileMode::LNK, 9, 0)
        } else if beside(&place, ".@many").exists() {
            attributes(FileMode::DIR, 0, 0)
        } else if place.exists() {
            real(&place)
        } else {
            return Err(StatusCode::NoSuchFile);
        };
        Ok(Attrs { id, attrs })
    }

    async fn mkdir(
        &mut self,
        _: u32,
        path: SftpString,
        _: FileAttributes,
    ) -> Result<Status, StatusCode> {
        let place = self.place(path.as_bytes())?;
        if is_locked(place.parent().unwrap_or(&place)) {
            return Err(StatusCode::PermissionDenied);
        }
        fs::create_dir(place).map_err(|_| StatusCode::Failure)?;
        Err(StatusCode::Ok)
    }

    async fn rename(
        &mut self,
        _: u32,
        from: SftpString,
        to: SftpString,
    ) -> Result<Status, StatusCode> {
        let (from, to) = (self.place(from.as_bytes())?, self.place(to.as_bytes())?);
        if to.exists() {
            return Err(StatusCode::Failure);
        }
        fs::rename(from, to).map_err(|_| StatusCode::Failure)?;
        Err(StatusCode::Ok)
    }

    async fn setstat(
        &mut self,
        _: u32,
        path: SftpString,
        attributes: FileAttributes,
    ) -> Result<Status, StatusCode> {
        let place = self.place(path.as_bytes())?;
        if let Some(rights) = attributes.permissions {
            let about = fs::metadata(&place).map_err(|_| StatusCode::NoSuchFile)?;
            let mut permissions = about.permissions();
            permissions.set_readonly(rights & 0o200 == 0);
            fs::set_permissions(place, permissions).map_err(|_| StatusCode::Failure)?;
        }
        Err(StatusCode::Ok)
    }

    /// Only the renaming of OpenSSH that replaces a file.
    async fn extended(
        &mut self,
        _: u32,
        request: String,
        data: Vec<u8>,
    ) -> Result<Packet, StatusCode> {
        let mut rest = data.as_slice();
        let mut word = || {
            let (length, after) = rest.split_first_chunk::<4>()?;
            let (word, after) = after.split_at_checked(u32::from_be_bytes(*length) as usize)?;
            rest = after;
            Some(word)
        };
        let (Some(from), Some(to)) = (word(), word()) else {
            return Err(StatusCode::OpUnsupported);
        };
        if request != "posix-rename@openssh.com" {
            return Err(StatusCode::OpUnsupported);
        }
        let (from, to) = (self.place(from)?, self.place(to)?);
        if to.file_name().is_some_and(|name| name == "fixed") {
            return Err(StatusCode::PermissionDenied);
        }
        // Windows does not replace a file that may only be read, Linux does.
        if let Ok(about) = fs::metadata(&to) {
            let mut permissions = about.permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            permissions.set_readonly(false);
            let _ = fs::set_permissions(&to, permissions);
        }
        fs::rename(from, to).map_err(|_| StatusCode::Failure)?;
        Err(StatusCode::Ok)
    }

    async fn read(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        length: u32,
    ) -> Result<Data, StatusCode> {
        self.wait().await;
        let file = self
            .reading
            .get_mut(handle.as_bytes())
            .ok_or(StatusCode::Failure)?;
        file.seek(SeekFrom::Start(offset))
            .map_err(|_| StatusCode::Failure)?;
        // Now and then less than was asked for, as a server may do.
        let length = if offset / 32768 % 7 == 3 && length > 1 {
            length / 2
        } else {
            length
        };
        let mut data = Vec::new();
        let read = file.take(length.into()).read_to_end(&mut data);
        match read.map_err(|_| StatusCode::Failure)? {
            0 => Err(StatusCode::Eof),
            _ => Ok(Data { id, data }),
        }
    }
}
