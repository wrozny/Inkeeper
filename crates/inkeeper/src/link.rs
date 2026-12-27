//! Keeps the connection to one server: connects, notices when it is lost and tries again.

use crate::{
    tree::Wanted,
    with_shell,
    work::{Job, Outcome},
};
use inkeeper_core::{
    connection::{self, Connection, Failure},
    edit::{self, NotOpened, NotSaved, Rights, Text, Version},
    extract::{self, extract},
    files::{Entry, Files, Problem},
    remove::{self, remove},
    servers::Server,
    terminal::{self, Input, Size},
    transfer::{self, Progress, download},
    upload::{self, upload},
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

    /// Runs a shell. `output` is called on another thread, `ended` on that of the window.
    pub fn run_terminal(
        &self,
        connection: Arc<Connection>,
        size: Size,
        folder: Option<Vec<u8>>,
        input: UnboundedReceiver<Input>,
        output: impl Fn(&[u8]) + Send + Sync + 'static,
        ended: impl FnOnce() + Send + 'static,
    ) {
        self.runtime.spawn(async move {
            // How it ended does not matter: whatever the shell has to say is on the screen.
            let _ = terminal::run(&connection, size, folder.as_deref(), input, output).await;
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
    if let Job::Extract { path } = job {
        return Outcome::Extracted(extract(connection, &path).await);
    }
    let files = Files::open(connection).await;
    match job {
        Job::Download { path, entry } => Outcome::Downloaded(match files {
            Ok(files) => download(&files, &path, &entry, &to, progress).await,
            Err(problem) => Err(problem.into()),
        }),
        Job::Upload {
            from,
            folder,
            number,
        } => Outcome::Uploaded(match files {
            Ok(files) => upload(&files, &from, &folder, number, progress).await,
            Err(problem) => Err(problem.into()),
        }),
        Job::Remove { path, entry } => Outcome::Removed(match files {
            Ok(files) => remove(&files, &path, &entry, progress).await,
            Err(problem) => Err(remove::Failure::Gone(format!("{problem:?}"))),
        }),
        Job::Extract { .. } => unreachable!("done above"),
    }
}

/// Whether the connection broke, or at least the channel.
pub fn is_gone(outcome: &Outcome) -> bool {
    matches!(
        outcome,
        Outcome::Downloaded(Err(transfer::Failure::Server(Problem::Gone(_))))
            | Outcome::Uploaded(Err(upload::Failure::Server(Problem::Gone(_))))
            | Outcome::Removed(Err(remove::Failure::Gone(_)))
            | Outcome::Extracted(Err(extract::Failure::Gone(_)))
    )
}
