//! What a service needs from the machine: an administrator, the start with it, open ports. Also the
//! websites, which cannot do without them.

use super::Shell;
use crate::{AdminInfo, AdminState, Reach, SetupRow, SetupState, SiteDraft, ToastKind};
use inkeeper_core::{
    admin,
    connection::Connection,
    setups::{
        machine::{self, Opened},
        minecraft::{self, State as Running},
        website::{self, About, Site},
    },
};
use std::time::{Duration, Instant};

/// How long the answer whether others get through is good for.
const FRESH: Duration = Duration::from_secs(60);

/// What the user has agreed to and what may ask for the password of the server.
#[derive(Clone)]
pub enum Task {
    Boot {
        folder: String,
        on: bool,
        running: bool,
    },
    Open {
        folder: String,
        ports: Vec<u16>,
        /// Were opened from here, and no service uses them any more.
        close: Vec<u16>,
    },
    Put {
        folder: String,
        about: About,
    },
    /// Takes back what was changed on the machine for a service, and then deletes that.
    Delete {
        folder: String,
        files: bool,
        /// Nothing else needs these. Only those that were opened from here are closed.
        close: Vec<u16>,
        boots: bool,
        last_site: bool,
    },
}

enum Trouble {
    Admin(admin::Failure),
    Site(website::Failure),
    Setup(minecraft::Failure),
}

impl From<admin::Failure> for Trouble {
    fn from(failure: admin::Failure) -> Self {
        Self::Admin(failure)
    }
}

impl From<website::Failure> for Trouble {
    fn from(failure: website::Failure) -> Self {
        match failure {
            website::Failure::Admin(failure) => Self::Admin(failure),
            failure => Self::Site(failure),
        }
    }
}

impl From<minecraft::Failure> for Trouble {
    fn from(failure: minecraft::Failure) -> Self {
        Self::Setup(failure)
    }
}

/// Whether others get through to the ports of a service, and what its domain lacks.
pub struct Reached {
    ports: Vec<u16>,
    domain: String,
    asked: Instant,
    /// None while the answer is on its way.
    open: Option<bool>,
    record: Option<String>,
}

impl Task {
    fn folder(&self) -> &str {
        match self {
            Self::Boot { folder, .. }
            | Self::Open { folder, .. }
            | Self::Put { folder, .. }
            | Self::Delete { folder, .. } => folder,
        }
    }
}

async fn perform(
    connection: &Connection,
    task: &Task,
    password: Option<&str>,
) -> Result<Opened, Trouble> {
    match task {
        Task::Boot {
            folder,
            on,
            running,
        } => machine::boot(connection, folder, *on, *running, password).await?,
        Task::Open { ports, close, .. } => {
            let opened = machine::open(connection, ports, password).await?;
            let close = &machine::opened(connection, close).await?;
            machine::close(connection, close, password).await?;
            return Ok(opened);
        }
        Task::Put { folder, about } => {
            website::put(connection, folder, about.clone(), password).await?;
        }
        Task::Delete {
            folder,
            files,
            close,
            boots,
            last_site,
        } => {
            if *boots {
                machine::boot(connection, folder, false, false, password).await?;
            }
            // Asked now, because a port may have been opened a moment ago.
            let close = &machine::opened(connection, close).await?;
            if *last_site {
                website::retire(connection, close, password).await?;
            } else {
                machine::close(connection, close, password).await?;
            }
            if is_site(folder) {
                website::delete(connection, folder, *files).await?;
            } else {
                minecraft::delete(connection, folder).await?;
            }
        }
    }
    Ok(Opened::Yes)
}

/// Where a service is tells what it is.
fn is_site(folder: &str) -> bool {
    let mut parts = folder.rsplit('/');
    parts.nth(1) == Some("websites")
}

impl Shell {
    fn show_admin(&self, folder: &str, state: AdminState, detail: &str) {
        self.state(|window| {
            window.set_admin(AdminInfo {
                folder: folder.into(),
                state,
                detail: detail.into(),
            });
        });
    }

