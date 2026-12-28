//! Keys for services on the internet. Windows encrypts them for its current user, so a copy of the
//! file is worth nothing on another computer. Never for passphrases, which are not stored at all.

use crate::home;
use std::{fs, io, path::PathBuf};

/// The API key of CurseForge.
pub const CURSEFORGE: &str = "curseforge";

fn path(name: &str) -> PathBuf {
    home::folder().join(format!("{name}.key"))
}

/// None when there is none, or when it was encrypted for somebody else.
pub fn load(name: &str) -> Option<String> {
    let bytes = open(&fs::read(path(name)).ok()?).ok()?;
    String::from_utf8(bytes).ok()
}

/// Stores a secret, or forgets it when it is empty.
pub fn save(name: &str, secret: &str) -> io::Result<()> {
    let path = path(name);
    if secret.is_empty() {
        return match fs::remove_file(path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        };
    }
    fs::create_dir_all(home::folder())?;
    let draft = path.with_extension("key.new");
    fs::write(&draft, close(secret.as_bytes())?)?;
    fs::rename(&draft, path)
}

#[cfg(windows)]
fn close(bytes: &[u8]) -> io::Result<Vec<u8>> {
    use windows::Win32::Security::Cryptography::CryptProtectData;
    // SAFETY: both blobs live until the call is over.
    crypt(bytes, |from, to| unsafe {
        CryptProtectData(from, None, None, None, None, 1, to)
    })
}

#[cfg(windows)]
fn open(bytes: &[u8]) -> io::Result<Vec<u8>> {
    use windows::Win32::Security::Cryptography::CryptUnprotectData;
    // SAFETY: both blobs live until the call is over.
    crypt(bytes, |from, to| unsafe {
        CryptUnprotectData(from, None, None, None, None, 1, to)
    })
}

/// The flag 1 above means that Windows must not ask the user anything.
#[cfg(windows)]
fn crypt(
    bytes: &[u8],
    work: impl FnOnce(
        *const windows::Win32::Security::Cryptography::CRYPT_INTEGER_BLOB,
        *mut windows::Win32::Security::Cryptography::CRYPT_INTEGER_BLOB,
    ) -> windows::core::Result<()>,
) -> io::Result<Vec<u8>> {
    use windows::Win32::{
        Foundation::{HLOCAL, LocalFree},
        Security::Cryptography::CRYPT_INTEGER_BLOB,
    };
    let from = CRYPT_INTEGER_BLOB {
        cbData: bytes.len() as u32,
        pbData: bytes.as_ptr().cast_mut(),
    };
    let mut to = CRYPT_INTEGER_BLOB::default();
    work(&from, &mut to).map_err(io::Error::other)?;
    // SAFETY: Windows has filled the blob and leaves it to us to free it.
    unsafe {
        let made = std::slice::from_raw_parts(to.pbData, to.cbData as usize).to_vec();
        LocalFree(Some(HLOCAL(to.pbData.cast())));
        Ok(made)
    }
}

/// Elsewhere, which is only for development, nothing is stored rather than stored openly.
#[cfg(not(windows))]
fn close(_: &[u8]) -> io::Result<Vec<u8>> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(not(windows))]
fn open(_: &[u8]) -> io::Result<Vec<u8>> {
    Err(io::ErrorKind::Unsupported.into())
}
