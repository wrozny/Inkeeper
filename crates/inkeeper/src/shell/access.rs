//! What agents may do on a server, and in single folders of it.

use super::{Shell, row};
use crate::{GrantInfo, GrantRow, ServerRow};
use inkeeper_core::{
    arrange::is_inside,
    grants::{Grant, Level, absolute},
    servers::{Access, Server},
};
use slint::{Model, ModelRc, VecModel};
use std::rc::Rc;

/// In the order of the interface.
const LEVELS: [Level; 3] = [Level::Read, Level::Settings, Level::Change];

fn place(level: Level) -> i32 {
    let place = LEVELS.iter().position(|one| *one == level);
    place.map_or(-1, |place| place as i32)
}

pub(super) fn rows(server: &Server) -> ModelRc<GrantRow> {
    let rows = server.agent_folders.iter().map(|grant| GrantRow {
        path: (&grant.path).into(),
        level: place(grant.level),
    });
    ModelRc::from(Rc::new(VecModel::from(rows.collect::<Vec<_>>())))
}

impl Shell {
    pub fn choose_access(&mut self, id: u32, place: i32) {
        let access = match place {
            1 => Access::Folders,
            2 => Access::Read,
            3 => Access::Full,
            _ => Access::None,
        };
        self.change_access(id, |server| server.agents = access);
    }

    pub fn look_at_grant(&self, id: u32) {
        if let Some((path, _)) = self.tree.file(id) {
            self.show_grant(&path, Level::Read);
        }
    }

    pub fn look_at_setup_grant(&self, folder: &str) {
        self.show_grant(folder.as_bytes(), Level::Settings);
    }

    fn show_grant(&self, path: &[u8], otherwise: Level) {
        let home = self.tree.home();
        let is_this = |grant: &&Grant| absolute(grant.path.as_bytes(), &home) == path;
        let grants = self.servers.get(self.current);
        let grant = grants.and_then(|server| server.agent_folders.iter().find(is_this));
        // From the home folder on, which is shorter and easier to recognize.
        let rest = path.strip_prefix(home.as_slice());
        let short = match rest.filter(|_| home != b"/" && is_inside(path, &home)) {
            Some(rest) => format!("~{}", String::from_utf8_lossy(rest)),
            None => String::from_utf8_lossy(path).into_owned(),
        };
        self.state(|state| {
            state.set_grant(GrantInfo {
                path: grant.map_or(short, |grant| grant.path.clone()).into(),
                level: place(grant.map_or(otherwise, |grant| grant.level)),
                given: grant.is_some(),
            });
        });
    }

    /// Lets agents into a folder, which ends their access to the whole server, or out of it with -1.
    pub fn set_grant(&mut self, id: u32, path: &str, level: i32) {
        let level = usize::try_from(level).ok().and_then(|at| LEVELS.get(at));
        self.change_access(id, |server| {
            let grants = &mut server.agent_folders;
            let Some(level) = level.copied() else {
                return grants.retain(|grant| grant.path != path);
            };
            match grants.iter_mut().find(|grant| grant.path == path) {
                Some(grant) => grant.level = level,
                None => grants.push(Grant {
                    path: path.into(),
                    level,
                    ..Default::default()
                }),
            }
            server.agents = Access::Folders;
        });
    }

    /// The folder is gone.
    pub(super) fn forget_grants(&mut self, folder: &str) {
        let home = self.tree.home();
        self.change_access(self.current, |server| {
            server.agent_folders.retain(|grant| {
                !is_inside(&absolute(grant.path.as_bytes(), &home), folder.as_bytes())
            });
        });
    }

    fn change_access(&mut self, id: u32, change: impl FnOnce(&mut Server)) {
        let servers = &mut self.servers.servers;
        let Some(at) = servers.iter().position(|server| server.id == id) else {
            return;
        };
        let before = servers[at].clone();
        change(&mut servers[at]);
        if servers[at] == before {
            return;
        }
        let new = row(&servers[at]);
        self.state(|state| {
            if id == self.current {
                state.set_server(new.clone());
            }
            let all = state.get_servers();
            let old = all.row_data(at).unwrap_or_default().folders;
            // In place: a new list would take away the control whose menu is just being used.
            let folders = if old.row_count() == new.folders.row_count() {
                for (place, grant) in new.folders.iter().enumerate() {
                    old.set_row_data(place, grant);
                }
                old
            } else {
                new.folders.clone()
            };
            all.set_row_data(at, ServerRow { folders, ..new });
        });
        self.save_servers();
    }
}