    /// Nobody waits for an answer of the last task any more.
    pub fn forget_task(&mut self) {
        if !self.setups.busy {
            self.setups.task = None;
            self.show_admin("", AdminState::Idle, "");
        }
    }

    fn start_task(&mut self, task: Task) {
        if !self.setups.busy {
            self.setups.task = Some(task);
            self.go_on_with_task("");
        }
    }

    /// Does what was asked for, with the password if the server has wanted one.
    pub fn go_on_with_task(&mut self, password: &str) {
        let (Some(task), Some(connection)) = (self.setups.task.clone(), self.connection.clone())
        else {
            return;
        };
        if std::mem::replace(&mut self.setups.busy, true) {
            return;
        }
        self.show_admin(task.folder(), AdminState::Busy, "");
        if let Task::Delete { folder, .. } = &task {
            self.setups.switching.insert(folder.clone());
            self.show_setups();
        }
        let password = Some(password.to_owned()).filter(|password| !password.is_empty());
        let work = async move {
            let result = perform(&connection, &task, password.as_deref()).await;
            (task, result)
        };
        self.link.ask(work, |shell, (task, result)| {
            shell.task_ended(&task, result)
        });
    }

    fn task_ended(&mut self, task: &Task, result: Result<Opened, Trouble>) {
        self.setups.busy = false;
        let folder = task.folder();
        self.setups.switching.remove(folder);
        let (state, detail) = match result {
            Ok(opened) => {
                self.setups.task = None;
                self.task_done(task);
                match opened {
                    Opened::Yes => (AdminState::Idle, String::new()),
                    Opened::ForNow => (AdminState::ForNow, String::new()),
                    Opened::NothingBlocks => (AdminState::NothingBlocks, String::new()),
                }
            }
            Err(Trouble::Admin(failure)) => match failure {
                admin::Failure::PasswordNeeded => (AdminState::Password, String::new()),
                admin::Failure::PasswordWrong => (AdminState::Wrong, String::new()),
                admin::Failure::NoAdmin => (AdminState::Denied, String::new()),
                admin::Failure::Other(reason) | admin::Failure::Gone(reason) => {
                    (AdminState::Failed, reason)
                }
            },
            Err(Trouble::Setup(failure)) => (AdminState::Failed, super::setups::reason(failure)),
            Err(Trouble::Site(failure)) => site_trouble(failure),
        };
        self.show_admin(folder, state, &detail);
        self.look_again_at_setups();
        self.show_setups();
    }

    fn task_done(&mut self, task: &Task) {
        match task {
            // Known at once, not only after the next look.
            Task::Boot { folder, on, .. } => {
                let boots = &mut self.setups.host.boots;
                boots.retain(|one| one != folder);
                if *on {
                    boots.push(folder.clone());
                }
            }
            Task::Open { folder, .. } => {
                self.setups.reached.remove(folder);
            }
            Task::Put { .. } => self.refresh_files(),
            Task::Delete { folder, files, .. } => {
                self.setups.host.servers.retain(|one| one.folder != *folder);
                self.setups.sites.sites.retain(|one| one.folder != *folder);
                self.setups.reached.remove(folder);
                if *files {
                    self.text_is_gone(folder.as_bytes());
                    // Another one with this name must not inherit it.
                    self.forget_grants(folder);
                }
                self.refresh_files();
            }
        }
        self.state(|state| state.set_admin_done(state.get_admin_done() + 1));
    }

    // Start with the machine, and ports

    pub fn set_boot(&mut self, folder: &str, on: bool) {
        if let Some(one) = self.setup(folder) {
            let running = one.state != Running::Off;
            self.start_task(Task::Boot {
                folder: folder.to_owned(),
                on,
                running,
            });
        }
    }

    fn ports_of(&self, folder: &str) -> Vec<u16> {
        if let Some(one) = self.setup(folder) {
            return vec![one.about.port];
        }
        let site = self.site(folder);
        site.map_or(vec![], |site| website::ports(&site.about).to_vec())
    }

