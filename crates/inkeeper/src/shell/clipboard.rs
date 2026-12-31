//! Copying and pasting files. What was copied is only kept in mind: within the server it copies the
//! files itself, and they come to this computer once somebody pastes them there.

use super::Shell;
use crate::{clipboard, work::Job};
use inkeeper_core::files::split;

impl Shell {
    pub fn copy_files(&mut self, id: u32) {
        let mut files = self.target_files(id);
        files.retain(|(_, entry)| !entry.special);
        if files.is_empty() {
            return;
        }
        self.copied = files.iter().map(|(path, _)| path.clone()).collect();
        #[cfg(windows)]
        if let Some(connection) = &self.connection {
            clipboard::offer(crate::drag_out::Source {
                runtime: self.link.handle(),
                connection: connection.clone(),
                id,
                files,
            });
        }
    }

    pub fn can_paste(&self) -> bool {
        self.has_copied() || clipboard::has_files()
    }

    /// What was copied last counts, here or in another program.
    fn has_copied(&self) -> bool {
        !self.copied.is_empty() && clipboard::is_ours()
    }

    /// Into this folder, or into the one this file is in.
    pub fn paste_files(&mut self, id: u32) {
        let Some(place) = self.tree.folder_of(id) else {
            return;
        };
        if !self.has_copied() {
            let files = clipboard::files();
            if !files.is_empty() {
                self.bring(place, files, false);
            }
            return;
        }
        let Some((mut folder, _)) = self.tree.file(place) else {
            return;
        };
        // Copied and pasted without choosing another place, it belongs beside itself.
        if self.copied.contains(&folder) {
            folder = split(&folder).0.to_vec();
        } else {
            self.tree.open(place);
        }
        self.start(Job::Copy {
            paths: self.copied.clone(),
            folder,
        });
    }

    pub(super) fn forget_copied(&mut self) {
        if !std::mem::take(&mut self.copied).is_empty() {
            clipboard::forget();
        }
    }

    /// For whoever pastes what was copied over a connection that is lost by now.
    #[cfg(windows)]
    pub fn connection_now(&self) -> Option<std::sync::Arc<inkeeper_core::connection::Connection>> {
        self.connection.clone()
    }
}
