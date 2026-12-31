//! The text file that is open in the middle of the window.

use super::Shell;
use crate::{EditorInfo, SaveProblem, ToastKind, tree::readable, work::Job};
use inkeeper_core::{
    edit::{self, Format, NotOpened, NotSaved, Rights, Text, Version},
    files::{Entry, Problem, split},
};

/// What has to wait until the user has said what happens to an unsaved text, or to what still runs.
#[derive(Clone)]
pub enum Next {
    Close,
    Open(u32),
    Server(u32),
    /// One that was added, or has another address or user now.
    Changed(u32),
    RemoveServer(u32),
    Disconnect,
    Quit,
}

#[derive(Default)]
pub struct Editor {
    open: Option<Open>,
    /// What was asked for and is on its way.
    opening: Option<Vec<u8>>,
    /// What cannot be edited but downloaded, with the message that says so.
    refused: Vec<(ToastKind, Vec<u8>, Entry)>,
    asked: Option<(Vec<u8>, Entry)>,
    next: Option<Next>,
    /// The user does not want to save the text. It stays until it is really left.
    pub(super) given_up: bool,
    last: i32,
}

struct Open {
    path: Vec<u8>,
    format: Format,
    version: Version,
    /// What is on its way to the server.
    saving: Option<String>,
    /// What the user wanted to save meanwhile.
    later: Option<String>,
}

impl Shell {
    pub fn edit_file(&mut self, id: u32) {
        let Some((path, entry)) = self.tree.file(id) else {
            return;
        };
        let same = self
            .editor
            .open
            .as_ref()
            .is_some_and(|open| open.path == path);
        if entry.folder || entry.special || same || self.must_ask(Next::Open(id)) {
            return;
        }
        if let Some(files) = &self.files {
            self.editor.opening = Some(path.clone());
            self.editor.asked = Some((path.clone(), entry));
            self.link.open_text(files.clone(), path);
        }
    }

    /// Downloads what a message has said cannot be edited.
    pub(super) fn download_refused(&mut self, kind: ToastKind) {
        let mut all = self.editor.refused.iter();
        if let Some(place) = all.position(|refused| refused.0 == kind) {
            let (_, path, entry) = self.editor.refused.remove(place);
            self.work.add(Job::Download {
                path,
                entry,
                to: None,
                zip: false,
            });
            self.next_job();
        }
    }

    pub(super) fn file_opened(&mut self, path: Vec<u8>, result: Result<Text, NotOpened>) {
        // Meanwhile the user may want another one.
        if self.editor.opening.as_ref() != Some(&path) {
            return;
        }
        self.editor.opening = None;
        let shown = readable(&path);
        match result {
            Ok(text) => {
                self.editor.last += 1;
                let info = EditorInfo {
                    id: self.editor.last,
                    name: readable(split(&path).1).into(),
                    path: shown.into(),
                    crlf: text.format.crlf,
                };
                self.editor.open = Some(Open {
                    path,
                    format: text.format,
                    version: text.version,
                    saving: None,
                    later: None,
                });
                self.state(|state| {
                    state.set_editor_text(text.text.into());
                    state.set_editor_changed(false);
                    state.set_saving(false);
                    state.set_save_problem(SaveProblem::None);
                    state.set_editor(info);
                });
            }
            Err(problem) => {
                let (kind, detail) = match problem {
                    NotOpened::TooBig => (ToastKind::OpenTooBig, shown),
                    NotOpened::NoText => (ToastKind::OpenNoText, shown),
                    NotOpened::Server(Problem::Denied) => (ToastKind::OpenDenied, shown),
                    NotOpened::Server(Problem::Missing) => (ToastKind::OpenMissing, shown),
                    NotOpened::Server(Problem::Other(reason) | Problem::Gone(reason)) => {
                        (ToastKind::OpenFailed, format!("{shown}\n{reason}"))
                    }
                };
                self.toasts.show(kind, detail);
                if let Some((asked, entry)) = self.editor.asked.take()
                    && asked == path
                {
                    self.editor.refused.retain(|refused| refused.0 != kind);
                    self.editor.refused.push((kind, path, entry));
                }
            }
        }
    }

