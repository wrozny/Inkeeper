//! What is being copied to this computer: one thing at a time, the others wait.

use inkeeper_core::{files::Entry, transfer::Progress};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering},
};
use tokio::task::AbortHandle;

#[derive(Clone)]
pub struct Download {
    pub path: Vec<u8>,
    pub entry: Entry,
}

struct Running {
    number: u64,
    progress: Arc<Progress>,
    task: AbortHandle,
}

#[derive(Default)]
pub struct Downloads {
    /// The first one is the one that runs, if any does.
    queue: VecDeque<Download>,
    running: Option<Running>,
    last: u64,
    /// For the button that tries again.
    pub failed: Option<Download>,
    /// For the button that shows it.
    pub finished: Option<PathBuf>,
}

impl Downloads {
    pub fn add(&mut self, download: Download) {
        self.queue.push_back(download);
    }

    /// The next one to start, unless something runs already.
    pub fn next(&self) -> Option<(u64, Download)> {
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
    pub fn ended(&mut self, number: u64) -> Option<Download> {
        self.running.take_if(|running| running.number == number)?;
        self.queue.pop_front()
    }

    /// Stops the one that runs. It stays the first and starts again from its beginning.
    pub fn pause(&mut self) {
        if let Some(running) = self.running.take() {
            running.task.abort();
        }
    }

    pub fn cancel(&mut self) {
        self.pause();
        self.queue.pop_front();
    }

    /// Forgets everything and tells whether something was unfinished.
    pub fn clear(&mut self) -> bool {
        self.pause();
        self.failed = None;
        let unfinished = !self.queue.is_empty();
        self.queue.clear();
        unfinished
    }

    /// The first one, how much of it is here in percent, and how many wait behind it. The share is
    /// -1 as long as it is unknown.
    pub fn shown(&self) -> Option<(&Download, i32, usize)> {
        let first = self.queue.front()?;
        let percent = self.running.as_ref().map_or(-1, |running| {
            let done = running.progress.done.load(Ordering::Relaxed);
            match running.progress.total.load(Ordering::Relaxed) {
                0 => -1,
                // A file that grows meanwhile would come to more.
                total => (done.saturating_mul(100) / total).min(100) as i32,
            }
        });
        Some((first, percent, self.queue.len() - 1))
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
pub fn show_in_explorer(path: &Path) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    // Explorer reads its line in its own way. A name in Windows cannot contain a quotation mark.
    std::process::Command::new("explorer.exe")
        .raw_arg(format!("/select,\"{}\"", path.display()))
        .spawn()
        .map(drop)
}
