//! Which key belongs to which server. This is what protects against a stranger who pretends to be
//! the server.
//!
//! Keys the user has confirmed are in a file of Inkeeper, in the format of OpenSSH. A server that is
//! not in there is looked up in `~/.ssh/known_hosts`, so nobody has to confirm twice what `ssh`
//! knows already. That file is only read.

use crate::home;
use russh::keys::{Algorithm, PublicKey, known_hosts};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

fn own_file() -> PathBuf {
    home::folder().join("known_hosts")
}

/// The keys that are known for a server; empty when it was never confirmed.
pub fn known(host: &str, port: u16) -> Vec<PublicKey> {
    let of_ssh = std::env::home_dir()
        .unwrap_or_default()
        .join(".ssh")
        .join("known_hosts");
    let mut keys = read(&own_file(), host, port);
    if keys.is_empty() {
        keys = read(&of_ssh, host, port);
    }
    keys
}

fn read(file: &Path, host: &str, port: u16) -> Vec<PublicKey> {
    let found = known_hosts::known_host_keys_path(host, port, file).unwrap_or_default();
    found.into_iter().map(|(_, key)| key).collect()
}

/// Remembers a key the user has confirmed, instead of any older one of the same server.
pub fn trust(host: &str, port: u16, key: &PublicKey) -> io::Result<()> {
    let file = own_file();
    let name = if port == 22 {
        host.to_owned()
    } else {
        format!("[{host}]:{port}")
    };
    let old = match fs::read_to_string(&file) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error),
    };
    let mut text: String = old
        .lines()
        .filter(|line| line.split(' ').next() != Some(&name))
        .map(|line| format!("{line}\n"))
        .collect();
    let key = PublicKey::from(key.key_data().clone())
        .to_openssh()
        .map_err(io::Error::other)?;
    text.push_str(&format!("{name} {key}\n"));
    fs::create_dir_all(home::folder())?;
    let draft = file.with_extension("new");
    fs::write(&draft, text)?;
    fs::rename(draft, file)
}

/// The usual way to show a key, the same as `ssh` does.
pub fn fingerprint(key: &PublicKey) -> String {
    key.fingerprint(russh::keys::HashAlg::Sha256).to_string()
}

/// Whether both belong to the same family, no matter which hash an RSA key is used with.
pub(crate) fn same_kind(a: &Algorithm, b: &Algorithm) -> bool {
    a == b || matches!((a, b), (Algorithm::Rsa { .. }, Algorithm::Rsa { .. }))
}
