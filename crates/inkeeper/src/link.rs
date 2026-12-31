//! Keeps the connection to one server: connects, notices when it is lost and tries again.

use crate::{
    shell::Shell,
    tree::Wanted,
    with_shell,
    work::{Job, Outcome},
};
use inkeeper_core::{
    arrange,
    connection::{self, Connection, Failure},
    edit::{self, NotOpened, NotSaved, Rights, Text, Version},
    extract::{self, Place, extract, look},
    files::{self, Entry, Files, Problem},
    pack::{download_zip, pack, upload_packed},
    remove::{self, remove},
    servers::Server,
    setups::{backups, minecraft, update},
    terminal::{self, Input, Size},
    tools,
    transfer::{self, Links, Progress, download},
    upload,
};
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::{
    runtime::Runtime,
    sync::mpsc::UnboundedReceiver,
    task::{AbortHandle, JoinHandle},
};

pub enum Event {
    Connected(Arc<Connection>),
    Lost,
    Failed(Failure),
    /// The files can be read from now on. Comes with the home folder.
    Files(Result<(Arc<Files>, Vec<u8>), Problem>),
    /// The number tells which job has ended.
    Worked(u64, Outcome),
    Opened(Vec<u8>, Result<Text, NotOpened>),
    Saved(Result<Version, NotSaved>),
    Listed(u32, u64, Result<Vec<Entry>, Problem>),
    Changed(Changed),
    /// What is in an archive.
    Looked(Vec<u8>, Result<Vec<Vec<u8>>, extract::Failure>),
}

/// Quick work that needs no queue.
pub enum Change {
    Make {
        folder: Vec<u8>,
        name: Vec<u8>,
        is_folder: bool,
    },
    Rename {
        path: Vec<u8>,
        name: Vec<u8>,
    },
    Move {
        paths: Vec<Vec<u8>>,
        folder: Vec<u8>,
    },
}

/// How far a change has got.
#[derive(Default)]
pub struct Changed {
    /// Old and new paths.
    pub moved: Vec<(Vec<u8>, Vec<u8>)>,
    pub made: Option<Vec<u8>>,
    /// What it stopped at, and why.
    pub failure: Option<(Vec<u8>, arrange::Failure)>,
}

/// Seconds to wait before each new attempt. The last one repeats.
const PAUSES: [u32; 6] = [1, 3, 5, 10, 30, 60];

pub struct Link {
    runtime: Runtime,
    /// Tells the events of the current attempt from those of earlier ones.
    attempt: u64,
    task: Option<JoinHandle<()>>,
    failures: usize,
}

