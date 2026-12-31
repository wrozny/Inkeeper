//! What is being done with the files of the server: one thing at a time, the others wait.

use crate::{ToastKind, WorkKind};
use inkeeper_core::{
    arrange, extract,
    files::{Entry, join},
    pack, remove,
    setups::{
        minecraft::{self, Minecraft, Order, Step},
        update::Updated,
    },
    tools, transfer, upload,
};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering},
};
use tokio::task::AbortHandle;
use transfer::Progress;

#[derive(Clone)]
pub enum Job {
    /// To a folder of this computer, or to the one for downloads. A zip is for folders.
    Download {
        path: Vec<u8>,
        entry: Entry,
        to: Option<PathBuf>,
        zip: bool,
    },
    /// Into a folder of the server. The number belongs to the name it has on the way.
    Upload {
        from: PathBuf,
        folder: Vec<u8>,
        number: u64,
        taken: upload::Taken,
    },
    Remove {
        path: Vec<u8>,
        entry: Entry,
    },
    /// Into another folder of the server.
    Copy {
        paths: Vec<Vec<u8>>,
        folder: Vec<u8>,
    },
    /// Into this folder, or into a new one beside the archive.
    Extract {
        path: Vec<u8>,
        folder: Option<Vec<u8>>,
    },
    /// Files of one folder, into an archive with this name.
    Pack {
        folder: Vec<u8>,
        names: Vec<Vec<u8>>,
        name: Vec<u8>,
        kind: pack::Kind,
    },
    /// A program that the server lacks, and what has to wait for it. The password is only ever kept
    /// here.
    Install {
        tool: String,
        password: Option<String>,
        then: Box<Then>,
    },
    /// The key is the one for CurseForge.
    SetUp {
        order: Order,
        key: Option<String>,
    },
    /// To this version of its modpack, or to the newest.
    Update {
        to: Box<Minecraft>,
        version: Option<String>,
        key: Option<String>,
    },
    /// A copy of the whole server.
    BackUp {
        of: Box<Minecraft>,
    },
    /// The name is that of the project.
    AddMod {
        to: Box<Minecraft>,
        project: u32,
        file: Option<u32>,
        name: String,
        key: String,
    },
}

/// What a program is installed for.
#[derive(Clone)]
pub enum Then {
    Work(Job),
    /// To see what is in this archive.
    Look(Vec<u8>),
}

pub enum Outcome {
    Downloaded(Result<transfer::Copied, transfer::Failure>),
    Uploaded(Result<upload::Sent, upload::Failure>),
    Removed(Result<(), remove::Failure>),
    Copied(Result<Vec<u8>, arrange::NotCopied>),
    Extracted(Result<Vec<u8>, extract::Failure>),
    Packed(Result<pack::Packed, extract::Failure>),
    Installed(Result<(), tools::Failure>),
    SetUp(Result<Minecraft, minecraft::Failure>),
    Updated(Result<Updated, minecraft::Failure>),
    BackedUp(Result<(), minecraft::Failure>),
    ModAdded(Result<Vec<String>, minecraft::Failure>),
}

impl Job {
    pub fn kind(&self) -> WorkKind {
        match self {
            Self::Download { .. } => WorkKind::Download,
            Self::Upload { .. } => WorkKind::Upload,
            Self::Remove { .. } => WorkKind::Remove,
            Self::Copy { .. } => WorkKind::Copy,
            Self::Extract { .. } => WorkKind::Extract,
            Self::Pack { .. } => WorkKind::Pack,
            Self::Install { .. } => WorkKind::Install,
            Self::SetUp { .. } => WorkKind::SetUp,
            Self::Update { .. } => WorkKind::Update,
            Self::BackUp { .. } => WorkKind::BackUp,
            Self::AddMod { .. } => WorkKind::AddMod,
        }
    }

    /// What it is about, on the server or on this computer.
    pub fn path(&self) -> Vec<u8> {
        match self {
            Self::Download { path, .. }
            | Self::Remove { path, .. }
            | Self::Extract { path, .. } => path.clone(),
            Self::Copy { paths, .. } => paths.first().cloned().unwrap_or_default(),
            Self::Pack { folder, name, .. } => join(folder, name),
            Self::Install { tool, .. } => tool.clone().into_bytes(),
            Self::SetUp { order, .. } => order.name.clone().into_bytes(),
            Self::Update { to: server, .. } | Self::BackUp { of: server } => {
                server.about.name.clone().into_bytes()
            }
            Self::AddMod { name, .. } => name.clone().into_bytes(),
            Self::Upload { from, .. } => from.display().to_string().into_bytes(),
        }
    }

    pub fn name(&self) -> Vec<u8> {
        match self {
            Self::Upload { from, .. } => {
                let name = from.file_name().unwrap_or(from.as_os_str());
                name.to_string_lossy().into_owned().into_bytes()
            }
            Self::Install { .. }
            | Self::SetUp { .. }
            | Self::Update { .. }
            | Self::BackUp { .. }
            | Self::AddMod { .. } => self.path(),
            job => inkeeper_core::files::split(&job.path()).1.to_vec(),
        }
    }
}

struct Running {
    number: u64,
    progress: Arc<Progress>,
    task: AbortHandle,
}

#[derive(Default)]
pub struct Work {
    /// The first one is the one that runs, if any does.
    queue: VecDeque<Job>,
    running: Option<Running>,
    last: u64,
    /// For the button that tries again, with the message that has it.
    failed: Vec<(ToastKind, Job)>,
    /// For the button that shows it.
    pub finished: Option<PathBuf>,
}

