//! Addons: what they have set up on the server, and the key for CurseForge.

use super::Shell;
use crate::{ProjectRow, SetupDraft, SetupRow, SetupState, ToastKind, WebProblem, work::Job};
use inkeeper_core::{
    secrets,
    setups::{
        curseforge::{self, Class, Project},
        minecraft::{self, From, Host, Minecraft, Order, State as Running},
        versions::{self, Kind},
    },
    web,
};
use slint::{ModelRc, SharedString, VecModel};
use std::rc::Rc;

/// The kinds of the dialog that are only a version of the game, by their place there. Before them come
/// TerraFirmaGreg and the modpacks of CurseForge.
const KINDS: [Option<Kind>; 7] = [
    None,
    None,
    Some(Kind::Vanilla),
    Some(Kind::Paper),
    Some(Kind::Fabric),
    Some(Kind::Forge),
    Some(Kind::NeoForge),
];
/// In gigabytes.
const MEMORY: [u32; 9] = [1, 2, 3, 4, 6, 8, 12, 16, 24];

#[derive(Default)]
pub struct Setups {
    host: Host,
    looking: bool,
    /// The folder that is being started or stopped.
    switching: Option<String>,
    /// Tell the answer to the last question from those to earlier ones.
    games: u32,
    search: u32,
}

fn list<T: Clone + 'static>(rows: Vec<T>) -> ModelRc<T> {
    ModelRc::from(Rc::new(VecModel::from(rows)))
}

fn problem(failure: &web::Failure) -> WebProblem {
    match failure {
        web::Failure::Refused => WebProblem::KeyRefused,
        web::Failure::NoAnswer(_) => WebProblem::Offline,
        _ => WebProblem::Other,
    }
}

fn loader_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Vanilla => "Vanilla",
        Kind::Paper => "Paper",
        Kind::Fabric => "Fabric",
        Kind::Forge => "Forge",
        Kind::NeoForge => "NeoForge",
    }
}

fn takes_mods(kind: Kind) -> bool {
    !matches!(kind, Kind::Vanilla | Kind::Paper)
}

impl Shell {
    pub fn look_at_setups(&mut self) {
        let Some(connection) = self.connection.clone().filter(|_| !self.setups.looking) else {
            return;
        };
        self.setups.looking = true;
        self.show_setups();
        self.link.ask(
            async move { minecraft::look(&connection).await },
            |shell, host| {
                shell.setups.looking = false;
                let problem = match host {
                    Ok(host) => {
                        shell.setups.host = host;
                        String::new()
                    }
                    Err(minecraft::Failure::Other(reason) | minecraft::Failure::Gone(reason)) => {
                        reason
                    }
                    Err(failure) => format!("{failure:?}"),
                };
                shell.state(|state| state.set_setups_problem(problem.into()));
                shell.show_setups();
            },
        );
    }

    pub(super) fn forget_setups(&mut self) {
        self.setups = Setups {
            games: self.setups.games,
            search: self.setups.search,
            ..Default::default()
        };
        self.state(|state| state.set_setups_problem("".into()));
        self.show_setups();
    }

