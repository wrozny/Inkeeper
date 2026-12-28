//! New files, names and places, a look into archives, and programs the server lacks.

use super::Shell;
use crate::{
    ArchiveInfo, ArchiveProblem, InstallInfo, NameKind, NameProblem, ToastKind,
    link::{Change, Changed},
    tree::readable,
    work::{Job, Then},
};
use inkeeper_core::{
    arrange::{Failure, is_inside, is_name},
    extract,
    files::{Problem, join, split},
    tools,
};
use slint::{ModelRc, SharedString, VecModel};
use std::rc::Rc;
use tokio::task::AbortHandle;

/// The archive whose content is on the screen.
pub struct Look {
    path: Vec<u8>,
    task: AbortHandle,
}

impl Shell {
    /// Uses a name the user has typed, or tells what is wrong with it.
    pub fn use_name(&mut self, id: u32, kind: NameKind, text: &str) -> NameProblem {
        let Some((path, _)) = self.tree.file(id) else {
            return NameProblem::None;
        };
        // Spaces are easily copied along, and nobody wants them at the ends of a name.
        let text = text.trim().as_bytes();
        if text.is_empty() {
            return NameProblem::Missing;
        }
        if kind == NameKind::Unpack {
            let folder = match text {
                b"~" => self.tree.home(),
                [b'~', b'/', rest @ ..] => join(&self.tree.home(), rest),
                [b'/', ..] => text.to_vec(),
                _ => join(split(&path).0, text),
            };
            if text.contains(&0) {
                return NameProblem::Invalid;
            }
            self.start(Job::Extract {
                path,
                folder: Some(folder),
            });
            return NameProblem::None;
        }
        if !is_name(text) {
            return NameProblem::Invalid;
        }
        let name = text.to_vec();
        if kind == NameKind::Rename {
            if split(&path).1 != name {
                self.change(Change::Rename { path, name });
            }
        } else {
            self.tree.open(id);
            self.change(Change::Make {
                folder: path,
                name,
                is_folder: kind == NameKind::NewFolder,
            });
        }
        NameProblem::None
    }

    pub(super) fn change(&mut self, change: Change) {
        match (&self.connection, &self.files) {
            (Some(connection), Some(files)) => {
                self.link.change(connection.clone(), files.clone(), change)
            }
            _ => self.toasts.show(ToastKind::ChangeStopped, ""),
        }
    }

    pub(super) fn changed(&mut self, changed: Changed) {
        for (old, new) in &changed.moved {
            self.text_moved(old, new);
        }
        // The last one stands for all. It is chosen as soon as the server has listed it.
        let last = changed.moved.into_iter().next_back().map(|(_, new)| new);
        if let Some(path) = changed.made.or(last) {
            self.awaited = Some(path);
        }
        if let Some((path, failure)) = changed.failure {
            let path = readable(&path);
            let (kind, detail) = match failure {
                Failure::Taken => (ToastKind::NameTaken, path),
                Failure::Protected => (ToastKind::ChangeProtected, path),
                Failure::Inside => (ToastKind::MoveInside, path),
                Failure::Server(Problem::Denied) => (ToastKind::ChangeDenied, path),
                Failure::Server(Problem::Missing) => (ToastKind::ChangeMissing, path),
                Failure::Server(Problem::Other(reason) | Problem::Gone(reason)) => {
                    (ToastKind::ChangeFailed, format!("{path}\n{reason}"))
                }
            };
            self.toasts.show(kind, detail);
        }
        self.refresh_files();
    }

    /// Chooses what has just been made, once it is in the tree.
    pub(super) fn show_awaited(&mut self) {
        let found = self.awaited.as_ref().and_then(|path| self.tree.find(path));
        if let Some(id) = found {
            self.awaited = None;
            let row = self.tree.select(id);
            self.state(|state| {
                state.set_reveal_row(row);
                state.set_reveals(state.get_reveals() + 1);
            });
        }
    }

    // A look into an archive

    pub fn look_into(&mut self, id: u32) {
        if let Some((path, _)) = self.tree.file(id) {
            self.look(path);
        }
    }

