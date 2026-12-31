//! The text file that is open in the middle of the window.

use super::Shell;
use crate::{
    EditorInfo, EditorLine, EditorPaint, EditorRun, ReadProblem, SaveProblem, ToastKind,
    document::{Batch, Document, Place},
    tree::readable,
    view::{self, Action, FIRST, Held, Need, Row, Told, View},
    work::Job,
};
use inkeeper_core::{
    edit::{self, NotSaved, Part, Rights, Version},
    files::{Entry, Problem, split},
};
use slint::{Model, ModelRc, VecModel};
use std::rc::Rc;

/// Smaller files are sent as a whole, which also works where the server cannot tell their version.
const SMALL: u64 = 1024 * 1024;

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
    /// What cannot be edited but downloaded.
    refused: Option<(Vec<u8>, Entry)>,
    asked: Option<(Vec<u8>, Entry)>,
    next: Option<Next>,
    /// The user does not want to save the text. It stays until it is really left.
    pub(super) given_up: bool,
    /// The user has answered that the text is saved first.
    saves_first: bool,
    last: i32,
    /// The lines in sight, and what is drawn in them.
    lines: Rc<VecModel<EditorLine>>,
    drawn: Vec<Row>,
    /// The cells that fit into the window.
    size: (usize, usize),
}

struct Open {
    path: Vec<u8>,
    version: Version,
    view: View,
    /// Tells the answer that is waited for from those that are too late.
    reading: Option<u32>,
    readings: u32,
    /// Nothing more is read until the user has decided.
    stuck: bool,
    /// The size of the file that is on its way to the server.
    saving: Option<u64>,
    /// The user wanted to save once more meanwhile.
    later: bool,
}