    fn show_setups(&self) {
        let setups = &self.setups;
        let address = self.servers.get(self.current).map(|server| &server.host);
        let row = |one: &Minecraft| {
            let about = &one.about;
            let mut parts = vec![format!("Minecraft {}", about.game)];
            if about.kind != Kind::Vanilla {
                parts.push(format!("{} {}", loader_name(about.kind), about.loader));
            }
            if !about.pack.is_empty() {
                parts.insert(0, about.pack.clone());
            }
            let host = address.map_or("", |host| host.as_str());
            SetupRow {
                folder: (&one.folder).into(),
                name: (&about.name).into(),
                detail: parts.join(" · ").into(),
                // The usual port goes without saying.
                address: match about.port {
                    25565 => host.into(),
                    port => format!("{host}:{port}").into(),
                },
                state: if setups.switching.as_ref() == Some(&one.folder) {
                    SetupState::Busy
                } else {
                    match one.state {
                        Running::Off => SetupState::Off,
                        Running::Starting => SetupState::Starting,
                        Running::On => SetupState::On,
                    }
                },
                takes_mods: takes_mods(about.kind),
            }
        };
        let rows: Vec<_> = setups.host.servers.iter().map(row).collect();
        let choices = self.memory_choices();
        let choices = choices.iter().map(|size| format!("{size} GB").into());
        let choices: Vec<SharedString> = choices.collect();
        self.state(|state| {
            use slint::Model;
            // In place where that is possible: a new list would take away the button that has the focus.
            let old = state.get_setups();
            if old.row_count() == rows.len() && !rows.is_empty() {
                for (place, row) in rows.into_iter().enumerate() {
                    if old.row_data(place).as_ref() != Some(&row) {
                        old.set_row_data(place, row);
                    }
                }
            } else {
                state.set_setups(list(rows));
            }
            if !state
                .get_memory_choices()
                .iter()
                .eq(choices.iter().cloned())
            {
                state.set_memory_choices(list(choices));
            }
            state.set_setups_busy(setups.looking && setups.host.processor.is_empty());
        });
    }

    /// The system needs some memory for itself.
    fn memory_choices(&self) -> Vec<u32> {
        let most = match self.setups.host.memory {
            0 => u32::MAX,
            memory => memory.saturating_sub(700) / 1024,
        };
        let fits = |size: &u32| *size <= most.max(1);
        MEMORY.into_iter().filter(fits).collect()
    }

    pub fn memory_for(&mut self, kind: usize) -> i32 {
        let wanted = match KINDS.get(kind).copied().flatten() {
            None => 8,
            Some(Kind::Vanilla | Kind::Paper) => 3,
            Some(_) => 6,
        };
        let choices = self.memory_choices();
        let place = choices.iter().rposition(|size| *size <= wanted);
        place.unwrap_or(0) as i32
    }

    fn setup(&self, folder: &str) -> Option<&Minecraft> {
        let mut all = self.setups.host.servers.iter();
        all.find(|one| one.folder == folder)
    }

    pub fn switch_setup(&mut self, folder: &str, on: bool) {
        let (Some(one), Some(connection), None) = (
            self.setup(folder),
            self.connection.clone(),
            &self.setups.switching,
        ) else {
            return;
        };
        let folder = one.folder.clone();
        self.setups.switching = Some(folder.clone());
        self.show_setups();
        self.link.ask(
            async move { minecraft::switch(&connection, &folder, on).await },
            |shell, result| {
                shell.setups.switching = None;
                if let Err(failure) = result {
                    let reason = match failure {
                        minecraft::Failure::Other(reason) | minecraft::Failure::Gone(reason) => {
                            reason
                        }
                        failure => format!("{failure:?}"),
                    };
                    shell.toasts.show(ToastKind::SwitchFailed, reason);
                }
                shell.look_at_setups();
                shell.show_setups();
            },
        );
    }

    // A new one

    pub fn find_games(&mut self, kind: usize) {
        self.setups.games += 1;
        let number = self.setups.games;
        let kind = KINDS.get(kind).copied().flatten();
        self.state(|state| {
            state.set_games(ModelRc::default());
            state.set_games_busy(kind.is_some());
            state.set_games_problem(WebProblem::None);
        });
        let Some(kind) = kind else { return };
        self.link
            .ask_anyway(versions::games(kind), move |shell, games| {
                if shell.setups.games != number {
                    return;
                }
                shell.state(|state| {
                    state.set_games_busy(false);
                    match games {
                        Ok(games) => {
                            state.set_games(list(games.into_iter().map(Into::into).collect()));
                        }
                        Err(failure) => state.set_games_problem(problem(&failure)),
                    }
                });
            });
    }

