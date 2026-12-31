//! The terminals below the editor. Their shells end with the connection; what they have shown stays
//! until the user closes them.

use super::Shell;
use crate::{
    TerminalKey, TerminalPaint, TerminalTab, Theme,
    screen::{self, Colors, Held, Screen},
    toasts::first_lines,
    with_shell,
};
use inkeeper_core::{
    setups::minecraft,
    terminal::{self, Size},
};
use slint::{ComponentHandle, Global, Model, ModelRc, Timer, VecModel};
use std::{
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// About thirty in a second.
const BETWEEN_PICTURES: Duration = Duration::from_millis(33);

struct Terminal {
    id: i32,
    screen: Arc<Mutex<Screen>>,
    ended: bool,
    /// The service whose console this is.
    service: Option<Service>,
}

struct Service {
    folder: String,
    name: String,
}

pub struct Terminals {
    list: Vec<Terminal>,
    current: i32,
    last: i32,
    size: Size,
    /// Lines that would run at once, until the user has agreed.
    paste: String,
    lines: Rc<VecModel<crate::TerminalLine>>,
    /// What the lines were made of, to change only those that differ.
    drawn: Vec<Vec<crate::TerminalRun>>,
    drawn_at: Option<Instant>,
}

impl Default for Terminals {
    fn default() -> Self {
        Self {
            list: Vec::new(),
            current: 0,
            last: 0,
            // Until the window tells the real one.
            size: Size {
                columns: 80,
                lines: 12,
            },
            paste: String::new(),
            lines: Rc::default(),
            drawn: Vec::new(),
            drawn_at: None,
        }
    }
}

impl Shell {
    fn terminal(&self) -> Option<&Terminal> {
        let current = self.terminals.current;
        self.terminals
            .list
            .iter()
            .find(|terminal| terminal.id == current)
    }

    fn on_screen(&self, action: impl FnOnce(&mut Screen)) {
        if let Some(terminal) = self.terminal() {
            action(&mut terminal.screen.lock().unwrap());
        }
    }

    /// Starts one more, in the folder of this file or in the home folder.
    pub fn new_terminal(&mut self, id: u32) {
        let command = self
            .tree
            .folder_of(id)
            .and_then(|folder| self.tree.file(folder))
            .map(|(path, _)| terminal::in_folder(&path));
        self.start_terminal(command, None);
    }

    /// Shows the console of a service, the one that is open already if there is one.
    pub fn open_console(&mut self, folder: &str, off: &str) {
        let is_it = |one: &&Terminal| {
            let service = one.service.as_ref();
            !one.ended && service.is_some_and(|service| service.folder == folder)
        };
        if let Some(id) = self.terminals.list.iter().find(is_it).map(|one| one.id) {
            return self.open_terminal(id);
        }
        let Some(setup) = self.setup(folder) else {
            return;
        };
        let service = Service {
            folder: folder.to_owned(),
            name: setup.about.name.clone(),
        };
        self.start_terminal(Some(minecraft::console(folder, off)), Some(service));
    }

    /// Closes the console of a service that is to be deleted.
    pub(super) fn close_console(&mut self, folder: &str) {
        let is_it = |one: &&Terminal| one.service.as_ref().is_some_and(|one| one.folder == folder);
        let consoles: Vec<_> = self
            .terminals
            .list
            .iter()
            .filter(is_it)
            .map(|one| one.id)
            .collect();
        for id in consoles {
            self.close_terminal(id);
        }
    }

    fn start_terminal(&mut self, command: Option<Vec<u8>>, service: Option<Service>) {
        let Some(connection) = self.connection.clone() else {
            return;
        };
        let (input, received) = tokio::sync::mpsc::unbounded_channel();
        let size = self.terminals.size;
        let screen = Arc::new(Mutex::new(Screen::new(size, input)));
        self.terminals.last += 1;
        let id = self.terminals.last;
        self.terminals.list.push(Terminal {
            id,
            screen: screen.clone(),
            ended: false,
            service,
        });
        self.terminals.current = id;
        // However much comes at once, the window draws only the last state of it.
        let waiting = Arc::new(AtomicBool::new(false));
        // The screen has the way to the input of the shell. Only the tab may keep it, or else the shell
        // would never notice that the tab is closed.
        let screen = Arc::downgrade(&screen);
        let output = move |bytes: &[u8]| {
            let Some(screen) = screen.upgrade() else {
                return;
            };
            screen.lock().unwrap().feed(bytes);
            if !waiting.swap(true, Ordering::AcqRel) {
                let waiting = waiting.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    let draw = move || {
                        waiting.store(false, Ordering::Release);
                        with_shell(|shell| shell.terminal_changed(id));
                    };
                    let pause = with_shell(|shell| shell.pause_before_drawing());
                    if pause.is_zero() {
                        draw();
                    } else {
                        Timer::single_shot(pause, draw);
                    }
                });
            }
        };
        self.link
            .run_terminal(connection, size, command, received, output, move || {
                with_shell(|shell| shell.terminal_ended(id))
            });
        self.show_terminals();
    }

    pub fn open_terminal(&mut self, id: i32) {
        self.terminals.current = id;
        self.on_screen(|_| {});
        self.fit_terminal();
        self.show_terminals();
    }

    /// Closes it, but asks before if that ends a program.
    pub fn leave_terminal(&mut self, id: i32) {
        let list = &self.terminals.list;
        // The service goes on without its console.
        if list.iter().any(|one| one.id == id && one.service.is_some()) {
            return self.close_terminal(id);
        }
        let running = |terminal: &&Terminal| !terminal.ended;
        let place = list.iter().filter(running).position(|one| one.id == id);
        let (Some(place), Some(connection)) = (place, self.connection.clone()) else {
            return self.close_terminal(id);
        };
        let all = list.iter().filter(running).count();
        let question = async move {
            let programs = terminal::programs(&connection);
            tokio::time::timeout(Duration::from_secs(2), programs).await
        };
        self.link.ask(question, move |shell, programs| {
            let known = programs.ok().flatten().filter(|names| names.len() == all);
            let list = &shell.terminals.list;
            let is_full = || {
                let mut terminals = list.iter().filter(|one| one.id == id);
                terminals.any(|one| one.screen.lock().unwrap().is_full())
            };
            let program = match known {
                Some(mut names) => Some(names.swap_remove(place)).filter(|name| !name.is_empty()),
                None => is_full().then(String::new),
            };
            match program {
                Some(program) => shell.state(|state| {
                    state.set_running(program.into());
                    state.set_leaving(id);
                    state.set_asks_leave(state.get_asks_leave() + 1);
                }),
                None => shell.close_terminal(id),
            }
        });
    }

    /// The terminals that have not ended, from the oldest to the newest: whether each is the console of a
    /// service, which goes on without it.
    pub(super) fn running_terminals(&self) -> Vec<bool> {
        let running = self.terminals.list.iter().filter(|one| !one.ended);
        running.map(|one| one.service.is_some()).collect()
    }

    pub fn close_terminal(&mut self, id: i32) {
        let Some(place) = self.terminals.list.iter().position(|one| one.id == id) else {
            return;
        };
        // Its shell ends because nobody gives it input any more.
        self.terminals.list.remove(place);
        if self.terminals.current == id {
            let next = self
                .terminals
                .list
                .get(place)
                .or(self.terminals.list.last());
            self.terminals.current = next.map_or(0, |one| one.id);
            self.fit_terminal();
        }
        self.show_terminals();
    }

    pub(super) fn close_terminals(&mut self) {
        self.terminals.list.clear();
        self.terminals.current = 0;
        self.show_terminals();
    }

    fn terminal_ended(&mut self, id: i32) {
        let connected = self.connection.as_ref().is_some_and(|c| !c.is_over());
        if connected {
            // The user has left the shell, so the terminal goes as well.
            self.close_terminal(id);
        } else if let Some(terminal) = self.terminals.list.iter_mut().find(|one| one.id == id) {
            terminal.ended = true;
            self.show_terminals();
        }
    }

    pub(super) fn terminals_lost(&mut self) {
        for terminal in &mut self.terminals.list {
            terminal.ended = true;
        }
        self.show_terminals();
    }

    /// A key is answered at once, but a program that writes without end is not drawn more often than
    /// anybody can see.
    fn pause_before_drawing(&self) -> Duration {
        let last = self.terminals.drawn_at;
        last.map_or(Duration::ZERO, |last| {
            BETWEEN_PICTURES.saturating_sub(last.elapsed())
        })
    }

    fn terminal_changed(&mut self, id: i32) {
        self.terminals.drawn_at = Some(Instant::now());
        if id == self.terminals.current {
            self.draw_terminal();
        }
        self.show_tabs();
    }

    pub fn resize_terminal(&mut self, columns: i32, lines: i32) {
        let size = Size {
            columns: columns.clamp(2, 1000) as u16,
            lines: lines.clamp(1, 500) as u16,
        };
        if self.terminals.size != size {
            self.terminals.size = size;
            self.fit_terminal();
            self.draw_terminal();
        }
    }

    /// Only the one on the screen follows the window; the others do once they are shown.
    fn fit_terminal(&self) {
        let size = self.terminals.size;
        self.on_screen(|screen| screen.resize(size));
    }

    pub fn terminal_key(&mut self, key: TerminalKey) -> bool {
        let held = Held {
            control: key.control,
            alt: key.alt,
            shift: key.shift,
        };
        let mut taken = false;
        self.on_screen(|screen| taken = screen.key(&key.text, held));
        self.draw_terminal();
        taken
    }

    pub fn paste_in_terminal(&mut self, text: &str) {
        let mut asks = false;
        self.on_screen(|screen| {
            asks = screen.would_run(text);
            if !asks {
                screen.paste(text);
            }
        });
        if asks {
            text.clone_into(&mut self.terminals.paste);
            self.state(|state| {
                state.set_paste_lines(text.trim_end().lines().count() as i32);
                state.set_paste_text(first_lines(text.trim_end()).into());
                state.set_asks_paste(state.get_asks_paste() + 1);
            });
        }
        self.draw_terminal();
    }

    pub fn answer_paste(&mut self, yes: bool) {
        let text = std::mem::take(&mut self.terminals.paste);
        if yes {
            self.on_screen(|screen| screen.paste(&text));
            self.draw_terminal();
        }
    }

    pub fn scroll_terminal(&mut self, lines: i32) {
        self.on_screen(|screen| screen.scroll(lines));
        self.draw_terminal();
    }

    pub fn page_terminal(&mut self, up: bool) {
        self.on_screen(|screen| screen.scroll_page(up));
        self.draw_terminal();
    }

    pub fn select_in_terminal(&mut self, column: f32, line: i32, clicks: i32) {
        self.on_screen(|screen| match clicks {
            0 => screen.select_to(column, line),
            clicks => screen.select_from(column, line, clicks),
        });
        self.draw_terminal();
    }

    pub fn select_all_in_terminal(&mut self) {
        self.on_screen(Screen::select_all);
        self.draw_terminal();
    }

    /// The chosen text, for the clipboard. It is not chosen any more afterwards.
    pub fn take_selection(&mut self) -> String {
        let mut text = String::new();
        self.on_screen(|screen| {
            text = screen.selection();
            screen.unselect();
        });
        self.draw_terminal();
        text
    }

    fn show_terminals(&mut self) {
        self.show_tabs();
        self.draw_terminal();
    }

    fn show_tabs(&self) {
        let tabs: Vec<TerminalTab> = self
            .terminals
            .list
            .iter()
            .map(|terminal| TerminalTab {
                id: terminal.id,
                title: match &terminal.service {
                    Some(service) => (&service.name).into(),
                    None => terminal.screen.lock().unwrap().title().into(),
                },
                ended: terminal.ended,
            })
            .collect();
        self.state(|state| {
            // Making the tabs anew would take the pointer from the one below it.
            if !state.get_terminals().iter().eq(tabs.iter().cloned()) {
                state.set_terminals(ModelRc::from(Rc::new(VecModel::from(tabs))));
            }
            state.set_terminal(self.terminals.current);
        });
    }

    /// Also for a change of the theme.
    pub fn draw_terminal(&mut self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let theme = Theme::get(&app);
        let colors = Colors {
            ansi: theme.get_terminal().iter().collect(),
            text: theme.get_text(),
            board: theme.get_board(),
            selected: theme.get_chosen(),
        };
        let shown = match self.terminal() {
            Some(terminal) => {
                let screen = terminal.screen.lock().unwrap();
                let mut paint = TerminalPaint {
                    chosen: screen.has_selection(),
                    ..Default::default()
                };
                let shown = screen.shown(&colors);
                (paint.column, paint.line) = shown
                    .cursor
                    .filter(|_| !terminal.ended)
                    .map_or((-1, -1), |(column, line)| (column as i32, line as i32));
                paint.history = shown.history as i32;
                paint.offset = shown.offset as i32;
                app.global::<crate::State>().set_terminal_paint(paint);
                shown.lines
            }
            None => Vec::new(),
        };
        let (lines, drawn) = (&self.terminals.lines, &mut self.terminals.drawn);
        while lines.row_count() > shown.len() {
            lines.remove(lines.row_count() - 1);
        }
        drawn.truncate(shown.len());
        for (row, runs) in shown.into_iter().enumerate() {
            if row >= drawn.len() {
                lines.push(screen::line(runs.clone()));
                drawn.push(runs);
            } else if drawn[row] != runs {
                lines.set_row_data(row, screen::line(runs.clone()));
                drawn[row] = runs;
            }
        }
    }

    pub(super) fn terminal_lines(&self) -> ModelRc<crate::TerminalLine> {
        ModelRc::from(self.terminals.lines.clone())
    }
}