/// What was read: this again, and maybe what comes behind it.
struct Reading {
    again: Option<(Place, Vec<u8>)>,
    next: Option<Batch>,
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
            self.read_first(files.clone(), path);
        }
    }

    /// Reads the beginning of a file. The rest comes while the user already sees that.
    fn read_first(&self, files: std::sync::Arc<inkeeper_core::files::Files>, path: Vec<u8>) {
        let read = async move {
            let read = edit::read_part(&files, &path, 0, FIRST).await;
            let opened = read.map(|(bytes, version)| {
                // Some files of the system have a content but no size.
                let size = match bytes.len() as u64 {
                    FIRST => version.size().max(FIRST),
                    all => all,
                };
                Document::open(&bytes, size).map(|document| (document, version))
            });
            (path, opened)
        };
        self.link.ask(read, |shell, (path, opened)| {
            shell.file_opened(path, opened)
        });
    }

    /// Downloads what a message has said cannot be edited.
    pub(super) fn download_refused(&mut self) {
        if let Some((path, entry)) = self.editor.refused.take() {
            self.work.add(Job::Download {
                path,
                entry,
                to: None,
                zip: false,
            });
            self.next_job();
        }
    }

    fn file_opened(&mut self, path: Vec<u8>, result: Result<Option<(Document, Version)>, Problem>) {
        // Meanwhile the user may want another one.
        if self.editor.opening.as_ref() != Some(&path) {
            return;
        }
        self.editor.opening = None;
        let shown = readable(&path);
        let (kind, detail) = match result {
            Ok(Some((document, version))) => {
                self.editor.last += 1;
                let info = EditorInfo {
                    id: self.editor.last,
                    name: readable(split(&path).1).into(),
                    path: shown.into(),
                };
                let mut view = View::new(document);
                let (columns, rows) = self.editor.size;
                view.resize(columns, rows);
                self.editor.open = Some(Open {
                    path,
                    version,
                    view,
                    reading: None,
                    readings: 0,
                    stuck: false,
                    saving: None,
                    later: false,
                });
                self.state(|state| {
                    state.set_saving(false);
                    state.set_save_problem(SaveProblem::None);
                    state.set_read_problem(ReadProblem::None);
                    state.set_find_missing(false);
                    state.set_editor(info);
                });
                self.show_text();
                return self.read_on();
            }
            Ok(None) => (ToastKind::OpenNoText, shown),
            Err(Problem::Denied) => (ToastKind::OpenDenied, shown),
            Err(Problem::Missing) => (ToastKind::OpenMissing, shown),
            Err(Problem::Other(reason) | Problem::Gone(reason)) => {
                (ToastKind::OpenFailed, format!("{shown}\n{reason}"))
            }
        };
        self.toasts.show(kind, detail);
        self.editor.refused = self.editor.asked.take().filter(|asked| asked.0 == path);
    }

    // Reading the rest of it

    /// Reads what the window or something that waits needs next, one part after the other.
    pub(super) fn read_on(&mut self) {
        let (Some(open), Some(files)) = (&mut self.editor.open, &self.files) else {
            return;
        };
        if open.reading.is_some() || open.saving.is_some() || open.stuck {
            return;
        }
        let Some(need) = open.view.needs() else {
            return;
        };
        open.readings += 1;
        let number = open.readings;
        open.reading = Some(number);
        let (id, files, path) = (self.editor.last, files.clone(), open.path.clone());
        let (size, crlf) = open.view.document.kind();
        let last = open.view.document.last();
        let read = async move {
            let (again, next) = match need {
                // What is before it shows whether it is still the same file.
                Need::Next(next) => (last, Some(next)),
                Need::Again(again) => (Some(again), None),
            };
            let start = again.or(next).map_or(0, |place| place.start);
            let both = [again, next].into_iter().flatten();
            let length = both.map(|place| place.length).sum();
            let read = edit::read_part(&files, &path, start, length).await;
            read.map(|(mut bytes, version)| {
                // It got shorter, so it is another one.
                if (bytes.len() as u64) < length || version.size() < size {
                    return None;
                }
                let rest = bytes.split_off(again.map_or(0, |place| place.length as usize));
                Some(Reading {
                    again: again.map(|place| (place, bytes)),
                    next: next.map(|place| Batch::new(&rest, place.start, size, crlf)),
                })
            })
        };
        self.link.ask(read, move |shell, read| {
            if shell.editor.last == id {
                shell.was_read(number, read);
            }
        });
    }

    fn was_read(&mut self, number: u32, read: Result<Option<Reading>, Problem>) {
        let Some(open) = &mut self.editor.open else {
            return;
        };
        if open.reading != Some(number) {
            return;
        }
        open.reading = None;
        let document = &mut open.view.document;
        let problem = match read {
            Ok(Some(Reading { again, next })) => {
                let is_same = again.is_none_or(|(place, bytes)| {
                    document.is_same(place, &bytes) && document.fill(place, &bytes)
                });
                if let Some(next) = next.filter(|_| is_same) {
                    document.add(next);
                }
                (!is_same).then_some((ReadProblem::Changed, String::new()))
            }
            Ok(None) | Err(Problem::Missing) => Some((ReadProblem::Changed, String::new())),
            // It goes on with the next connection.
            Err(Problem::Gone(_)) => return,
            Err(Problem::Denied) => Some((ReadProblem::Other, String::new())),
            Err(Problem::Other(reason)) => Some((ReadProblem::Other, reason)),
        };
        if let Some((problem, reason)) = problem {
            open.stuck = true;
            open.view.cancel();
            self.state(|state| {
                state.set_read_reason(reason.into());
                state.set_read_problem(problem);
            });
            return self.show_text();
        }
        let told = open.view.go_on();
        self.tell(told);
        self.show_text();
        self.read_on();
    }

    /// The user wants another attempt.
    pub fn read_again(&mut self) {
        if let Some(open) = &mut self.editor.open {
            open.stuck = false;
        }
        self.state(|state| state.set_read_problem(ReadProblem::None));
        self.read_on();
    }

    // What the user does with the text

    fn with_view(&mut self, change: impl FnOnce(&mut View) -> Told) {
        let Some(open) = &mut self.editor.open else {
            return;
        };
        let told = change(&mut open.view);
        self.tell(told);
        self.show_text();
        self.read_on();
    }

    fn tell(&mut self, told: Told) {
        match told {
            Told::Nothing => {}
            Told::Copied(text) => self.state(|state| {
                state.set_copied_text(text.into());
                state.set_copies(state.get_copies() + 1);
            }),
            Told::NotFound => self.state(|state| state.set_find_missing(true)),
            Told::Broken => self.toasts.show(ToastKind::EditBroken, String::new()),
            Told::TooMuch => self.toasts.show(ToastKind::CopyTooMuch, String::new()),
        }
    }

    pub fn resize_editor(&mut self, columns: i32, rows: i32) {
        self.editor.size = (columns.max(1) as usize, rows.max(1) as usize);
        let (columns, rows) = self.editor.size;
        self.with_view(|view| {
            view.resize(columns, rows);
            Told::Nothing
        });
    }

    /// False when the key means nothing to a text.
    pub fn editor_key(&mut self, text: &str, held: Held) -> bool {
        // Slint names the keys Shift, Ctrl, Alt, Caps Lock and Meta like this.
        let is_modifier = text.starts_with(|one| ('\x10'..='\x18').contains(&one));
        if is_modifier || self.editor.open.is_none() {
            return false;
        }
        if text.starts_with('\x1b') {
            let mut waited = false;
            self.with_view(|view| {
                waited = view.cancel();
                Told::Nothing
            });
            return waited;
        }
        let Some(action) = view::action_of(text, held) else {
            return false;
        };
        self.with_view(|view| view.act(action));
        true
    }

    pub fn copy_in_editor(&mut self, cut: bool) {
        self.with_view(|view| view.act(Action::Copy { cut }));
    }

    pub fn paste_in_editor(&mut self, text: &str) {
        if !text.is_empty() {
            let text = view::pasted(text);
            self.with_view(|view| view.act(Action::Type(text)));
        }
    }

    pub fn select_all_in_editor(&mut self) {
        self.with_view(|view| view.act(Action::SelectAll));
    }

    pub fn click_in_editor(&mut self, column: f32, row: f32, clicks: i32, extend: bool) {
        self.with_view(|view| {
            view.act(Action::Click {
                column: column.into(),
                row: row.into(),
                clicks,
                extend,
            })
        });
    }

    pub fn scroll_editor(&mut self, lines: f32, columns: f32) {
        self.with_view(|view| {
            view.cancel();
            view.scroll(lines.into(), columns.into());
            Told::Nothing
        });
    }

    /// To a part of the text, from 0 to 1.
    pub fn scroll_editor_to(&mut self, part: f32, aside: bool) {
        self.with_view(|view| {
            if aside {
                view.scroll_aside_to(part.into());
                return Told::Nothing;
            }
            view.scroll_to(part.into())
        });
    }

    pub fn find_in_editor(&mut self, wanted: &str, back: bool) {
        self.state(|state| state.set_find_missing(false));
        self.with_view(|view| view.find_next(wanted, back));
    }

    pub fn stop_waiting(&mut self) {
        self.with_view(|view| {
            view.cancel();
            Told::Nothing
        });
    }

    pub fn read_editor_aloud(&self) -> String {
        let open = self.editor.open.as_ref();
        open.map_or(String::new(), |open| open.view.read_aloud())
    }

    pub(super) fn editor_lines(&self) -> ModelRc<EditorLine> {
        ModelRc::from(self.editor.lines.clone())
    }

    /// Draws what is in sight. Lines that are the same stay as they are.
    fn show_text(&mut self) {
        let Some(open) = &self.editor.open else {
            return;
        };
        let (shown, paint) = (open.view.shown(), open.view.paint());
        let document = &open.view.document;
        let changed = document.is_changed();
        let progress = if open.view.is_waiting() {
            (document.progress() * 100.) as i32
        } else {
            -1
        };
        let is_here = document.is_here();
        self.state(|state| {
            state.set_editor_changed(changed);
            state.set_editor_whole(is_here);
            state.set_editor_progress(progress);
            state.set_editor_revision(state.get_editor_revision().wrapping_add(1));
            let (column, line) = paint
                .cursor
                .map_or((-1, -1), |(column, line)| (column as i32, line as i32));
            state.set_editor_paint(EditorPaint {
                column,
                line,
                hidden_line: paint.hidden_line as f32,
                hidden_column: paint.hidden_column as f32,
                down: paint.down.0 as f32,
                down_size: paint.down.1 as f32,
                aside: paint.aside.0 as f32,
                aside_size: paint.aside.1 as f32,
                digits: paint.digits as i32,
                chosen: !open.view.selection().is_empty(),
            });
        });
        let row = |row: &Row| EditorLine {
            number: row.number.to_string().into(),
            from: row.selected.start as i32,
            to: row.selected.end as i32,
            runs: ModelRc::new(VecModel::from_iter(row.runs.iter().map(|run| EditorRun {
                column: run.column as i32,
                columns: run.columns as i32,
                text: (&run.text).into(),
            }))),
        };
        let (lines, drawn) = (&self.editor.lines, &mut self.editor.drawn);
        while lines.row_count() > shown.len() {
            lines.remove(lines.row_count() - 1);
        }
        drawn.truncate(shown.len());
        for (place, one) in shown.into_iter().enumerate() {
            if place >= drawn.len() {
                lines.push(row(&one));
                drawn.push(one);
            } else if drawn[place] != one {
                lines.set_row_data(place, row(&one));
                drawn[place] = one;
            }
        }
    }

    // Saving

    /// Saves the text. `admin` does it through `sudo`, `anyway` over changes of others.
    pub fn save_file(&mut self, anyway: bool, admin: bool, password: String) {
        let Some(open) = &mut self.editor.open else {
            return;
        };
        if open.saving.is_some() {
            open.later = true;
            return;
        }
        let Some(connection) = &self.connection else {
            return self.show_save_problem(SaveProblem::Gone, "");
        };
        let document = &mut open.view.document;
        let is_here = document.is_here();
        // Nobody knows any more what the rest of the file would be.
        if anyway && !is_here {
            return;
        }
        // The window does not offer it either.
        let admin = admin && self.settings.system_files;
        let rights = match (admin, password.is_empty()) {
            (false, _) => Rights::User,
            (true, true) => Rights::Admin(None),
            (true, false) => Rights::Admin(Some(password)),
        };
        let parts = document.parts(is_here && (anyway || document.kind().0 <= SMALL));
        let sizes = parts.iter().map(|part| match part {
            Part::Old { length, .. } => *length,
            Part::New(bytes) => bytes.len() as u64,
        });
        open.saving = Some(sizes.sum());
        // An answer would be about the old file.
        open.reading = None;
        let (connection, path) = (connection.clone(), open.path.clone());
        let version = (!anyway).then(|| open.version.clone());
        self.link
            .save_text(connection, path, parts, version, rights);
        self.state(|state| {
            state.set_saving(true);
            state.set_save_problem(SaveProblem::None);
        });
    }

    pub(super) fn file_saved(&mut self, result: Result<Version, NotSaved>) {
        let Some(open) = &mut self.editor.open else {
            return;
        };
        let Some(size) = open.saving.take() else {
            return;
        };
        let later = std::mem::take(&mut open.later);
        open.view.document.stored(result.is_ok().then_some(size));
        if let Ok(version) = &result {
            open.version = version.clone();
        }
        self.state(|state| state.set_saving(false));
        self.show_text();
        match result {
            Ok(_) => {
                let open = self.editor.open.as_ref();
                let is_changed = open.is_some_and(|open| open.view.document.is_changed());
                if later && is_changed {
                    return self.save_file(false, false, String::new());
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
        self.read_on();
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
        let Some(open) = &mut self.editor.open else {
            return;
        };
        open.reading = None;
        if open.saving.take().is_some() {
            open.view.document.stored(None);
            open.later = false;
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
        self.editor.saves_first = false;
        self.state(|state| state.set_asks_unsaved(state.get_asks_unsaved() + 1));
        true
    }

    /// The user wants to save first. What had to wait goes on once that has worked.
    pub fn save_and_go_on(&mut self) {
        self.editor.saves_first = true;
        self.save_file(false, false, String::new());
    }

    pub fn drop_and_go_on(&mut self) {
        self.editor.given_up = true;
        if let Some(next) = self.editor.next.take() {
            self.go_on(next);
        }
    }

    /// The question was closed. Unless it was answered nothing goes on.
    pub fn stay(&mut self) {
        if !self.editor.saves_first {
            self.editor.next = None;
        }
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
            state.set_editor_changed(false);
            state.set_saving(false);
            state.set_save_problem(SaveProblem::None);
            state.set_read_problem(ReadProblem::None);
        });
    }

    /// Reads the file again and gives up what was typed.
    pub fn reload_file(&mut self) {
        if let (Some(open), Some(files)) = (&self.editor.open, &self.files) {
            self.editor.opening = Some(open.path.clone());
            self.read_first(files.clone(), open.path.clone());
        }
    }
}