    /// Saves the text. `admin` does it through `sudo`, `anyway` over changes of others.
    pub fn save_file(&mut self, text: String, anyway: bool, admin: bool, password: String) {
        let Some(open) = &mut self.editor.open else {
            return;
        };
        if let Some(first) = &open.saving {
            open.later = (*first != text).then_some(text);
            return;
        }
        let Some(connection) = &self.connection else {
            return self.show_save_problem(SaveProblem::Gone, "");
        };
        // The window does not offer it either.
        let admin = admin && self.settings.system_files;
        let rights = match (admin, password.is_empty()) {
            (false, _) => Rights::User,
            (true, true) => Rights::Admin(None),
            (true, false) => Rights::Admin(Some(password)),
        };
        self.link.save_text(
            connection.clone(),
            open.path.clone(),
            edit::encode(&text, open.format),
            (!anyway).then(|| open.version.clone()),
            rights,
        );
        open.saving = Some(text);
        self.state(|state| {
            state.set_saving(true);
            state.set_save_problem(SaveProblem::None);
        });
    }

    pub(super) fn file_saved(&mut self, result: Result<Version, NotSaved>) {
        let Some(open) = &mut self.editor.open else {
            return;
        };
        let Some(text) = open.saving.take() else {
            return;
        };
        let later = open.later.take();
        if let Ok(version) = &result {
            open.version = version.clone();
        }
        self.state(|state| state.set_saving(false));
        match result {
            Ok(_) => {
                self.state(|state| state.set_editor_text(text.into()));
                if let Some(later) = later {
                    return self.save_file(later, false, false, String::new());
                }
                self.refresh_files();
                if let Some(next) = self.editor.next.take() {
                    self.state(|state| state.set_editor_changed(false));
                    self.go_on(next);
                }
            }
            Err(failure) => {
                self.editor.next = None;
                let (problem, reason) = match failure {
                    NotSaved::Changed => (SaveProblem::Changed, String::new()),
                    NotSaved::Denied => (SaveProblem::Denied, String::new()),
                    NotSaved::PasswordNeeded => (SaveProblem::PasswordNeeded, String::new()),
                    NotSaved::PasswordWrong => (SaveProblem::PasswordWrong, String::new()),
                    NotSaved::NoAdmin => (SaveProblem::NoAdmin, String::new()),
                    NotSaved::DiskFull => (SaveProblem::DiskFull, String::new()),
                    NotSaved::Other(reason) => (SaveProblem::Other, reason),
                    NotSaved::Gone(_) => (SaveProblem::Gone, String::new()),
                };
                self.show_save_problem(problem, &reason);
            }
        }
    }

    fn show_save_problem(&self, problem: SaveProblem, reason: &str) {
        self.state(|state| {
            state.set_save_reason(reason.into());
            state.set_save_problem(problem);
        });
    }

    pub(super) fn open_path(&self) -> Option<&[u8]> {
        self.editor.open.as_ref().map(|open| open.path.as_slice())
    }

    pub(super) fn text_is_at(&mut self, path: Vec<u8>) {
        self.state(|state| {
            let mut info = state.get_editor();
            info.name = readable(split(&path).1).into();
            info.path = readable(&path).into();
            state.set_editor(info);
        });
        if let Some(open) = &mut self.editor.open {
            open.path = path;
        }
    }

