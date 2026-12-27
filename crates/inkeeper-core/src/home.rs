//! The folder in which Inkeeper keeps its files, and how it reads and writes them.

use serde::{Serialize, de::DeserializeOwned};
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// `%USERPROFILE%\.inkeeper`, or `INKEEPER_HOME` in tests.
///
/// Never `%APPDATA%`: Windows redirects that folder for packaged apps, so an agent and the window
/// would silently use different files.
pub fn folder() -> PathBuf {
    if let Some(home) = std::env::var_os("INKEEPER_HOME") {
        return home.into();
    }
    std::env::home_dir().unwrap_or_default().join(".inkeeper")
}

/// What reading a file came to. A file that cannot be understood is set aside, never overwritten.
pub struct Loaded<T> {
    pub value: T,
    /// Where the unreadable file is now.
    pub set_aside: Option<PathBuf>,
}

/// Reads a JSON file. A missing one gives the default.
pub fn load<T: DeserializeOwned + Default>(path: &Path) -> io::Result<Loaded<T>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(Loaded {
                value: T::default(),
                set_aside: None,
            });
        }
        Err(error) => return Err(error),
    };
    if let Ok(value) = serde_json::from_slice(&bytes) {
        return Ok(Loaded {
            value,
            set_aside: None,
        });
    }
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let aside = path.with_extension(format!("unreadable-{seconds}.json"));
    fs::rename(path, &aside)?;
    Ok(Loaded {
        value: T::default(),
        set_aside: Some(aside),
    })
}

/// Writes a JSON file. The old one stays complete until the new one is.
pub fn save<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let draft = path.with_extension("json.new");
    fs::write(&draft, serde_json::to_vec_pretty(value)?)?;
    fs::rename(&draft, path)
}