    /// Modpacks, or mods for the setup in this folder.
    pub fn search_projects(&mut self, text: &str, folder: &str) {
        self.setups.search += 1;
        let number = self.setups.search;
        let key = secrets::load(secrets::CURSEFORGE);
        self.state(|state| {
            state.set_projects(ModelRc::default());
            state.set_projects_busy(key.is_some());
            state.set_projects_problem(match key {
                Some(_) => WebProblem::None,
                None => WebProblem::KeyMissing,
            });
        });
        let Some(key) = key else { return };
        let fits = self.setup(folder);
        let fits = fits.map(|one| (one.about.game.clone(), one.about.kind));
        let text = text.trim().to_owned();
        let search = async move {
            let class = if fits.is_some() {
                Class::Mod
            } else {
                Class::Modpack
            };
            let fits = fits.as_ref().map(|(game, kind)| (game.as_str(), *kind));
            curseforge::search(&key, class, &text, fits).await
        };
        self.link.ask_anyway(search, move |shell, found| {
            if shell.setups.search != number {
                return;
            }
            let row = |one: Project| ProjectRow {
                id: one.id as i32,
                name: one.name.into(),
                summary: one.summary.into(),
            };
            shell.state(|state| {
                state.set_projects_busy(false);
                match found {
                    Ok(found) => state.set_projects(list(found.into_iter().map(row).collect())),
                    Err(failure) => state.set_projects_problem(problem(&failure)),
                }
            });
        });
    }

    pub fn create_setup(&mut self, draft: SetupDraft) {
        let kind = KINDS.get(draft.kind as usize).copied().flatten();
        let from = match (kind, draft.kind) {
            (Some(kind), _) => From::Plain {
                kind,
                game: draft.game.into(),
            },
            (None, 0) => From::TerraFirmaGreg,
            (None, _) => From::Pack {
                project: draft.project as u32,
            },
        };
        let choices = self.memory_choices();
        let memory = choices.get(draft.memory as usize).copied().unwrap_or(4);
        self.start(Job::SetUp {
            order: Order {
                name: draft.name.into(),
                memory: memory * 1024,
                from,
            },
            key: secrets::load(secrets::CURSEFORGE),
        });
    }

    pub fn add_mod(&mut self, folder: &str, project: u32, name: String) {
        let to = self.setup(folder).cloned();
        if let (Some(to), Some(key)) = (to, secrets::load(secrets::CURSEFORGE)) {
            self.start(Job::AddMod {
                to: to.into(),
                project,
                name,
                key,
            });
        }
    }

    // The key

    pub(super) fn show_key(&self) {
        let has = secrets::load(secrets::CURSEFORGE).is_some();
        self.state(|state| state.set_has_key(has));
    }

    /// Stores the key once CurseForge has accepted it.
    pub fn save_key(&mut self, key: &str) {
        let key = key.trim().to_owned();
        if !curseforge::is_key(&key) {
            return self.state(|state| state.set_key_problem(WebProblem::KeyRefused));
        }
        self.state(|state| {
            state.set_key_busy(true);
            state.set_key_problem(WebProblem::None);
        });
        let check = async move {
            let checked = curseforge::check(&key).await;
            (checked, key)
        };
        self.link.ask_anyway(check, |shell, (checked, key)| {
            let problem = match checked {
                Ok(()) => match secrets::save(secrets::CURSEFORGE, &key) {
                    Ok(()) => WebProblem::None,
                    Err(error) => {
                        let reason = error.to_string();
                        shell.toasts.show(ToastKind::SettingsNotSaved, reason);
                        WebProblem::None
                    }
                },
                Err(failure) => problem(&failure),
            };
            shell.state(|state| {
                state.set_key_busy(false);
                state.set_key_problem(problem);
            });
            shell.show_key();
        });
    }

    pub fn forget_key(&mut self) {
        if let Err(error) = secrets::save(secrets::CURSEFORGE, "") {
            self.toasts
                .show(ToastKind::SettingsNotSaved, error.to_string());
        }
        self.state(|state| state.set_key_problem(WebProblem::None));
        self.show_key();
    }
}
