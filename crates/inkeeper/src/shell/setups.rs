//! Services on the server, and the key for CurseForge.

use super::{
    Shell,
    machine::{Reached, Task},
};
use crate::{
    ModRow, OptionsState, ProjectRow, SetupDraft, SetupOptions, SetupRow, SetupState, ToastKind,
    VersionRow, WebProblem, work::Job,
};
use inkeeper_core::{
    secrets,
    setups::{
        curseforge::{self, Class, Project},
        minecraft::{self, About, From, Host, Minecraft, Mod, Order, State as Running},
        options::{self, Options},
        update,
        versions::{self, Kind, Version},
        website::{self, Sites},
    },
    upload::Taken,
    web,
};
use slint::{ModelRc, SharedString, VecModel};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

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
/// What the system of the server needs for itself, in megabytes.
const FOR_SYSTEM: u32 = 700;

/// How long an answer about newer versions is good for.
const FRESH: Duration = Duration::from_secs(60 * 60);

/// What is known about a newer version of a modpack.
struct Newer {
    /// The version that was there when it was asked.
    than: String,
    asked: Instant,
    version: Option<String>,
}

#[derive(Default)]
pub struct Setups {
    pub(super) host: Host,
    pub(super) sites: Sites,
    looking: bool,
    /// Something has changed since that look began, so its answer is not worth anything.
    outdated: bool,
    /// The folders of those that are being started, stopped or deleted.
    pub(super) switching: HashSet<String>,
    /// What waits for the password of the server, or is being done.
    pub(super) task: Option<Task>,
    pub(super) busy: bool,
    /// By folder.
    pub(super) reached: HashMap<String, Reached>,
    /// By folder.
    newer: HashMap<String, Newer>,
    /// Those of the setup that is on the screen, and what the user looks for among them.
    mods: Vec<Mod>,
    mods_of: String,
    wanted: String,

    /// Tell the answer to the last question from those to earlier ones.
    games: u32,
    search: u32,
    options: u32,
    question: u32,
    /// Those that are offered at the moment.
    versions: Vec<Version>,
}

pub(super) fn list<T: Clone + 'static>(rows: Vec<T>) -> ModelRc<T> {
    ModelRc::from(Rc::new(VecModel::from(rows)))
}