impl Link {
    pub fn new() -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build();
        Self {
            runtime: runtime.expect("threads can be started"),
            attempt: 0,
            task: None,
            failures: 0,
        }
    }

    /// Asks something and takes the answer to the window, as long as this connection lasts.
    pub fn ask<T: Send + 'static>(
        &self,
        question: impl Future<Output = T> + Send + 'static,
        then: impl FnOnce(&mut Shell, T) + Send + 'static,
    ) {
        let attempt = self.attempt;
        self.ask_anyway(question, move |shell, answer| {
            if shell.is_attempt(attempt) {
                then(shell, answer);
            }
        });
    }

    /// The same for what has nothing to do with the connection.
    pub fn ask_anyway<T: Send + 'static>(
        &self,
        question: impl Future<Output = T> + Send + 'static,
        then: impl FnOnce(&mut Shell, T) + Send + 'static,
    ) {
        self.runtime.spawn(async move {
            let answer = question.await;
            let _ = slint::invoke_from_event_loop(move || with_shell(|shell| then(shell, answer)));
        });
    }

    pub fn change(&self, connection: Arc<Connection>, files: Arc<Files>, change: Change) {
        let post = self.poster();
        self.runtime.spawn(async move {
            post(Event::Changed(
                make_change(&connection, &files, change).await,
            ));
        });
    }

    /// Reads what is in an archive, until that is aborted.
    pub fn look(&self, connection: Arc<Connection>, path: Vec<u8>) -> AbortHandle {
        let post = self.poster();
        let task = self.runtime.spawn(async move {
            let names = look(&connection, &path).await;
            post(Event::Looked(path, names));
        });
        task.abort_handle()
    }

    #[cfg(windows)]
    pub fn handle(&self) -> tokio::runtime::Handle {
        self.runtime.handle().clone()
    }

    /// Starts to connect, instead of whatever was going on.
    pub fn connect(&mut self, server: Server, passphrase: Option<String>) {
        self.stop();
        let post = self.poster();
        self.task = Some(self.runtime.spawn(async move {
            match connection::connect(&server, passphrase.as_deref()).await {
                Ok(connection) => {
                    let connection = Arc::new(connection);
                    post(Event::Connected(connection.clone()));
                    connection.ended().await;
                    post(Event::Lost);
                }
                Err(failure) => post(Event::Failed(failure)),
            }
        }));
    }

    /// Reports events to the window, as long as they belong to the current attempt.
    fn poster(&self) -> impl Fn(Event) + Send + 'static {
        let attempt = self.attempt;
        move |event| {
            let _ = slint::invoke_from_event_loop(move || {
                with_shell(|shell| shell.link_event(attempt, event))
            });
        }
    }

    pub fn open_files(&self, connection: Arc<Connection>) {
        let post = self.poster();
        self.runtime.spawn(async move {
            let opened = async {
                let files = Files::open(&connection).await?;
                let home = files.home().await?;
                Ok((Arc::new(files), home))
            };
            post(Event::Files(opened.await));
        });
    }

    pub fn list(&self, files: Arc<Files>, wanted: Wanted) {
        let post = self.poster();
        self.runtime.spawn(async move {
            let result = files.list(&wanted.path).await;
            post(Event::Listed(wanted.id, wanted.asked, result));
        });
    }

    /// Works over a channel of its own, so that the tree stays quick. `to` is for downloads.
    pub fn work(
        &self,
        connection: Arc<Connection>,
        number: u64,
        job: Job,
        to: PathBuf,
        progress: Arc<Progress>,
    ) -> AbortHandle {
        let post = self.poster();
        let task = self.runtime.spawn(async move {
            let outcome = work(&connection, job, to, &progress).await;
            if is_gone(&outcome) {
                // Usually the whole connection is lost, which is known a moment later.
                let _ = tokio::time::timeout(Duration::from_secs(1), connection.ended()).await;
            }
            post(Event::Worked(number, outcome));
        });
        task.abort_handle()
    }

    /// Deletes what a cancelled upload has left on the server.
    pub fn discard(&self, connection: Arc<Connection>, draft: Vec<u8>) {
        self.runtime.spawn(async move {
            if let Ok(files) = Files::open(&connection).await {
                let _ = upload::discard(&files, &draft).await;
            }
        });
    }

    pub fn open_text(&self, files: Arc<Files>, path: Vec<u8>) {
        let post = self.poster();
        self.runtime.spawn(async move {
            let result = edit::open(&files, &path).await;
            post(Event::Opened(path, result));
        });
    }

    pub fn save_text(
        &self,
        connection: Arc<Connection>,
        path: Vec<u8>,
        bytes: Vec<u8>,
        version: Option<Version>,
        rights: Rights,
    ) {
        let post = self.poster();
        self.runtime.spawn(async move {
            let saved = edit::save(&connection, &path, &bytes, version.as_ref(), &rights);
            post(Event::Saved(saved.await));
        });
    }

    /// Runs a shell, or this command. `output` is called on another thread, `ended` on that of the window.
    pub fn run_terminal(
        &self,
        connection: Arc<Connection>,
        size: Size,
        command: Option<Vec<u8>>,
        input: UnboundedReceiver<Input>,
        output: impl Fn(&[u8]) + Send + Sync + 'static,
        ended: impl FnOnce() + Send + 'static,
    ) {
        self.runtime.spawn(async move {
            // How it ended does not matter: whatever the shell has to say is on the screen.
            let _ = terminal::run(&connection, size, command.as_deref(), input, output).await;
            let _ = slint::invoke_from_event_loop(ended);
        });
    }

    /// Ends the attempt that is going on. Nothing more is heard from it.
    pub fn stop(&mut self) {
        self.attempt += 1;
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }

    /// Says goodbye to the server without waiting for it.
    pub fn close(&mut self, connection: Arc<Connection>) {
        self.runtime.spawn(async move {
            let _ = tokio::time::timeout(Duration::from_secs(2), connection.close()).await;
        });
    }

    pub fn is_current(&self, attempt: u64) -> bool {
        self.attempt == attempt
    }

    /// How long to wait after another failure.
    pub fn pause(&mut self) -> u32 {
        let seconds = PAUSES[self.failures.min(PAUSES.len() - 1)];
        self.failures += 1;
        seconds
    }

    /// The next failure is the first one again.
    pub fn settled(&mut self) {
        self.failures = 0;
    }
}