/// How the first one is going.
pub struct Shown<'a> {
    pub job: &'a Job,
    /// How much is done in percent, -1 as long as it is unknown.
    pub percent: i32,
    pub done: u64,
    pub step: u32,
    /// How many wait behind it.
    pub waiting: usize,
}

impl Work {
    pub fn add(&mut self, job: Job) {
        self.queue.push_back(job);
    }

    /// For what has only waited for the one that has just ended.
    pub fn add_first(&mut self, job: Job) {
        self.queue.push_front(job);
    }

    /// The next one to start, unless something runs already.
    pub fn next(&self) -> Option<(u64, Job)> {
        let next = self.queue.front().filter(|_| self.running.is_none())?;
        Some((self.last + 1, next.clone()))
    }

    pub fn started(&mut self, number: u64, progress: Arc<Progress>, task: AbortHandle) {
        self.last = number;
        self.running = Some(Running {
            number,
            progress,
            task,
        });
    }

    /// Takes out the one that has ended. None when it was cancelled in the meantime.
    pub fn ended(&mut self, number: u64) -> Option<Job> {
        self.running.take_if(|running| running.number == number)?;
        self.queue.pop_front()
    }

    /// Stops the one that runs. It stays the first and starts again from its beginning. Only what the
    /// server does alone does not, because nobody knows how far it has got: that one is returned.
    pub fn pause(&mut self) -> Option<Job> {
        let running = self.running.take()?;
        running.task.abort();
        let front = self.queue.front()?;
        let alone = |job: &Job| {
            matches!(
                job,
                Job::Copy { .. }
                    | Job::Extract { .. }
                    | Job::Pack { .. }
                    | Job::Install { .. }
                    | Job::SetUp { .. }
                    | Job::Update { .. }
                    | Job::BackUp { .. }
                    | Job::AddMod { .. }
            )
        };
        alone(front).then(|| self.queue.pop_front()).flatten()
    }

    /// Stops the first one for good and returns it if it had begun.
    pub fn cancel(&mut self) -> Option<Job> {
        let running = self.running.take();
        let job = self.queue.pop_front();
        running?.task.abort();
        job
    }

    /// Keeps what has failed as long as its message is there. `others` tells whether the message has
    /// been about others as well.
    pub fn keep_failed(&mut self, kind: ToastKind, job: Job, others: bool) {
        if !others {
            self.failed.retain(|failed| failed.0 != kind);
        }
        self.failed.push((kind, job));
    }

    pub fn take_failed(&mut self, kind: ToastKind) -> Vec<Job> {
        let mut jobs = Vec::new();
        self.failed.retain(|failed| {
            if failed.0 == kind {
                jobs.push(failed.1.clone());
            }
            failed.0 != kind
        });
        jobs
    }

    /// Forgets everything.
    pub fn clear(&mut self) {
        self.pause();
        self.failed.clear();
        self.queue.clear();
    }

    pub fn shown(&self) -> Option<Shown<'_>> {
        let job = self.queue.front()?;
        let (mut percent, mut done, mut step) = (-1, 0, 0);
        if let Some(running) = &self.running {
            done = running.progress.done.load(Ordering::Relaxed);
            step = running.progress.step.load(Ordering::Relaxed);
            let total = running.progress.total.load(Ordering::Relaxed);
            // A file that grows meanwhile would come to more.
            if let Some(share) = done.saturating_mul(100).checked_div(total) {
                percent = share.min(100) as i32;
            }
        }
        Some(Shown {
            job,
            percent,
            done,
            step,
            waiting: self.queue.len() - 1,
        })
    }

    pub fn jobs(&self) -> impl Iterator<Item = &Job> {
        self.queue.iter()
    }

    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    /// Whether the Minecraft in this folder is being updated or copied, or will be.
    pub fn is_about(&self, folder: &str) -> bool {
        let is_it = |job: &Job| matches!(job, Job::Update { to: one, .. } | Job::BackUp { of: one } if one.folder == folder);
        self.queue.iter().any(is_it)
    }

    /// The Minecraft that has been stopped to update it.
    pub fn stopped(&self) -> Option<&Minecraft> {
        let shown = self.shown()?;
        let stopped = [Step::Stop, Step::Copy].map(|step| step as u32);
        match shown.job {
            Job::Update { to, .. } if stopped.contains(&shown.step) => Some(to)
                .filter(|to| to.state != minecraft::State::Off)
                .map(|to| &**to),
            _ => None,
        }
    }

    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }
}

/// The downloads folder of Windows, or `INKEEPER_DOWNLOADS` in tests.
pub fn standard_folder() -> PathBuf {
    std::env::var_os("INKEEPER_DOWNLOADS")
        .map(PathBuf::from)
        .or_else(dirs::download_dir)
        .unwrap_or_else(|| std::env::home_dir().unwrap_or_default().join("Downloads"))
}

/// Opens the Explorer of Windows with this file chosen.
#[cfg(windows)]
pub fn show_in_explorer(path: &Path) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    // Explorer reads its line in its own way. A name in Windows cannot contain a quotation mark.
    std::process::Command::new("explorer.exe")
        .raw_arg(format!("/select,\"{}\"", path.display()))
        .spawn()
        .map(drop)
}

/// Elsewhere, which is only for development, the folder has to do.
#[cfg(not(windows))]
pub fn show_in_explorer(path: &Path) -> std::io::Result<()> {
    std::process::Command::new("xdg-open")
        .arg(path.parent().unwrap_or(path))
        .spawn()
        .map(drop)
}