    fn look(&mut self, path: Vec<u8>) {
        self.stop_looking();
        let Some(connection) = &self.connection else {
            return;
        };
        let task = self.link.look(connection.clone(), path.clone());
        self.state(|state| {
            state.set_archive_names(ModelRc::default());
            state.set_archive(ArchiveInfo {
                name: readable(split(&path).1).into(),
                busy: true,
                ..Default::default()
            });
            state.set_looks_into(true);
        });
        self.look = Some(Look { path, task });
    }

    pub fn stop_looking(&mut self) {
        if let Some(look) = self.look.take() {
            look.task.abort();
        }
        self.state(|state| state.set_looks_into(false));
    }

    pub(super) fn looked(&mut self, path: Vec<u8>, result: Result<Vec<Vec<u8>>, extract::Failure>) {
        if self.look.as_ref().is_none_or(|look| look.path != path) {
            return;
        }
        let mut info = ArchiveInfo {
            name: readable(split(&path).1).into(),
            ..Default::default()
        };
        match result {
            Ok(names) => {
                let names: Vec<SharedString> =
                    names.iter().map(|name| readable(name).into()).collect();
                self.state(|state| state.set_archive_names(Rc::new(VecModel::from(names)).into()));
            }
            Err(extract::Failure::ToolMissing(tool)) => {
                self.stop_looking();
                return self.ask_install(tool, Then::Look(path));
            }
            Err(extract::Failure::Password) => info.problem = ArchiveProblem::Password,
            Err(extract::Failure::Denied) => info.problem = ArchiveProblem::Denied,
            Err(extract::Failure::DiskFull) => info.problem = ArchiveProblem::Failed,
            Err(extract::Failure::Other(reason) | extract::Failure::Gone(reason)) => {
                info.problem = ArchiveProblem::Failed;
                info.detail = reason.into();
            }
        }
        self.state(|state| state.set_archive(info));
    }

    // Programs the server lacks

    pub(super) fn ask_install(&mut self, tool: String, then: Then) {
        self.show_install(&tool, &then, false, false);
        self.install = Some((tool, then));
    }

    fn show_install(&self, tool: &str, then: &Then, asks_password: bool, wrong: bool) {
        let name = match then {
            Then::Work(job) => job.name(),
            Then::Look(path) => split(path).1.to_vec(),
        };
        self.state(|state| {
            state.set_install(InstallInfo {
                tool: match tool {
                    "python3" => "Python".into(),
                    tool => tool.into(),
                },
                name: readable(&name).into(),
                packs: matches!(then, Then::Work(Job::Pack { .. })),
                sets_up: matches!(then, Then::Work(Job::SetUp { .. } | Job::Update { .. })),
                asks_password,
                wrong,
            });
            state.set_asks_install(state.get_asks_install() + 1);
        });
    }

    /// The user agrees. An empty password means that none was asked for.
    pub fn install_tool(&mut self, password: String) {
        if let Some((tool, then)) = self.install.take() {
            self.start(Job::Install {
                tool,
                password: Some(password).filter(|password| !password.is_empty()),
                then: Box::new(then),
            });
        }
    }

    pub(super) fn installed(&mut self, result: Result<(), tools::Failure>, job: Job) {
        use tools::Failure;
        let Job::Install { tool, then, .. } = job else {
            return;
        };
        let (kind, detail) = match result {
            Ok(()) => {
                return match *then {
                    Then::Work(job) => self.work.add_first(job),
                    Then::Look(path) => self.look(path),
                };
            }
            Err(Failure::PasswordNeeded | Failure::PasswordWrong) => {
                let wrong = result == Err(Failure::PasswordWrong);
                self.show_install(&tool, &then, true, wrong);
                self.install = Some((tool, *then));
                return;
            }
            Err(Failure::NoAdmin) => (ToastKind::InstallDenied, tool),
            Err(Failure::NotAvailable) => (ToastKind::InstallUnknown, tool),
            Err(Failure::Other(reason) | Failure::Gone(reason)) => {
                (ToastKind::InstallFailed, format!("{tool}\n{reason}"))
            }
        };
        self.toasts.show(kind, detail);
    }

    /// The open text goes on under its new path.
    fn text_moved(&mut self, old: &[u8], new: &[u8]) {
        let Some(path) = self.open_path().filter(|path| is_inside(path, old)) else {
            return;
        };
        let moved = [new, &path[old.len()..]].concat();
        self.text_is_at(moved);
    }
}