async fn work(connection: &Connection, job: Job, to: PathBuf, progress: &Progress) -> Outcome {
    match job {
        Job::Copy { paths, folder } => {
            return Outcome::Copied(arrange::copy_into(connection, &paths, &folder).await);
        }
        Job::Extract { path, folder } => {
            let place = folder.as_deref().map_or(Place::OwnFolder, Place::Folder);
            return Outcome::Extracted(extract(connection, &path, place).await);
        }
        Job::Pack {
            folder,
            names,
            name,
            kind,
        } => return Outcome::Packed(pack(connection, &folder, &names, &name, kind).await),
        Job::Install { tool, password, .. } => {
            return Outcome::Installed(
                tools::install(connection, &tool, password.as_deref()).await,
            );
        }
        Job::SetUp { order, key } => {
            let made = minecraft::install(connection, &order, key.as_deref(), progress);
            return Outcome::SetUp(made.await);
        }
        Job::Update { to, version, key } => {
            let updated = update::update(
                connection,
                &to,
                version.as_deref(),
                key.as_deref(),
                progress,
            );
            return Outcome::Updated(updated.await);
        }
        Job::BackUp { of } => {
            return Outcome::BackedUp(backups::make(connection, &of, progress).await);
        }
        Job::AddMod {
            to,
            project,
            file,
            key,
            ..
        } => {
            let added = minecraft::add_mod(connection, &to, project, file, &key, progress);
            return Outcome::ModAdded(added.await);
        }
        _ => {}
    }
    let files = Files::open(connection).await;
    match job {
        Job::Download {
            path,
            entry,
            to: chosen,
            zip,
        } => Outcome::Downloaded(match files {
            Ok(files) => {
                let to = chosen.unwrap_or(to);
                if zip {
                    download_zip(connection, &files, &path, &entry, &to, progress).await
                } else {
                    download(&files, &path, &entry, &to, Links::Files, progress).await
                }
            }
            Err(problem) => Err(problem.into()),
        }),
        Job::Upload {
            from,
            folder,
            number,
            taken,
        } => Outcome::Uploaded(match files {
            Ok(files) => {
                upload_packed(connection, &files, &from, &folder, number, taken, progress).await
            }
            Err(problem) => Err(problem.into()),
        }),
        Job::Remove { path, entry } => Outcome::Removed(match files {
            Ok(files) => remove(&files, &path, &entry, progress).await,
            Err(problem) => Err(remove::Failure::Gone(format!("{problem:?}"))),
        }),
        Job::Copy { .. }
        | Job::Extract { .. }
        | Job::Pack { .. }
        | Job::Install { .. }
        | Job::SetUp { .. }
        | Job::Update { .. }
        | Job::BackUp { .. }
        | Job::AddMod { .. } => {
            unreachable!("done above")
        }
    }
}

async fn make_change(connection: &Connection, files: &Files, change: Change) -> Changed {
    let mut changed = Changed::default();
    match change {
        Change::Make {
            folder,
            name,
            is_folder,
        } => match arrange::make(files, &folder, &name, is_folder).await {
            Ok(path) => changed.made = Some(path),
            Err(failure) => changed.failure = Some((files::join(&folder, &name), failure)),
        },
        Change::Rename { path, name } => match arrange::rename(files, &path, &name).await {
            Ok(new) => changed.moved.push((path, new)),
            Err(failure) => {
                // The other one is in the way, not this one.
                let place = match failure {
                    arrange::Failure::Taken => files::join(files::split(&path).0, &name),
                    _ => path,
                };
                changed.failure = Some((place, failure));
            }
        },
        Change::Move { paths, folder } => {
            for path in paths {
                match arrange::move_into(connection, files, &path, &folder).await {
                    Ok(new) => changed.moved.push((path, new)),
                    Err(failure) => {
                        let place = match failure {
                            arrange::Failure::Taken => files::join(&folder, files::split(&path).1),
                            _ => path,
                        };
                        changed.failure = Some((place, failure));
                        break;
                    }
                }
            }
        }
    }
    changed
}

/// Whether the connection broke, or at least the channel.
pub fn is_gone(outcome: &Outcome) -> bool {
    matches!(
        outcome,
        Outcome::Downloaded(Err(transfer::Failure::Server(Problem::Gone(_))))
            | Outcome::Uploaded(Err(upload::Failure::Server(Problem::Gone(_))))
            | Outcome::Removed(Err(remove::Failure::Gone(_)))
            | Outcome::Copied(Err(arrange::NotCopied::Gone(_)))
            | Outcome::Extracted(Err(extract::Failure::Gone(_)))
            | Outcome::Packed(Err(extract::Failure::Gone(_)))
            | Outcome::Installed(Err(tools::Failure::Gone(_)))
            | Outcome::SetUp(Err(minecraft::Failure::Gone(_)))
            | Outcome::Updated(Err(minecraft::Failure::Gone(_)))
            | Outcome::BackedUp(Err(minecraft::Failure::Gone(_)))
            | Outcome::ModAdded(Err(minecraft::Failure::Gone(_)))
    )
}