    pub fn open_ports(&mut self, folder: &str) {
        let ports = self.ports_of(folder);
        if !ports.is_empty() {
            self.start_task(Task::Open {
                folder: folder.to_owned(),
                ports,
                close: self.left_open(),
            });
        }
    }

    /// Ports that were opened from here for a service that has another one now. Those of websites stay
    /// as long as there are any.
    fn left_open(&self) -> Vec<u16> {
        let games = self.setups.host.servers.iter().map(|one| one.about.port);
        let used: Vec<u16> = games.chain([80, 443]).collect();
        let mut left = self.setups.host.opened.clone();
        left.retain(|port| !used.contains(port));
        left
    }

    pub fn check_ports(&mut self, folder: &str) {
        self.setups.reached.remove(folder);
        self.check_reach();
        self.show_setups();
    }

    /// Whether others get through to those that run. Asked from this computer, which is outside.
    pub(super) fn check_reach(&mut self) {
        let Some(server) = self.servers.get(self.current) else {
            return;
        };
        let host = server.host.clone();
        let games = self.setups.host.servers.iter().map(|one| {
            let on = one.state == Running::On;
            (&one.folder, on, vec![one.about.port], String::new())
        });
        let sites = self.setups.sites.sites.iter().map(|site| {
            let ports = website::ports(&site.about).to_vec();
            (&site.folder, site.on, ports, site.about.domain.clone())
        });
        let mut all: Vec<_> = games
            .chain(sites)
            .map(|(folder, on, ports, domain)| (folder.clone(), on, ports, domain))
            .collect();
        let known = &mut self.setups.reached;
        // What is off cannot be reached, whatever the firewall does.
        all.retain(|(folder, on, ports, domain)| {
            if !on {
                known.remove(folder);
                return false;
            }
            !known.get(folder).is_some_and(|one| {
                one.ports == *ports
                    && one.domain == *domain
                    && (one.open.is_none() || one.asked.elapsed() < FRESH)
            })
        });
        for (folder, _, ports, domain) in all {
            let asked = Instant::now();
            let before = self.setups.reached.remove(&folder);
            let before = before.filter(|one| one.ports == ports && one.domain == domain);
            self.setups.reached.insert(
                folder.clone(),
                Reached {
                    ports: ports.clone(),
                    domain: domain.clone(),
                    asked,
                    // The last answer stays on the screen until there is a new one.
                    open: before.as_ref().and_then(|one| one.open),
                    record: before.and_then(|one| one.record),
                },
            );
            let host = host.clone();
            let check = async move {
                let record = match domain.is_empty() {
                    true => None,
                    false => machine::missing_record(&domain, &host).await,
                };
                (machine::is_reachable(&host, &ports).await, record)
            };
            self.link.ask(check, move |shell, (open, record)| {
                let known = shell.setups.reached.get_mut(&folder);
                if let Some(known) = known.filter(|known| known.asked == asked) {
                    known.open = Some(open);
                    known.record = record;
                    shell.show_setups();
                }
            });
        }
    }

    /// What `SetupRow` says about the machine.
    pub(super) fn add_machine(&self, row: &mut SetupRow) {
        let folder = row.folder.as_str();
        let ports: Vec<String> = self.ports_of(folder).iter().map(u16::to_string).collect();
        row.ports = ports.join(", ").into();
        let left: Vec<String> = self.left_open().iter().map(u16::to_string).collect();
        row.left_open = left.join(", ").into();
        row.can_boot = self.setups.host.can_boot;
        row.boots = self.setups.host.boots.iter().any(|one| one == folder);
        if let Some(reached) = self.setups.reached.get(folder) {
            row.reach = match reached.open {
                None => Reach::Checking,
                Some(true) => Reach::Open,
                Some(false) => Reach::Blocked,
            };
            row.record = reached.record.as_deref().unwrap_or_default().into();
        }
    }

    // Websites

    pub(super) fn site(&self, folder: &str) -> Option<&Site> {
        let mut all = self.setups.sites.sites.iter();
        all.find(|one| one.folder == folder)
    }

