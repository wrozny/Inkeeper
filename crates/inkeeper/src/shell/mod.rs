//! What the window shows, and what happens when the user does something. Lives on the UI thread.

mod access;
mod arrange;
mod backups;
mod clipboard;
mod drops;
mod editor;
mod jobs;
mod leaving;
mod machine;
mod setups;
mod terminals;

pub use editor::find;
pub use setups::megabytes;

use crate::{
    AgentInfo, App, FileInfo, FileMove, FormProblem, Link as LinkState, PickedFile, Problem,
    ServerDraft, ServerRow, State, ToastKind, language,
    link::{Event, Link},
    toasts::Toasts,
    tree::{self, Tree, Wanted},
    with_shell,
    work::{self, Then, Work},
};
use editor::Next;
use inkeeper_core::{
    PublicKey, agents,
    connection::{Connection, Failure},
    extract::is_archive,
    files::{Files, Problem as FilesProblem},
    host_keys, key_files,
    servers::{self, Server, Servers},
    settings::{self, Settings},
};
use slint::{
    ComponentHandle, Global, Model, ModelRc, SharedString, Timer, TimerMode, VecModel, Weak,
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

/// Stored names of the themes, in the order in which the settings list them. The first one follows
/// Windows and also stands for a theme that only a newer Inkeeper knows.
const THEMES: [&str; 3] = ["", "light", "dark"];

pub struct Shell {
    app: Weak<App>,
    toasts: Toasts,
    settings: Settings,
    servers: Servers,
    /// Why the list of servers must not be written: it could not be read, so writing would lose it.
    servers_locked: Option<String>,
    /// The server on the screen, 0 while there is none.
    current: u32,
    link: Link,
    connection: Option<Arc<Connection>>,
    files: Option<Arc<Files>>,
    /// The answer of the server is on its way.
    files_opening: bool,
    /// Stays while a lost connection comes back.
    tree: Rc<Tree>,
    work: Work,
    /// Shows how far the work is.
    progress: Timer,
    editor: editor::Editor,
    leaving: leaving::Leaving,
    backups: backups::Backups,
    terminals: terminals::Terminals,
    /// What was dropped and waits for an answer.
    question: Option<drops::Question>,
    /// The file below what is being dragged. A folder opens when the pointer rests there.
    rest: drops::Rest,
    /// What was made on the server and is chosen once the tree has it.
    awaited: Option<Vec<u8>>,
    /// Files of the server to be pasted somewhere.
    copied: Vec<Vec<u8>>,
    setups: setups::Setups,
    look: Option<arrange::Look>,
    /// A program the user may want to install, and what for.
    install: Option<(String, Then)>,
    /// Kept in memory only, so that a lost connection comes back without asking again.
    passphrases: HashMap<u32, String>,
    /// The key the server has shown and the user has not confirmed yet.
    shown_key: Option<PublicKey>,
    /// Counts down to the next attempt.
    countdown: Timer,
}

impl Shell {
    pub fn new(app: &App) -> Self {
        let mut toasts = Toasts::new(app);
        let settings = match settings::load() {
            Ok(loaded) => {
                if let Some(aside) = loaded.set_aside {
                    toasts.show(ToastKind::SettingsSetAside, aside.display().to_string());
                }
                loaded.value
            }
            Err(error) => {
                toasts.show(ToastKind::SettingsLocked, error.to_string());
                Settings::default()
            }
        };
        let mut servers_locked = None;
        let servers = match servers::load() {
            Ok(loaded) => {
                if let Some(aside) = loaded.set_aside {
                    toasts.show(ToastKind::ServersSetAside, aside.display().to_string());
                }
                loaded.value
            }
            Err(error) => {
                toasts.show(ToastKind::ServersLocked, error.to_string());
                servers_locked = Some(error.to_string());
                Servers::default()
            }
        };
        let names = language::LANGUAGES.map(|(_, name)| SharedString::from(name));
        State::get(app).set_languages(ModelRc::from(names));
        let program = agents::program();
        State::get(app).set_agent_command(agents::command(&program).into());
        State::get(app).set_agent_entry(agents::entry(&program).into());
        let mut shell = Self {
            app: app.as_weak(),
            toasts,
            settings,
            servers,
            servers_locked,
            current: 0,
            link: Link::new(),
            connection: None,
            files: None,
            files_opening: false,
            tree: Rc::default(),
            work: Work::default(),
            progress: Timer::default(),
            editor: editor::Editor::default(),
            leaving: leaving::Leaving::default(),
            backups: backups::Backups::default(),
            terminals: terminals::Terminals::default(),
            question: None,
            rest: drops::Rest::default(),
            awaited: None,
            copied: Vec::new(),
            setups: setups::Setups::default(),
            look: None,
            install: None,
            passphrases: HashMap::new(),
            shown_key: None,
            countdown: Timer::default(),
        };
        shell.state(|state| {
            state.set_files(ModelRc::from(shell.tree.clone()));
            state.set_terminal_lines(shell.terminal_lines());
        });
        shell.show_settings();
        shell.show_sizes();
        shell.show_key();
        shell.show_servers();
        match shell.servers.current().map(|server| server.id) {
            Some(id) => shell.open_server(id),
            None => shell.edit_server(0),
        }
        shell
    }

    #[cfg(windows)]
    pub fn app(&self) -> Option<App> {
        self.app.upgrade()
    }

    fn state(&self, show: impl FnOnce(State<'_>)) {
        if let Some(app) = self.app.upgrade() {
            show(State::get(&app));
        }
    }

    // Settings

    pub fn choose_language(&mut self, place: usize) {
        self.settings.language = language::LANGUAGES[place].0.into();
        self.settings_changed();
    }

    pub fn choose_theme(&mut self, place: usize) {
        self.settings.theme = THEMES[place].into();
        self.settings_changed();
    }

    pub fn choose_asking(&mut self, asks: bool) {
        self.settings.drop_without_asking = !asks;
        self.settings_changed();
    }

    pub fn choose_system_files(&mut self, shown: bool) {
        self.settings.system_files = shown;
        self.settings_changed();
        self.tree.show_system(shown);
        self.show_files();
    }

    fn downloads_folder(&self) -> PathBuf {
        if self.settings.downloads.as_os_str().is_empty() {
            work::standard_folder()
        } else {
            self.settings.downloads.clone()
        }
    }

    pub fn pick_downloads(&mut self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let dialog = rfd::FileDialog::new()
            .set_parent(&app.window().window_handle())
            .set_directory(self.downloads_folder());
        // The dialog runs its own message loop, so it gets its own thread.
        std::thread::spawn(move || {
            let Some(folder) = dialog.pick_folder() else {
                return;
            };
            let _ = slint::invoke_from_event_loop(move || {
                with_shell(|shell| {
                    shell.settings.downloads = folder;
                    shell.settings_changed();
                })
            });
        });
    }

    fn settings_changed(&mut self) {
        self.show_settings();
        self.save_settings();
    }

    fn save_settings(&mut self) {
        match settings::save(&self.settings) {
            Ok(()) => self.toasts.clear(ToastKind::SettingsNotSaved),
            Err(error) => self
                .toasts
                .show(ToastKind::SettingsNotSaved, error.to_string()),
        }
    }

    /// The parts of the window as the user has pulled them.
    pub fn keep_sizes(&mut self, files_width: f32, terminal_height: f32) {
        self.settings.files_width = files_width;
        self.settings.terminal_height = terminal_height;
        self.save_settings();
    }

    fn show_sizes(&self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        if self.settings.files_width > 0. {
            app.set_files_width(self.settings.files_width);
        }
        if self.settings.terminal_height > 0. {
            app.set_terminal_height(self.settings.terminal_height);
        }
    }

    fn show_settings(&self) {
        let code = match self.settings.language.as_str() {
            "" => language::of_windows(),
            chosen => chosen,
        };
        // The language of a newer Inkeeper is unknown here, so there has to be one before it.
        language::apply(language::of_windows());
        language::apply(code);
        let language = language::LANGUAGES
            .iter()
            .position(|(known, _)| *known == code);
        let theme = THEMES
            .iter()
            .position(|theme| *theme == self.settings.theme);
        self.state(|state| {
            state.set_language(language.map_or(-1, |place| place as i32));
            state.set_theme(theme.unwrap_or(0) as i32);
            state.set_system_files(self.settings.system_files);
            state.set_asks_before_drop(!self.settings.drop_without_asking);
            state.set_downloads_folder(key_files::shown_path(&self.downloads_folder()).into());
        });
    }

    // Messages

    pub fn toast_action(&mut self, id: i32) {
        match self.toasts.dismiss(id) {
            Some(ToastKind::SettingsNotSaved) => self.save_settings(),
            Some(ToastKind::ServersNotSaved) => self.save_servers(),
            Some(ToastKind::Downloaded | ToastKind::DownloadedPartly) => {
                if let Some(path) = &self.work.finished
                    && let Err(error) = work::show_in_explorer(path)
                {
                    self.toasts
                        .show(ToastKind::DownloadFailed, error.to_string());
                }
            }
            Some(kind @ (ToastKind::OpenTooBig | ToastKind::OpenNoText)) => {
                self.download_refused(kind);
            }
            Some(kind) => self.try_again(kind),
            None => {}
        }
    }

    pub fn dismiss_toast(&mut self, id: i32) {
        self.toasts.dismiss(id);
    }

    // Servers

    pub fn open_server(&mut self, id: u32) {
        let same = id == self.current;
        if self.servers.get(id).is_none() || (same && self.connection.is_some()) {
            return;
        }
        if !same {
            if self.must_ask(Next::Server(id)) {
                return;
            }
            self.forget_text();
            self.forget_files();
        }
        self.current = id;
        if self.servers.last != id {
            self.servers.last = id;
            self.save_servers();
        }
        self.show_servers();
        self.connect();
    }

    pub fn edit_server(&mut self, id: u32) {
        let keys = key_files::suggestions();
        let draft = match self.servers.get(id) {
            Some(server) => ServerDraft {
                id: server.id as i32,
                // A name that is only the address is none the user has given.
                name: if server.name == server.host {
                    "".into()
                } else {
                    (&server.name).into()
                },
                host: (&server.host).into(),
                port: server.port.to_string().into(),
                user: (&server.user).into(),
                key: key_files::shown_path(&server.key).into(),
            },
            None => ServerDraft {
                id: 0,
                port: "22".into(),
                user: "ubuntu".into(),
                // With a single key there is nothing to choose.
                key: if let [key] = keys.as_slice() {
                    key_files::shown_path(key).into()
                } else {
                    "".into()
                },
                ..Default::default()
            },
        };
        let keys: Vec<SharedString> = keys
            .iter()
            .map(|key| key_files::shown_path(key).into())
            .collect();
        self.state(|state| {
            state.set_key_files(ModelRc::from(Rc::new(VecModel::from(keys))));
            state.set_form_problem(FormProblem::None);
            state.set_draft(draft);
        });
    }

    /// Lets the user choose the key file, starting beside the one in the form.
    pub fn pick_key(&mut self, typed: &str) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let mut dialog = rfd::FileDialog::new().set_parent(&app.window().window_handle());
        if let Some(folder) = key_files::folder_to_start(typed) {
            dialog = dialog.set_directory(folder);
        }
        // The dialog runs its own message loop, so it gets its own thread.
        std::thread::spawn(move || {
            let Some(file) = dialog.pick_file() else {
                return;
            };
            let _ =
                slint::invoke_from_event_loop(move || with_shell(|shell| shell.key_picked(&file)));
        });
    }

    fn key_picked(&mut self, file: &Path) {
        self.state(|state| {
            let count = state.get_picked_key().count + 1;
            state.set_picked_key(PickedFile {
                count,
                path: key_files::shown_path(file).into(),
            });
        });
    }

    /// Saves the form and connects. Reports the first thing that is wrong instead.
    pub fn save_server(&mut self, draft: ServerDraft) -> bool {
        let result = read_draft(&draft);
        self.state(|state| {
            state.set_form_problem(result.as_ref().err().copied().unwrap_or(FormProblem::None))
        });
        let Ok(server) = result else { return false };
        // Another key has another passphrase.
        let id = server.id;
        if self
            .servers
            .get(id)
            .is_some_and(|old| old.key != server.key)
        {
            self.passphrases.remove(&id);
        }
        let renamed_only = self.servers.get(id).is_some_and(|old| {
            (&old.host, old.port, &old.user, &old.key)
                == (&server.host, server.port, &server.user, &server.key)
        });
        let id = self.servers.put(server);
        self.servers.last = id;
        self.save_servers();
        if renamed_only && id == self.current && self.connection.is_some() {
            self.show_servers();
        } else {
            self.show_servers();
            // The text of the same server stays open.
            self.editor.given_up = id == self.current;
            self.open_changed(id);
        }
        true
    }

    /// Another address or user means other files, also when the server is the one on the screen.
    pub(super) fn open_changed(&mut self, id: u32) {
        if self.must_ask(Next::Changed(id)) {
            return;
        }
        if id != self.current {
            self.forget_text();
        }
        self.drop_connection();
        self.forget_files();
        self.open_server(id);
    }

    pub fn remove_server(&mut self, id: u32) {
        if id == self.current && self.must_ask(Next::RemoveServer(id)) {
            return;
        }
        self.servers.remove(id);
        self.passphrases.remove(&id);
        self.save_servers();
        if id == self.current {
            self.drop_connection();
            self.forget_text();
            self.forget_files();
            self.current = 0;
            match self.servers.current().map(|server| server.id) {
                // Not connected by itself: the user has just wanted to end something.
                Some(next) => {
                    self.current = next;
                    self.show_link(LinkState::Off, Problem::None, "");
                }
                None => self.edit_server(0),
            }
        }
        self.show_servers();
    }

    // Agents

    pub fn look_for_agents(&self) {
        let agents: Vec<AgentInfo> = (agents::present().into_iter())
            .map(|agent| AgentInfo {
                name: agent.name.into(),
                server: (self.servers.get(agent.server))
                    .map(|server| row(server).name)
                    .unwrap_or_default(),
            })
            .collect();
        self.state(|state| {
            state.set_agent_program_missing(!agents::program().is_file());
            if !state.get_agents().iter().eq(agents.iter().cloned()) {
                state.set_agents(ModelRc::from(Rc::new(VecModel::from(agents))));
            }
        });
    }

    fn save_servers(&mut self) {
        let result = match &self.servers_locked {
            Some(reason) => Err(reason.clone()),
            None => servers::save(&self.servers).map_err(|error| error.to_string()),
        };
        match result {
            Ok(()) => self.toasts.clear(ToastKind::ServersNotSaved),
            Err(error) => self.toasts.show(ToastKind::ServersNotSaved, error),
        }
    }

    fn show_servers(&self) {
        let rows: Vec<ServerRow> = self.servers.servers.iter().map(row).collect();
        let current = self.servers.get(self.current).map(row).unwrap_or_default();
        self.state(|state| {
            state.set_servers(ModelRc::from(Rc::new(VecModel::from(rows))));
            state.set_server(current);
        });
    }

    // Connection

    pub fn connect(&mut self) {
        self.link.settled();
        self.show_link(LinkState::Connecting, Problem::None, "");
        self.attempt();
    }

    pub fn disconnect(&mut self) {
        if self.must_ask(Next::Disconnect) {
            return;
        }
        self.forget_text();
        self.close();
    }

    /// Says goodbye to the server, at the latest when the program ends.
    pub fn close(&mut self) {
        self.drop_connection();
        self.forget_files();
        self.show_link(LinkState::Off, Problem::None, "");
    }

    pub fn use_passphrase(&mut self, passphrase: String) {
        self.passphrases.insert(self.current, passphrase);
        self.connect();
    }

    pub fn trust_server(&mut self) {
        let (Some(server), Some(key)) = (self.servers.get(self.current), self.shown_key.take())
        else {
            return;
        };
        match host_keys::trust(&server.host, server.port, &key) {
            Ok(()) => self.connect(),
            Err(error) => self.show_link(LinkState::Stopped, Problem::Other, &error.to_string()),
        }
    }

    fn attempt(&mut self) {
        self.drop_connection();
        if let Some(server) = self.servers.get(self.current) {
            self.link
                .connect(server.clone(), self.passphrases.get(&server.id).cloned());
        }
    }

    fn drop_connection(&mut self) {
        self.countdown.stop();
        self.link.stop();
        self.shown_key = None;
        self.files = None;
        self.files_opening = false;
        self.pause_work();
        self.save_lost();
        self.terminals_lost();
        if let Some(connection) = self.connection.take() {
            self.link.close(connection);
        }
    }

    /// Whether an answer still belongs to the connection there is.
    pub fn is_attempt(&self, attempt: u64) -> bool {
        self.link.is_current(attempt)
    }

    pub fn link_event(&mut self, attempt: u64, event: Event) {
        if !self.link.is_current(attempt) {
            return;
        }
        match event {
            Event::Connected(connection) => {
                self.connection = Some(connection);
                self.link.settled();
                self.show_link(LinkState::Connected, Problem::None, "");
                self.open_files();
                self.next_job();
            }
            Event::Lost => {
                self.pause_work();
                self.save_lost();
                self.terminals_lost();
                self.connection = None;
                self.files = None;
                self.files_opening = false;
                self.wait(Problem::Lost, "");
            }
            Event::Failed(failure) => self.failed(failure),
            Event::Worked(number, outcome) => self.worked(number, outcome),
            Event::Opened(path, result) => self.file_opened(path, result),
            Event::Saved(result) => self.file_saved(result),
            Event::Changed(changed) => self.changed(changed),
            Event::Looked(path, result) => self.looked(path, result),
            Event::Files(result) => self.files_opened(result),
            Event::Listed(id, asked, result) => {
                if let Err(FilesProblem::Gone(_)) = result {
                    self.files = None;
                }
                self.tree.listed(id, asked, result);
                self.show_awaited();
                self.show_files();
            }
        }
    }

    // Files

    fn open_files(&mut self) {
        if let (Some(connection), false) = (&self.connection, self.files_opening) {
            self.files_opening = true;
            self.link.open_files(connection.clone());
        }
        self.state(|state| state.set_files_problem("".into()));
        self.show_files();
    }

    fn files_opened(&mut self, result: Result<(Arc<Files>, Vec<u8>), FilesProblem>) {
        self.files_opening = false;
        match result {
            Ok((files, home)) => {
                self.files = Some(files);
                if self.tree.is_empty() {
                    self.tree.start(home);
                    self.tree.show_system(self.settings.system_files);
                }
                self.refresh_files();
            }
            Err(problem) => {
                let reason = match problem {
                    FilesProblem::Other(reason) | FilesProblem::Gone(reason) => reason,
                    problem => format!("{problem:?}"),
                };
                self.state(|state| state.set_files_problem(reason.into()));
                self.show_files();
            }
        }
    }

    /// Reads every open folder again. Without a connection that happens once it is back.
    pub fn refresh_files(&mut self) {
        if self.files.is_none() {
            return self.open_files();
        }
        for wanted in self.tree.refresh() {
            self.list(wanted);
        }
        self.show_files();
    }

    fn list(&mut self, wanted: Wanted) {
        match &self.files {
            Some(files) => self.link.list(files.clone(), wanted),
            None => self.open_files(),
        }
    }

    pub fn toggle_folder(&mut self, id: u32) {
        if let Some(wanted) = self.tree.toggle(id) {
            self.list(wanted);
        }
        self.show_files();
    }

    pub fn select_file(&mut self, id: u32) -> i32 {
        let row = self.tree.select(id);
        self.show_files();
        row
    }

    pub fn select_row(&mut self) -> i32 {
        self.tree.selected_row()
    }

    /// Chooses a file in addition to others: all up to it, or only this one.
    pub fn select_more(&mut self, id: u32, range: bool) -> i32 {
        let row = if range {
            self.tree.select_to(id)
        } else {
            self.tree.select_also(id)
        };
        self.show_files();
        row
    }

    /// Returns the row that has to be in sight. `more` keeps what was chosen before.
    pub fn move_in_files(&mut self, key: FileMove, page: usize, more: bool) -> i32 {
        let Some((id, toggles)) = self.tree.target(key, page) else {
            return -1;
        };
        if more && !toggles {
            return self.select_more(id, true);
        }
        if toggles {
            self.toggle_folder(id);
        }
        self.select_file(id)
    }

    pub fn search_files(&mut self, text: &str) -> i32 {
        match self.tree.search(text) {
            Some(id) => self.select_file(id),
            None => -1,
        }
    }

    fn forget_files(&mut self) {
        self.work.clear();
        self.show_work();
        self.stop_looking();
        self.question = None;
        self.awaited = None;
        self.forget_copied();
        self.install = None;
        self.close_terminals();
        self.forget_setups();
        self.tree.clear();
        self.state(|state| state.set_files_problem("".into()));
        self.show_files();
    }

    fn show_files(&self) {
        let file = self.tree.selected().map(|about| {
            let entry = about.entry;
            let modified = entry.modified.and_then(|seconds| {
                let time = jiff::Timestamp::from_second(seconds.into()).ok()?;
                let time = time.to_zoned_datetime(jiff::tz::TimeZone::system());
                Some(time.strftime("%Y-%m-%d %H:%M").to_string())
            });
            FileInfo {
                id: about.id as i32,
                name: tree::readable(&entry.name).into(),
                path: about.path.into(),
                size: if entry.folder {
                    "".into()
                } else {
                    tree::size(entry.size).into()
                },
                modified: modified.unwrap_or_default().into(),
                can_edit: tree::can_edit(&entry),
                archive: !entry.folder && !entry.special && is_archive(&entry.name),
                // Those of a chosen folder go with it, but only what the user sees is counted.
                count: self.tree.targets(about.id).len() as i32,
            }
        });
        let connected = self.connection.is_some();
        self.state(|state| {
            state.set_has_files(connected || !self.tree.is_empty());
            state.set_files_busy(connected && (self.files_opening || self.tree.busy()));
            state.set_file(file.unwrap_or_default());
        });
    }

    fn failed(&mut self, failure: Failure) {
        let Some(server) = self.servers.get(self.current).cloned() else {
            return;
        };
        let may_pass = failure.may_pass();
        let port = server.port.to_string();
        let key_file = key_files::shown_path(&server.key);
        let (problem, detail) = match failure {
            Failure::KeyFileMissing => (Problem::KeyFileMissing, key_file),
            Failure::KeyFileUnusable(reason) => {
                (Problem::KeyFileUnusable, format!("{key_file}\n{reason}"))
            }
            Failure::PassphraseNeeded => (Problem::PassphraseNeeded, String::new()),
            Failure::PassphraseWrong => {
                self.passphrases.remove(&server.id);
                (Problem::PassphraseWrong, String::new())
            }
            Failure::HostNotFound => (Problem::HostNotFound, String::new()),
            Failure::NoAnswer => (Problem::NoAnswer, port),
            Failure::Refused => (Problem::Refused, port),
            Failure::HostKeyUnknown(key) => {
                let shown = host_keys::fingerprint(&key);
                self.shown_key = Some(*key);
                (Problem::HostKeyUnknown, shown)
            }
            Failure::HostKeyChanged(key) => {
                let shown = host_keys::fingerprint(&key);
                self.shown_key = Some(*key);
                (Problem::HostKeyChanged, shown)
            }
            Failure::LoginRejected => (Problem::LoginRejected, server.user),
            Failure::Other(reason) => (Problem::Other, reason),
        };
        if may_pass {
            self.wait(problem, &detail);
        } else {
            self.show_link(LinkState::Stopped, problem, &detail);
        }
    }

    /// Shows a problem that may pass by itself and tries again in a while.
    fn wait(&mut self, problem: Problem, detail: &str) {
        let seconds = self.link.pause();
        self.state(|state| state.set_retry_in(seconds as i32));
        self.show_link(LinkState::Waiting, problem, detail);
        self.countdown
            .start(TimerMode::Repeated, Duration::from_secs(1), || {
                with_shell(Self::tick)
            });
    }

    fn tick(&mut self) {
        let mut left = 0;
        self.state(|state| {
            left = state.get_retry_in() - 1;
            state.set_retry_in(left);
        });
        if left <= 0 {
            // The problem stays on the screen until it is clear whether it is over.
            self.state(|state| state.set_link(LinkState::Connecting));
            self.attempt();
        }
    }

    fn show_link(&self, link: LinkState, problem: Problem, detail: &str) {
        self.state(|state| {
            state.set_problem(problem);
            state.set_problem_detail(detail.into());
            state.set_link(link);
        });
    }
}

fn row(server: &Server) -> ServerRow {
    let port = if server.port == 22 {
        String::new()
    } else {
        format!(":{}", server.port)
    };
    ServerRow {
        id: server.id as i32,
        name: (&server.name).into(),
        address: format!("{}@{}{port}", server.user, server.host).into(),
        agents: server.agents as i32,
        folders: access::rows(server),
    }
}

fn read_draft(draft: &ServerDraft) -> Result<Server, FormProblem> {
    // Many copy the address together with the user.
    let (user, host) = match draft.host.trim().rsplit_once('@') {
        Some((user, host)) => (user.trim_start_matches("ssh ").trim(), host.trim()),
        None => (draft.user.trim(), draft.host.trim()),
    };
    if host.is_empty() {
        return Err(FormProblem::HostMissing);
    }
    let port = draft
        .port
        .trim()
        .parse()
        .ok()
        .filter(|port| *port != 0)
        .ok_or(FormProblem::PortInvalid)?;
    if user.is_empty() {
        return Err(FormProblem::UserMissing);
    }
    if draft.key.trim().is_empty() {
        return Err(FormProblem::KeyMissing);
    }
    let key = key_files::typed_path(&draft.key);
    if key.is_dir() {
        return Err(FormProblem::KeyIsFolder);
    }
    if !key.is_file() {
        return Err(FormProblem::KeyNotFound);
    }
    let name = match draft.name.trim() {
        "" => host,
        name => name,
    };
    Ok(Server {
        id: draft.id as u32,
        name: name.into(),
        host: host.into(),
        port,
        user: user.into(),
        key,
        ..Default::default()
    })
}
