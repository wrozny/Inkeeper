//! The copies of a Minecraft server: making, restoring and deleting them.

use super::{
    Shell,
    setups::{list, reason},
};
use crate::{BackupRow, ToastKind, ToastRow, tree::size, work::Job};
use inkeeper_core::setups::{
    backups::{self, Backup},
    minecraft::Failure,
    versions::Kind,
};

#[derive(Default)]
pub struct Backups {
    found: Vec<Backup>,
    /// The folder of the server they are of, empty for those whose server is gone.
    of: String,
    /// Tells the answer to the last question from those to earlier ones.
    question: u32,
}

impl Shell {
    pub fn look_at_backups(&mut self, folder: &str) {
        self.backups.found.clear();
        folder.clone_into(&mut self.backups.of);
        self.state(|state| state.set_backups_problem("".into()));
        self.show_backups();
        self.read_backups();
    }

    /// How large they are takes the server a moment.
    fn read_backups(&mut self) {
        let Some(connection) = self.connection.clone() else {
            return;
        };
        self.backups.question += 1;
        let number = self.backups.question;
        self.state(|state| state.set_backups_busy(true));
        let folder = self.backups.of.clone();
        let look = async move { backups::list(&connection, &folder).await };
        self.link.ask(look, move |shell, found| {
            if shell.backups.question != number {
                return;
            }
            shell.state(|state| state.set_backups_busy(false));
            match found {
                Ok(found) => shell.backups.found = found,
                Err(failure) => shell.backups_failed(failure),
            }
            shell.show_backups();
        });
    }

    fn backups_failed(&self, failure: Failure) {
        self.state(|state| state.set_backups_problem(reason(failure).into()));
    }

    fn show_backups(&self) {
        let found = &self.backups.found;
        let row = |one: &Backup| BackupRow {
            folder: (&one.folder).into(),
            when: (&one.when).into(),
            name: (&one.about.name).into(),
            version: if one.about.pack.is_empty() && one.about.kind != Kind::Vanilla {
                format!("Minecraft {} · {}", one.about.game, one.about.version()).into()
            } else {
                one.about.version().into()
            },
            size: size(one.size).into(),
        };
        let total = found.iter().map(|one| one.size).sum();
        self.state(|state| {
            state.set_backups(list(found.iter().map(row).collect()));
            state.set_backups_size(size(total).into());
        });
    }

    pub fn back_up(&mut self, folder: &str) {
        if let Some(of) = self.setup(folder).cloned()
            && !self.work.is_about(folder)
        {
            self.start(Job::BackUp { of: of.into() });
            self.show_setups();
        }
    }

    pub(super) fn backed_up(&mut self, result: Result<(), Failure>, job: Job) {
        let (Job::BackUp { of }, folder) = (&job, self.backups.of.clone()) else {
            return;
        };
        let (name, is_shown) = (of.about.name.clone(), of.folder == folder);
        let (kind, detail) = match result {
            Ok(()) => (ToastKind::BackupMade, name),
            Err(Failure::DiskFull) => (ToastKind::ServerFull, name),
            Err(failure) => (
                ToastKind::BackupFailed,
                format!("{name}\n{}", reason(failure)),
            ),
        };
        let row = ToastRow {
            kind,
            detail: detail.trim_end().into(),
            ..Default::default()
        };
        if kind == ToastKind::BackupMade {
            self.toasts.add(row);
        } else {
            self.show_failed(row, job);
        }
        if is_shown {
            self.read_backups();
        }
        self.refresh_files();
        self.look_again_at_setups();
    }

    /// Puts one in the place of the server it is of.
    pub fn restore_backup(&mut self, backup: &str) {
        let folder = self.backups.of.clone();
        let found = self.backups.found.iter().find(|one| one.folder == backup);
        let (Some(backup), Some(server), Some(connection)) = (
            found.cloned(),
            self.setup(&folder).cloned(),
            self.connection.clone(),
        ) else {
            return;
        };
        if self.work.is_about(&folder) || !self.setups.switching.insert(folder.clone()) {
            return;
        }
        self.show_setups();
        let restore = async move {
            let restored = backups::restore(&connection, &server, &backup).await;
            (folder, server.about.name, restored)
        };
        self.link.ask(restore, |shell, (folder, name, restored)| {
            shell.setups.switching.remove(&folder);
            match restored {
                Ok(problem) => {
                    shell.toasts.show(ToastKind::Restored, name);
                    if let Some(problem) = problem {
                        shell.toasts.show(ToastKind::SwitchFailed, problem);
                    }
                }
                Err(failure) => {
                    let detail = format!("{name}\n{}", reason(failure));
                    shell.toasts.show(ToastKind::RestoreFailed, detail);
                }
            }
            shell.backups_changed(&folder);
        });
    }

    pub fn delete_backup(&mut self, backup: &str) {
        let Some(connection) = self.connection.clone() else {
            return;
        };
        let (backup, of) = (backup.to_owned(), self.backups.of.clone());
        // It takes a while with many files.
        self.backups.found.retain(|one| one.folder != backup);
        self.backups.question += 1;
        self.state(|state| state.set_backups_problem("".into()));
        self.show_backups();
        let delete = async move { backups::delete(&connection, &backup).await };
        self.link.ask(delete, move |shell, deleted| {
            if let Err(failure) = deleted {
                shell.backups_failed(failure);
            }
            shell.backups_changed(&of);
        });
    }

    /// Keeps no more than this many from now on, 0 for all.
    pub fn keep_backups(&mut self, folder: &str, most: u32) {
        let (Some(server), Some(connection)) =
            (self.setup(folder).cloned(), self.connection.clone())
        else {
            return;
        };
        let mut about = server.about.clone();
        about.copies = most;
        self.setup_changed(folder, about);
        let folder = folder.to_owned();
        let keep = async move { backups::keep(&connection, &server, most).await };
        self.link.ask(keep, move |shell, kept| {
            if let Err(failure) = kept {
                shell.backups_failed(failure);
            }
            shell.backups_changed(&folder);
        });
    }

    fn backups_changed(&mut self, folder: &str) {
        if self.backups.of == folder {
            self.read_backups();
        }
        self.refresh_files();
        self.look_again_at_setups();
    }
}