    /// A file or a folder was deleted. A text from it is closed, unless there is something to lose.
    pub(super) fn text_is_gone(&mut self, path: &[u8]) {
        let is_in = |open: &[u8]| {
            let rest = open.strip_prefix(path);
            rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(b"/"))
        };
        if !self.open_path().is_some_and(is_in) {
            return;
        }
        let mut changed = false;
        self.state(|state| changed = state.get_editor_changed());
        if changed {
            self.show_save_problem(SaveProblem::Changed, "");
        } else {
            self.forget_text();
        }
    }

    /// The answer to a save never comes when the connection is lost.
    pub(super) fn save_lost(&mut self) {
        self.editor.opening = None;
        if let Some(open) = &mut self.editor.open
            && open.saving.take().is_some()
        {
            open.later = None;
            self.editor.next = None;
            self.state(|state| state.set_saving(false));
            self.show_save_problem(SaveProblem::Gone, "");
        }
    }

    /// Asks the user when a text would be lost, or something that runs. Then the rest has to wait.
    pub(super) fn must_ask(&mut self, next: Next) -> bool {
        let mut changed = false;
        self.state(|state| changed = state.get_editor_changed());
        let given_up = std::mem::take(&mut self.editor.given_up);
        if !changed || self.editor.open.is_none() || given_up {
            let stays = matches!(next, Next::Close | Next::Open(_));
            return !stays && self.ends_something(next, given_up);
        }
        self.editor.next = Some(next);
        self.state(|state| state.set_asks_unsaved(state.get_asks_unsaved() + 1));
        true
    }

    /// The user wants to save first. What had to wait goes on once that has worked.
    pub fn save_and_go_on(&mut self, text: String) {
        self.save_file(text, false, false, String::new());
    }

    pub fn drop_and_go_on(&mut self) {
        self.editor.given_up = true;
        if let Some(next) = self.editor.next.take() {
            self.go_on(next);
        }
    }

    pub fn stay(&mut self) {
        self.editor.next = None;
    }

    pub(super) fn go_on(&mut self, next: Next) {
        match next {
            Next::Close => self.close_file(),
            Next::Open(id) => self.edit_file(id),
            Next::Server(id) => self.open_server(id),
            Next::Changed(id) => self.open_changed(id),
            Next::RemoveServer(id) => self.remove_server(id),
            Next::Disconnect => self.disconnect(),
            Next::Quit => {
                if self.may_quit() {
                    let _ = slint::quit_event_loop();
                }
            }
        }
    }

    pub fn close_file(&mut self) {
        if !self.must_ask(Next::Close) {
            self.forget_text();
        }
    }

    /// Whether the window may close.
    pub fn may_quit(&mut self) -> bool {
        !self.must_ask(Next::Quit)
    }

    pub(super) fn forget_text(&mut self) {
        self.editor.open = None;
        self.editor.opening = None;
        self.state(|state| {
            state.set_editor(EditorInfo::default());
            state.set_editor_text("".into());
            state.set_editor_changed(false);
            state.set_saving(false);
            state.set_save_problem(SaveProblem::None);
        });
    }

    /// Reads the file again and gives up what was typed.
    pub fn reload_file(&mut self) {
        if let (Some(open), Some(files)) = (&self.editor.open, &self.files) {
            self.editor.opening = Some(open.path.clone());
            self.link.open_text(files.clone(), open.path.clone());
        }
    }
}

/// Where the next occurrence starts and ends, in bytes as the text field counts them. Case does not
/// matter for the letters of English; starts over at the end.
pub fn find(text: &str, wanted: &str, from: usize, back: bool) -> Option<(usize, usize)> {
    if wanted.is_empty() {
        return None;
    }
    let (text, wanted) = (text.to_ascii_lowercase(), wanted.to_ascii_lowercase());
    let from = (0..=from.min(text.len()))
        .rev()
        .find(|at| text.is_char_boundary(*at))?;
    let start = if back {
        text[..from].rfind(&wanted).or_else(|| text.rfind(&wanted))
    } else {
        text[from..]
            .find(&wanted)
            .map(|at| from + at)
            .or_else(|| text.find(&wanted))
    }?;
    Some((start, start + wanted.len()))
}

#[cfg(test)]
mod tests {
    use super::find;

    #[test]
    fn finding() {
        let text = "Żółw żółw Port port";
        assert_eq!(find("Port port", "PORT", 0, false), Some((0, 4)));
        assert_eq!(find("Port port", "PORT", 4, false), Some((5, 9)));
        assert_eq!(find("Port port", "PORT", 9, false), Some((0, 4)));
        assert_eq!(find("Port port", "port", 5, true), Some((0, 4)));
        assert_eq!(find("Port port", "port", 0, true), Some((5, 9)));
        assert!(find(text, "żółw", 1, false).is_some());
        assert_eq!(find(text, "", 0, false), None);
        assert_eq!(find(text, "x", 0, false), None);
    }
}
