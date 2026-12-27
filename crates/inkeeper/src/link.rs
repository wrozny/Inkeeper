//! Keeps the connection to one server: connects, notices when it is lost and tries again.

use crate::{downloads::Download, tree::Wanted, with_shell};
use inkeeper_core::{
    connection::{self, Connection, Failure},
    files::{Entry, Files, Problem},
    servers::Server,
    transfer::{self, Copied, Progress},
};
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::{
    runtime::Runtime,
    task::{AbortHandle, JoinHandle},
};

pub enum Event {
    Connected(Arc<Connection>),
    Lost,
    Failed(Failure),
    /// The files can be read from now on. Comes with the home folder.
    Files(Result<(Arc<Files>, Vec<u8>), Problem>),
    /// The number tells which download has ended.
    Downloaded(u64, Result<Copied, transfer::Failure>),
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

    /// Copies to this computer over a channel of its own, so that the tree stays quick.
    pub fn download(
        &self,
        connection: Arc<Connection>,
        number: u64,
        download: Download,
        to: PathBuf,
        progress: Arc<Progress>,
    ) -> AbortHandle {
        let post = self.poster();
        let task = self.runtime.spawn(async move {
            let copied = async {
                let files = Files::open(&connection).await?;
                transfer::download(&files, &download.path, &download.entry, &to, &progress).await
            };
            let result = copied.await;
            if let Err(transfer::Failure::Server(Problem::Gone(_))) = result {
                // Usually the whole connection is lost, which is known a moment later.
                let _ = tokio::time::timeout(Duration::from_secs(1), connection.ended()).await;
            }
            post(Event::Downloaded(number, result));
        });
        task.abort_handle()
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
