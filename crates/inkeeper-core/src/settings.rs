//! The settings of the window.

use crate::home::{self, Loaded};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, io, path::PathBuf};

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// `light` or `dark`; anything else follows Windows.
    pub theme: String,
    /// Code of the language; empty until one is chosen, which follows Windows.
    pub language: String,
    /// Where downloads go; empty until one is chosen, which means the downloads folder of Windows.
    pub downloads: PathBuf,
    /// What is dragged is copied and moved at once, without a question.
    pub drop_without_asking: bool,
    /// The whole server is shown below the home folder, and the editor may save as administrator.
    pub system_files: bool,
    /// The width of the files and the height of the terminal in the window, 0 until they are changed.
    pub files_width: f32,
    pub terminal_height: f32,
    /// What only a newer Inkeeper knows is kept.
    #[serde(flatten)]
    pub other: BTreeMap<String, serde_json::Value>,
}

fn path() -> PathBuf {
    home::folder().join("settings.json")
}

pub fn load() -> io::Result<Loaded<Settings>> {
    home::load(&path())
}

pub fn save(settings: &Settings) -> io::Result<()> {
    home::save(&path(), settings)
}
