//! What is dragged: from Windows into the tree, within the tree, and out of the window. Before
//! anything is copied or moved the user is asked, unless the settings say otherwise.

use super::Shell;
use crate::{
    DropAnswer, DropInfo, DropKind, link::Change, toasts::first_lines, tree::readable, with_shell,
    work::Job,
};
use inkeeper_core::{
    files::{Entry, split},
    key_files,
    upload::{self, Taken},
};
use slint::{Timer, TimerMode};
use std::{path::PathBuf, time::Duration};

/// What waits for the answer of the user.
pub enum Question {
    /// Into the folder with this number, which has some of the names already.
    Upload(u32, Vec<PathBuf>, Vec<Vec<u8>>),
    /// Into a folder of this computer.
    Download(Vec<(Vec<u8>, Entry)>, PathBuf),
    /// Into a folder of the server.
    Move(Vec<Vec<u8>>, Vec<u8>),
    /// To a program that does not say where it puts files. It is waiting for them.
    #[cfg(windows)]
    HandOver(std::sync::mpsc::Sender<bool>),
}

#[derive(Default)]
pub struct Rest {
    on: u32,
    timer: Timer,
}

impl Shell {
    fn is_ready(&self) -> bool {
        self.connection.is_some() && self.files.is_some() && self.question.is_none()
    }

    fn show_target(&self, folder: Option<u32>) {
        self.state(|state| state.set_drop_target(folder.unwrap_or(0) as i32));
    }

    /// As in the Explorer, a closed folder opens after a while, to get at those in it.
    fn rest_on(&mut self, id: u32) {
        if self.rest.on == id {
            return;
        }
        self.rest.on = id;
        self.rest.timer.stop();
        if id != 0 && self.tree.is_closed(id) {
            let after = Duration::from_millis(700);
            self.rest.timer.start(TimerMode::SingleShot, after, || {
                with_shell(|shell| {
                    if shell.tree.is_closed(shell.rest.on) {
                        shell.toggle_folder(shell.rest.on);
                    }
                });
            });
        }
    }

    fn take_target(&mut self) -> Option<u32> {
        let mut folder = 0;
        self.state(|state| folder = state.get_drop_target());
        self.drag_ended();
        (folder != 0).then_some(folder as u32)
    }

    /// Files of Windows are above the window. They go into the folder that is below them, or else
    /// into the chosen one. The tree shows which one it is.
    pub fn drag_over(&mut self, id: u32) {
        self.rest_on(if self.is_ready() { id } else { 0 });
        let id = match id {
            0 => self.tree.selected().map_or(0, |about| about.id),
            id => id,
        };
        let folder = self.tree.folder_of(id);
        self.show_target(folder.filter(|_| self.is_ready()));
    }

    /// Files of the tree are above another place in it. 0 is outside.
    pub fn drag_within(&mut self, id: u32, over: u32) {
        let dragged = self.tree.targets(id);
        self.rest_on(if dragged.contains(&over) { 0 } else { over });
        let folder = self.tree.new_place(&dragged, over);
        self.show_target(folder.filter(|_| self.is_ready()));
    }

    pub fn drag_ended(&mut self) {
        self.rest_on(0);
        self.show_target(None);
    }

    pub fn drop_files(&mut self, from: Vec<PathBuf>) {
        if let Some(folder) = self.take_target() {
            self.bring(folder, from, true);
        }
    }

    /// Uploads files into a folder. Asks before if it has the names already, or if `asks`.
    pub(super) fn bring(&mut self, id: u32, from: Vec<PathBuf>, asks: bool) {
        let (Some(files), Some((folder, _))) = (self.files.clone(), self.tree.file(id)) else {
            // They wait for the connection.
            return self.upload_files(id, from, Taken::KeepBoth);
        };
        let names = from.iter().map(|path| upload::name(path)).collect();
        let question = async move { upload::taken(&files, &folder, names).await };
        self.link.ask(question, move |shell, taken| {
            if asks || !taken.is_empty() {
                shell.ask(Question::Upload(id, from, taken));
            } else {
                shell.upload_files(id, from, Taken::KeepBoth);
            }
        });
    }

    pub fn drop_within(&mut self, id: u32) {
        let Some(folder) = self.take_target().and_then(|id| self.tree.file(id)) else {
            return;
        };
        let paths = self.target_files(id).into_iter().map(|file| file.0);
        self.ask(Question::Move(paths.collect(), folder.0));
    }

