//! Leaving a server or the program ends what is still running there. Then the user is asked first.

use super::{Shell, editor::Next};
use crate::{Ending, tree::readable};
use inkeeper_core::terminal;
use slint::{ModelRc, VecModel};
use std::{rc::Rc, time::Duration};

/// As much as the question has room for.
const MOST: usize = 6;

#[derive(Default)]
pub struct Leaving {
    /// What has to wait for the answer of the server or of the user.
    next: Option<Next>,
    /// The server is being asked for its programs.
    asking: bool,
    /// The user has agreed, or there is nothing to agree to.
    agreed: bool,
    /// An unsaved text was given up before.
    without_text: bool,
}

impl Shell {
    /// Whether this has to wait, because something may be running that it would end.
    pub(super) fn ends_something(&mut self, next: Next, without_text: bool) -> bool {
        if std::mem::take(&mut self.leaving.agreed) {
            return false;
        }
        let terminals = self.running_terminals();
        if terminals.iter().all(|service| *service) && self.work.is_empty() {
            return false;
        }
        self.leaving.next = Some(next);
        self.leaving.without_text = without_text;
        let connection = self.connection.clone();
        match connection.filter(|_| terminals.contains(&false)) {
            // The user may well click again while the server is asked.
            Some(_) if self.leaving.asking => {}
            Some(connection) => {
                self.leaving.asking = true;
                let question = async move {
                    let programs = terminal::programs(&connection);
                    tokio::time::timeout(Duration::from_secs(1), programs).await
                };
                self.link.ask_anyway(question, |shell, programs| {
                    shell.leaving.asking = false;
                    shell.programs_known(programs.ok().flatten());
                });
            }
            None => self.programs_known(Some(Vec::new())),
        }
        true
    }

    /// None when the server has not told in time. Then the user is asked just in case.
    fn programs_known(&mut self, programs: Option<Vec<String>>) {
        let terminals = self.running_terminals();
        let programs = match programs {
            // Lost meanwhile, and the programs with it.
            _ if !terminals.contains(&false) => Some(Vec::new()),
            Some(names) if names.len() == terminals.len() => {
                let names = names.into_iter().zip(&terminals);
                let names = names.filter(|(name, service)| !**service && !name.is_empty());
                Some(names.map(|(name, _)| name).collect::<Vec<_>>())
            }
            _ => None,
        };
        let unknown = programs.is_none();
        let programs = programs.into_iter().flatten().map(|name| Ending {
            program: true,
            name: name.into(),
            ..Default::default()
        });
        let jobs = self.work.jobs().map(|job| Ending {
            program: false,
            kind: job.kind(),
            name: readable(&job.name()).into(),
        });
        let mut endings: Vec<Ending> = programs.chain(jobs).collect();
        if endings.is_empty() && !unknown {
            return self.leave();
        }
        let more = endings.len().saturating_sub(MOST);
        endings.truncate(MOST);
        let quits = matches!(self.leaving.next, Some(Next::Quit));
        self.state(|state| {
            state.set_endings(ModelRc::from(Rc::new(VecModel::from(endings))));
            state.set_more_endings(more as i32);
            state.set_endings_unknown(unknown);
            state.set_ending_quits(quits);
            state.set_asks_ending(state.get_asks_ending() + 1);
        });
    }

    /// Goes on with what had to wait.
    pub fn leave(&mut self) {
        if let Some(next) = self.leaving.next.take() {
            self.leaving.agreed = true;
            self.editor.given_up = self.leaving.without_text;
            self.go_on(next);
            self.leaving.agreed = false;
        }
    }
}