/// Memory as the user types it, in gigabytes.
fn gigabytes(megabytes: u32) -> String {
    let shown = format!("{:.3}", f64::from(megabytes) / 1024.);
    shown.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// The other way round, 0 when it is no number. Many type a comma.
pub fn megabytes(gigabytes: &str) -> u32 {
    let number = gigabytes.trim().replace(',', ".").parse::<f64>();
    let number = number.ok().filter(|number| number.is_finite());
    // Too much for the number just stays the most it can be.
    number.map_or(0, |number| (number * 1024.).round() as u32)
}

pub(super) fn reason(failure: minecraft::Failure) -> String {
    match failure {
        minecraft::Failure::Other(reason) | minecraft::Failure::Gone(reason) => reason,
        failure => format!("{failure:?}"),
    }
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
    /// After a change. What a look that began before it finds must not bring back the old state.
    pub(super) fn look_again_at_setups(&mut self) {
        self.setups.outdated = self.setups.looking;
        self.look_at_setups();
    }

    pub fn look_at_setups(&mut self) {
        let Some(connection) = self.connection.clone().filter(|_| !self.setups.looking) else {
            return;
        };
        self.setups.looking = true;
        self.show_setups();
        self.link.ask(
            async move {
                let host = minecraft::look(&connection).await;
                (host, website::look(&connection).await)
            },
            |shell, (host, sites)| {
                shell.setups.looking = false;
                if std::mem::take(&mut shell.setups.outdated) {
                    return shell.look_at_setups();
                }
                let problem = match host {
                    Ok(host) => {
                        shell.setups.host = host;
                        String::new()
                    }
                    Err(failure) => reason(failure),
                };
                shell.state(|state| state.set_setups_problem(problem.into()));
                // One that cannot look for sites still shows the others.
                if let Ok(sites) = sites {
                    shell.setups.sites = sites;
                }
                shell.look_for_newer();
                shell.check_reach();
                shell.show_setups();
            },
        );
    }

    /// Whether the makers of the modpacks have newer versions. When nobody answers, it is asked again
    /// later: it is an offer, not something the user waits for.
    fn look_for_newer(&mut self) {
        let mut key = None;
        for one in &self.setups.host.servers {
            let (folder, about) = (one.folder.clone(), one.about.clone());
            let known = self.setups.newer.get(&folder);
            let is_known =
                |known: &Newer| known.than == about.pack && known.asked.elapsed() < FRESH;
            if about.pack.is_empty() || known.is_some_and(is_known) {
                continue;
            }
            self.setups.newer.insert(
                folder.clone(),
                Newer {
                    than: about.pack.clone(),
                    asked: Instant::now(),
                    version: None,
                },
            );
            let key = key.get_or_insert_with(|| secrets::load(secrets::CURSEFORGE));
            let key = key.clone();
            let than = about.pack.clone();
            self.link.ask_anyway(
                async move { update::newer(&about, key.as_deref()).await },
                move |shell, version| {
                    let known = shell.setups.newer.get_mut(&folder);
                    if let (Some(known), Ok(version)) = (known, version)
                        && known.than == than
                    {
                        known.version = version;
                        shell.show_setups();
                    }
                },
            );
        }
    }

    pub(super) fn forget_setups(&mut self) {
        self.setups = Setups {
            games: self.setups.games,
            search: self.setups.search,
            options: self.setups.options + 1,
            question: self.setups.question + 1,
            ..Default::default()
        };
        self.state(|state| state.set_setups_problem("".into()));
        self.forget_task();
        self.look_at_backups("");
        self.show_setups();
    }

    pub(super) fn show_setups(&self) {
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
            let mut row = SetupRow {
                folder: (&one.folder).into(),
                name: (&about.name).into(),
                detail: parts.join(" · ").into(),
                // The usual port goes without saying.
                address: match about.port {
                    25565 => host.into(),
                    port => format!("{host}:{port}").into(),
                },
                newer: (setups.newer.get(&one.folder))
                    .filter(|newer| newer.than == about.pack)
                    .and_then(|newer| newer.version.as_deref())
                    .unwrap_or_default()
                    .into(),
                pack: (&about.pack).into(),
                state: if setups.switching.contains(&one.folder) || self.work.is_about(&one.folder)
                {
                    SetupState::Busy
                } else {
                    match one.state {
                        Running::Off => SetupState::Off,
                        Running::Starting => SetupState::Starting,
                        Running::On => SetupState::On,
                    }
                },
                takes_mods: takes_mods(about.kind),
                has_versions: update::has_versions(about),
                copies: about.copies as i32,
                ..Default::default()
            };
            self.add_machine(&mut row);
            row
        };
        let mut rows: Vec<_> = setups.host.servers.iter().map(row).collect();
        let host = address.map_or("", |host| host.as_str());
        let sites = setups.sites.sites.iter();
        rows.extend(sites.map(|site| self.site_row(site, host)));
        let memory = setups.host.memory;
        self.state(|state| {
            use slint::Model;
            state.set_left_backups(setups.host.left_copies as i32);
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
            state.set_server_memory(match memory {
                0 => SharedString::default(),
                memory => gigabytes((memory + 256) / 512 * 512).into(),
            });
            state.set_free_memory(memory.saturating_sub(FOR_SYSTEM) as i32);
            state.set_setups_busy(setups.looking && setups.host.processor.is_empty());
        });
    }

    /// What suits a kind, as far as the server has it. The user may take any other.
    pub fn memory_for(&mut self, kind: usize) -> String {
        let wanted = match KINDS.get(kind).copied().flatten() {
            None => 8,
            Some(Kind::Vanilla | Kind::Paper) => 3,
            Some(_) => 6,
        };
        let most = match self.setups.host.memory {
            0 => u32::MAX,
            memory => memory.saturating_sub(FOR_SYSTEM) / 1024,
        };
        wanted.min(most).max(1).to_string()
    }

    pub(super) fn setup(&self, folder: &str) -> Option<&Minecraft> {
        let mut all = self.setups.host.servers.iter();
        all.find(|one| one.folder == folder)
    }

    /// Known at once, not only after the next look.
    pub(super) fn setup_changed(&mut self, folder: &str, about: About) {
        let mut all = self.setups.host.servers.iter_mut();
        if let Some(one) = all.find(|one| one.folder == folder) {
            one.about = about;
        }
        self.show_setups();
    }

    pub fn switch_setup(&mut self, folder: &str, on: bool) {
        if self.site(folder).is_some() {
            self.switch_site(folder, on);
        } else if self.setup(folder).is_some() && !self.setups.switching.contains(folder) {
            let steps = if on { &[true][..] } else { &[false] };
            self.switch_steps(folder.to_owned(), steps);
        }
    }

    /// Starts it once it is off for sure: somebody may have been about to stop it.
    pub(super) fn restart_setup(&mut self, folder: String) {
        self.switch_steps(folder, &[false, true]);
    }

    fn switch_steps(&mut self, folder: String, steps: &'static [bool]) {
        let Some(connection) = self.connection.clone() else {
            return;
        };
        self.setups.switching.insert(folder.clone());
        self.show_setups();
        let switch = async move {
            let mut result = Ok(());
            for on in steps {
                if result.is_ok() {
                    result = minecraft::switch(&connection, &folder, *on).await;
                }
            }
            (folder, result)
        };
        self.link.ask(switch, |shell, (folder, result)| {
            shell.setups.switching.remove(&folder);
            if let Err(failure) = result {
                shell.toasts.show(ToastKind::SwitchFailed, reason(failure));
            }
            shell.look_again_at_setups();
            shell.show_setups();
        });
    }

    pub fn update_setup(&mut self, folder: &str, version: i32) {
        let version = self.version(version);
        if let Some(to) = self.setup(folder).cloned()
            && !self.work.is_about(folder)
        {
            self.start(Job::Update {
                to: to.into(),
                version,
                key: secrets::load(secrets::CURSEFORGE),
            });
            self.show_setups();
        }
    }

    // Its options

    pub fn look_at_options(&mut self, folder: &str) {
        self.setups.options += 1;
        let number = self.setups.options;
        self.state(|state| {
            state.set_options_state(OptionsState::Loading);
            state.set_options_taken("".into());
            state.set_options_problem("".into());
        });
        let Some(connection) = self.connection.clone() else {
            return;
        };
        let folder = folder.to_owned();
        let read = async move { options::read(&connection, &folder).await };
        self.link.ask(read, move |shell, found| {
            if shell.setups.options != number {
                return;
            }
            match found {
                Ok(found) => shell.show_options(&found),
                Err(failure) => shell.state(|state| {
                    state.set_options_problem(reason(failure).into());
                }),
            }
        });
    }

    fn show_options(&mut self, found: &Options) {
        let row = SetupOptions {
            memory: found.memory.map(gigabytes).unwrap_or_default().into(),
            port: found.port.to_string().into(),
            players: found.players.to_string().into(),
            message: (&found.message).into(),
            difficulty: found.difficulty as i32,
            distance: found.distance.to_string().into(),
            whitelist: found.whitelist,
        };
        self.state(|state| {
            state.set_options(row);
            state.set_options_state(OptionsState::Ready);
        });
    }

    /// Saves them, and starts the server again if it should follow them at once.
    pub fn save_options(&mut self, folder: &str, row: &SetupOptions, restart: bool) {
        let Some(connection) = self.connection.clone() else {
            return;
        };
        let (Ok(port), Ok(players), Ok(distance)) =
            (row.port.parse(), row.players.parse(), row.distance.parse())
        else {
            return;
        };
        let new = Options {
            memory: Some(megabytes(&row.memory)).filter(|memory| *memory > 0),
            port,
            players,
            message: (&row.message).into(),
            difficulty: row.difficulty as usize,
            distance,
            whitelist: row.whitelist,
        };
        self.setups.options += 1;
        let number = self.setups.options;
        self.state(|state| {
            state.set_options_state(OptionsState::Saving);
            state.set_options_problem("".into());
        });
        let folder = folder.to_owned();
        let save = async move {
            let result = options::write(&connection, &folder, &new).await;
            (folder, port, result)
        };
        self.link.ask(save, move |shell, (folder, port, result)| {
            let is_shown = shell.setups.options == number;
            match result {
                Ok(()) => {
                    if is_shown {
                        shell.state(|state| state.set_options_state(OptionsState::Saved));
                    }
                    if restart {
                        shell.restart_setup(folder);
                    }
                    // Its address may be another one now.
                    shell.look_again_at_setups();
                }
                Err(minecraft::Failure::PortTaken) if is_shown => shell.state(|state| {
                    state.set_options_state(OptionsState::Ready);
                    state.set_options_taken(port.to_string().into());
                }),
                Err(failure) if is_shown => shell.state(|state| {
                    state.set_options_state(OptionsState::Ready);
                    state.set_options_problem(reason(failure).into());
                }),
                Err(failure) => shell.toasts.show(ToastKind::SwitchFailed, reason(failure)),
            }
        });
    }

    // Its mods

    /// Lets the user choose mods on this computer. One with the same name is replaced, because that is
    /// how somebody tries a mod they are working on.
    pub fn pick_mods(&mut self, folder: &str) {
        let folder = format!("{folder}/mods").into_bytes();
        let dialog = rfd::FileDialog::new().add_filter("*.jar", &["jar"]);
        self.pick(dialog, false, move |shell, mut picked: Vec<PathBuf>| {
            let is_mod = |end: &std::ffi::OsStr| end.eq_ignore_ascii_case("jar");
            picked.retain(|path| path.extension().is_some_and(is_mod));
            shell.upload_into(&folder, picked, Taken::Replace);
        });
    }

    /// Something has come into this folder.
    pub(super) fn uploaded_to(&mut self, folder: &[u8]) {
        let of = self.setups.mods_of.clone();
        if !of.is_empty() && folder == format!("{of}/mods").as_bytes() {
            self.read_mods(of);
        }
    }

    /// Shows what is in the folder of the mods. An empty folder forgets them.
    pub fn look_at_mods(&mut self, folder: &str) {
        self.setups.mods.clear();
        self.setups.wanted.clear();
        folder.clone_into(&mut self.setups.mods_of);
        self.state(|state| {
            state.set_mods_busy(!folder.is_empty());
            state.set_mods_problem("".into());
        });
        self.show_mods();
        self.read_mods(folder.to_owned());
    }

    fn read_mods(&mut self, folder: String) {
        let Some(connection) = self.connection.clone().filter(|_| !folder.is_empty()) else {
            return;
        };
        self.link.ask(
            async move { minecraft::mods(&connection, &folder).await },
            |shell, mods| {
                let problem = match mods {
                    Ok(mods) => {
                        shell.setups.mods = mods;
                        String::new()
                    }
                    Err(failure) => reason(failure),
                };
                shell.state(|state| {
                    state.set_mods_busy(false);
                    state.set_mods_problem(problem.into());
                });
                shell.show_mods();
            },
        );
    }

    pub fn find_mods(&mut self, text: &str) {
        self.setups.wanted = text.trim().to_lowercase();
        self.show_mods();
    }

    fn show_mods(&self) {
        let fits = |one: &&Mod| one.file.to_lowercase().contains(&self.setups.wanted);
        let row = |one: &Mod| ModRow {
            file: (&one.file).into(),
            removed: one.removed,
        };
        let rows: Vec<_> = self.setups.mods.iter().filter(fits).map(row).collect();
        self.state(|state| {
            use slint::Model;
            // In place, so that the list stays where it is and the button keeps the focus.
            let old = state.get_mods();
            if old.row_count() == rows.len() && !rows.is_empty() {
                for (place, row) in rows.into_iter().enumerate() {
                    if old.row_data(place).as_ref() != Some(&row) {
                        old.set_row_data(place, row);
                    }
                }
            } else {
                state.set_mods(list(rows));
            }
        });
    }

    /// Takes a mod out, or puts it back.
    pub fn switch_mod(&mut self, folder: &str, file: &str, on: bool) {
        let Some(connection) = self.connection.clone() else {
            return;
        };
        let (folder, file) = (folder.to_owned(), file.to_owned());
        self.link.ask(
            async move {
                let result = minecraft::switch_mod(&connection, &folder, &file, on).await;
                (folder, result)
            },
            |shell, (folder, result)| {
                if let Err(failure) = result {
                    shell.toasts.show(ToastKind::SwitchFailed, reason(failure));
                }
                shell.read_mods(folder);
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

    fn version(&self, place: i32) -> Option<String> {
        let version = self.setups.versions.get(usize::try_from(place).ok()?)?;
        Some(version.id.clone())
    }

    /// The versions of a project of CurseForge, of the modpack in this folder or, without either, of
    /// TerraFirmaGreg. With both they are those of a mod that fit to what is in the folder.
    pub fn find_versions(&mut self, project: u32, folder: &str) {
        self.setups.question += 1;
        let number = self.setups.question;
        self.setups.versions.clear();
        self.state(|state| {
            state.set_versions(ModelRc::default());
            state.set_versions_busy(true);
            state.set_versions_problem(WebProblem::None);
            state.set_version(0);
            state.set_version_installed(-1);
        });
        let about = self.setup(folder).map(|one| one.about.clone());
        let key = secrets::load(secrets::CURSEFORGE);
        let find = async move {
            let key = key.as_deref();
            let needed = || key.ok_or(web::Failure::Refused);
            match (project, about) {
                (0, Some(about)) => update::versions(&about, key).await,
                (0, None) => Ok((versions::versions_of_greg().await?, None)),
                (id, about) => {
                    let game = about.as_ref().map(|about| about.game.as_str());
                    let kind = about.as_ref().map(|about| about.kind);
                    let all = curseforge::versions(needed()?, id, game, kind).await?;
                    Ok((all, None))
                }
            }
        };
        self.link.ask_anyway(find, move |shell, found| {
            if shell.setups.question != number {
                return;
            }
            let (all, installed) = match found {
                Ok(found) => found,
                Err(failure) => {
                    return shell.state(|state| {
                        state.set_versions_busy(false);
                        state.set_versions_problem(problem(&failure));
                    });
                }
            };
            let row = |one: &Version| VersionRow {
                name: (&one.name).into(),
                finished: one.finished,
            };
            let names = all.iter().map(|one| (&one.name).into()).collect();
            shell.state(|state| {
                state.set_versions_busy(false);
                state.set_version(versions::best(&all) as i32);
                state.set_version_installed(installed.map_or(-1, |place| place as i32));
                state.set_version_names(list(names));
                state.set_versions(list(all.iter().map(row).collect()));
            });
            shell.setups.versions = all;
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
            (None, 0) => From::TerraFirmaGreg {
                version: self.version(draft.version),
            },
            (None, _) => From::Pack {
                project: draft.project as u32,
                file: self.version(draft.version).and_then(|id| id.parse().ok()),
            },
        };
        self.start(Job::SetUp {
            order: Order {
                name: draft.name.into(),
                memory: megabytes(&draft.memory),
                from,
            },
            key: secrets::load(secrets::CURSEFORGE),
        });
    }

    pub fn add_mod(&mut self, folder: &str, project: u32, version: i32, name: String) {
        let file = self.version(version).and_then(|id| id.parse().ok());
        let to = self.setup(folder).cloned();
        if let (Some(to), Some(key)) = (to, secrets::load(secrets::CURSEFORGE)) {
            self.start(Job::AddMod {
                to: to.into(),
                project,
                file,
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

#[cfg(test)]
mod tests {
    use super::{gigabytes, megabytes};

    #[test]
    fn memory_as_it_is_typed() {
        for (typed, size) in [("20", 20480), (" 6,5 ", 6656), ("0.5", 512)] {
            assert_eq!(megabytes(typed), size, "{typed}");
        }
        for wrong in ["", "much", "-3", "nan", "inf"] {
            assert_eq!(megabytes(wrong), 0, "{wrong}");
        }
        // Whatever somebody has written into the script stays the same.
        for size in [1, 512, 6500, 10240, 24_000_001] {
            assert_eq!(megabytes(&gigabytes(size)), size);
        }
        assert_eq!(
            (gigabytes(10240), gigabytes(6656)),
            ("10".into(), "6.5".into())
        );
    }
}