    /// Offers files to the other windows.
    #[cfg(windows)]
    pub fn drag_out(&mut self, id: u32) {
        let mut files = self.target_files(id);
        files.retain(|(_, entry)| !entry.special);
        if let (Some(connection), false) = (&self.connection, files.is_empty()) {
            crate::drag_out::start(crate::drag_out::Source {
                runtime: self.link.handle(),
                connection: connection.clone(),
                id,
                files,
            });
        }
    }

    /// They were dropped on the desktop or into a window of the Explorer.
    #[cfg_attr(not(windows), expect(dead_code))]
    pub fn dropped_outside(&mut self, files: Vec<(Vec<u8>, Entry)>, to: PathBuf) {
        self.ask(Question::Download(files, to));
    }

    /// Another program wants the files that were dropped on it.
    #[cfg(windows)]
    pub fn hand_over(&mut self, files: &[(Vec<u8>, Entry)], answer: std::sync::mpsc::Sender<bool>) {
        if self.question.is_some() {
            return;
        }
        let names: Vec<_> = files.iter().map(|file| file.0.clone()).collect();
        let info = info(DropKind::HandOver, &names, String::new());
        self.ask_about(Question::HandOver(answer), info);
    }

    fn ask(&mut self, question: Question) {
        if self.question.is_some() {
            return;
        }
        let info = match &question {
            Question::Upload(folder, from, taken) => {
                let Some((folder, _)) = self.tree.file(*folder) else {
                    return;
                };
                let names: Vec<_> = from.iter().map(|path| upload::name(path)).collect();
                let mut info = info(DropKind::Upload, &names, readable(&folder));
                let shown: Vec<_> = taken.iter().map(|name| readable(name)).collect();
                info.taken = taken.len() as i32;
                info.taken_names = first_lines(&shown.join("\n")).into();
                let is_taken = |path: &&PathBuf| taken.contains(&upload::name(path));
                info.taken_folder = from.iter().filter(is_taken).any(|path| path.is_dir());
                info
            }
            Question::Download(files, to) => {
                let names: Vec<_> = files.iter().map(|file| file.0.clone()).collect();
                let mut info = info(DropKind::Download, &names, key_files::shown_path(to));
                info.zip = files.iter().any(|(_, entry)| entry.folder);
                info
            }
            Question::Move(paths, folder) => info(DropKind::Move, paths, readable(folder)),
            #[cfg(windows)]
            Question::HandOver(_) => return,
        };
        self.ask_about(question, info);
    }

    fn ask_about(&mut self, question: Question, info: DropInfo) {
        self.question = Some(question);
        if self.settings.drop_without_asking && info.taken == 0 {
            return self.answer_drop(DropAnswer::KeepBoth, false);
        }
        self.state(|state| {
            state.set_drop(info);
            state.set_asks_drop(state.get_asks_drop() + 1);
        });
    }

    pub fn answer_drop(&mut self, answer: DropAnswer, never_again: bool) {
        let Some(question) = self.question.take() else {
            return;
        };
        let yes = answer != DropAnswer::Cancel;
        if yes && never_again {
            self.choose_asking(false);
        }
        match question {
            #[cfg(windows)]
            Question::HandOver(waiting) => {
                let _ = waiting.send(yes);
            }
            _ if !yes => {}
            Question::Upload(folder, mut from, names) => {
                let mut taken = Taken::KeepBoth;
                match answer {
                    DropAnswer::Skip => from.retain(|path| !names.contains(&upload::name(path))),
                    DropAnswer::Replace => taken = Taken::Replace,
                    _ => {}
                }
                self.upload_files(folder, from, taken);
            }
            Question::Download(files, to) => {
                for (path, entry) in files {
                    self.work.add(Job::Download {
                        path,
                        zip: entry.folder,
                        entry,
                        to: Some(to.clone()),
                    });
                }
                self.next_job();
            }
            Question::Move(paths, folder) => self.change(Change::Move { paths, folder }),
        }
    }
}

fn info(kind: DropKind, paths: &[Vec<u8>], place: String) -> DropInfo {
    DropInfo {
        kind,
        name: (paths.first())
            .map(|path| readable(split(path).1).into())
            .unwrap_or_default(),
        count: paths.len() as i32,
        place: place.into(),
        ..Default::default()
    }
}
