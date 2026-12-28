//! Finds private key files, so that the user rarely has to type a path. Only the first bytes of a
//! file are read, never the key.

use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

/// Key files in the places where they usually are: the SSH folder, and the downloads, because
/// Oracle Cloud and others let the browser download the key.
pub fn suggestions() -> Vec<PathBuf> {
    let home = std::env::home_dir().unwrap_or_default();
    let mut found = Vec::new();
    for folder in [".ssh", "Downloads"] {
        let Ok(entries) = std::fs::read_dir(home.join(folder)) else {
            continue;
        };
        let mut here: Vec<_> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| is_private_key(path))
            .collect();
        here.sort();
        found.extend(here);
    }
    found
}

/// Where a file dialog should open: in the typed folder, beside the typed file, or in the SSH folder.
pub fn folder_to_start(typed: &str) -> Option<PathBuf> {
    let typed = typed_path(typed);
    let beside = typed.parent().map(Path::to_owned);
    let ssh = std::env::home_dir().map(|home| home.join(".ssh"));
    [Some(typed), beside, ssh]
        .into_iter()
        .flatten()
        .find(|folder| folder.is_absolute() && folder.is_dir())
}

/// A path as the user reads it: short, with `~` for the home folder.
pub fn shown_path(path: &Path) -> String {
    let home = std::env::home_dir().unwrap_or_default();
    match path.strip_prefix(&home) {
        Ok(rest) => format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display()),
        Err(_) => path.display().to_string(),
    }
}

fn is_private_key(path: &Path) -> bool {
    // Reading every download would take long, and keys have few endings.
    let ending = path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    if !matches!(ending.as_str(), "" | "key" | "pem" | "ppk") || !path.is_file() {
        return false;
    }
    let mut start = Vec::new();
    if File::open(path)
        .and_then(|file| file.take(64).read_to_end(&mut start))
        .is_err()
    {
        return false;
    }
    let start = String::from_utf8_lossy(&start);
    start.starts_with("PuTTY-User-Key-File")
        || (start.starts_with("-----BEGIN") && start.contains("PRIVATE KEY"))
}

/// Turns what the user typed or pasted into a path: "Copy as path" adds quotes, and `~` is how
/// everybody writes the home folder.
pub fn typed_path(text: &str) -> PathBuf {
    let text = text.trim().trim_matches('"').trim();
    let home = std::env::home_dir().unwrap_or_default();
    if let Some(rest) = text.strip_prefix("~/").or(text.strip_prefix("~\\")) {
        return home.join(rest);
    }
    if text
        .get(..13)
        .is_some_and(|start| start.eq_ignore_ascii_case("%userprofile%"))
    {
        return home.join(text[13..].trim_start_matches(['\\', '/']));
    }
    text.into()
}