    pub(super) fn site_row(&self, site: &Site, host: &str) -> SetupRow {
        let about = &site.about;
        let mut row = SetupRow {
            folder: (&site.folder).into(),
            name: (&about.name).into(),
            address: match about.domain.as_str() {
                "" => format!("http://{host}").into(),
                domain => format!("https://{domain}").into(),
            },
            state: match site.on {
                _ if self.setups.switching.contains(&site.folder) => SetupState::Busy,
                true => SetupState::On,
                false => SetupState::Off,
            },
            site: true,
            domain: (&about.domain).into(),
            app_port: i32::from(about.port),
            answers: site.answers,
            ..Default::default()
        };
        self.add_machine(&mut row);
        row
    }

    /// Makes a site, or changes the one in its folder. False when something in the form is wrong.
    pub fn put_site(&mut self, draft: &SiteDraft) -> bool {
        let domain = match draft.domain.trim() {
            "" => String::new(),
            text => match website::domain(text) {
                Some(domain) => domain,
                None => return false,
            },
        };
        let port = if draft.is_app {
            draft.port.trim().parse().unwrap_or(0)
        } else {
            0
        };
        // Caddy itself has these two.
        if draft.is_app && matches!(port, 0 | 80 | 443) {
            return false;
        }
        self.start_task(Task::Put {
            folder: (&draft.folder).into(),
            about: About {
                name: draft.name.trim().into(),
                domain,
                port,
                ..Default::default()
            },
        });
        true
    }

    pub(super) fn switch_site(&mut self, folder: &str, on: bool) {
        let (Some(site), Some(connection)) = (self.site(folder).cloned(), self.connection.clone())
        else {
            return;
        };
        self.setups.switching.insert(folder.to_owned());
        self.show_setups();
        let switch = async move {
            let result = website::switch(&connection, &site, on).await;
            (site.folder, result)
        };
        self.link.ask(switch, |shell, (folder, result)| {
            shell.setups.switching.remove(&folder);
            if let Err(failure) = result {
                shell
                    .toasts
                    .show(ToastKind::SwitchFailed, site_trouble(failure).1);
            }
            shell.look_again_at_setups();
            shell.show_setups();
        });
    }

    /// Deletes a service after the user has confirmed that. The files of a website may stay.
    pub fn delete_setup(&mut self, folder: &str, files: bool) {
        if self.work.is_about(folder) || self.setups.switching.contains(folder) {
            return;
        }
        let ports = self.ports_of(folder);
        let games = self.setups.host.servers.iter().map(|one| &one.folder);
        let sites = self.setups.sites.sites.iter().map(|one| &one.folder);
        let used: Vec<u16> = (games.chain(sites).filter(|one| *one != folder))
            .flat_map(|one| self.ports_of(one))
            .collect();
        let last_site = is_site(folder) && self.setups.sites.sites.len() == 1;
        let mut close = ports;
        if last_site {
            // Both go, also the one it has not used any more.
            close = vec![80, 443];
        }
        close.extend(self.left_open());
        close.retain(|port| !used.contains(port));
        // It works in the folder that is about to go.
        self.close_console(folder);
        self.start_task(Task::Delete {
            folder: folder.to_owned(),
            files: files || !is_site(folder),
            close,
            boots: self.setups.host.boots.iter().any(|one| one == folder),
            last_site: last_site && self.setups.sites.ready,
        });
    }
}

fn site_trouble(failure: website::Failure) -> (AdminState, String) {
    match failure {
        website::Failure::PortTaken => (AdminState::PortTaken, String::new()),
        website::Failure::SameAddress => (AdminState::SameAddress, String::new()),
        website::Failure::Offline(reason) => (AdminState::Offline, reason),
        website::Failure::Processor(name) => (AdminState::Processor, name),
        website::Failure::Other(reason) | website::Failure::Gone(reason) => {
            (AdminState::Failed, reason)
        }
        website::Failure::Admin(failure) => (AdminState::Failed, format!("{failure:?}")),
    }
}
