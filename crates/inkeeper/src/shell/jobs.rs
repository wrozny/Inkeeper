//! Work with the files of the server: downloads, uploads, deleting and unpacking.

use super::Shell;
use crate::{
    ToastKind, WorkInfo, link,
    tree::readable,
    with_shell,
    work::{Job, Outcome},
};
use inkeeper_core::{
    extract, files::Problem, key_files, remove, transfer, transfer::Progress, upload,
};
use slint::TimerMode;
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

impl Shell {
    pub fn download_file(&mut self, id: u32) {
        if let Some((path, entry)) = self.tree.file(id) {
            self.start(Job::Download { path, entry });
        }
    }

    pub fn remove_file(&mut self, id: u32) {
        if let Some((path, entry)) = self.tree.file(id) {
            self.start(Job::Remove { path, entry });
        }
    }

    pub fn extract_file(&mut self, id: u32) {
        if let Some((path, _)) = self.tree.file(id) {
            self.start(Job::Extract { path });
        }
    }

    /// Copies files and folders of this computer into a folder, or into the one a file is in.
    pub fn upload_files(&mut self, id: u32, from: Vec<PathBuf>) {
        let Some(folder) = self.tree.folder_of(id) else {
            return;
        };
        self.tree.open(folder);
        let Some((folder, _)) = self.tree.file(folder) else {
            return;
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        for (place, from) in from.into_iter().enumerate() {
            self.work.add(Job::Upload {
                from,
                folder: folder.clone(),
                number: now.as_millis() as u64 + place as u64,
            });
        }
        self.next_job();
    }

    /// Files of Windows are above the window. They go into the folder that is below them, or else
    /// into the chosen one. The tree shows which one it is.
    pub fn drag_over(&mut self, id: u32) {
        let id = match id {
            0 => self.tree.selected().map_or(0, |about| about.id),
            id => id,
        };
        let connected = self.connection.is_some() && self.files.is_some();
        let folder = self.tree.folder_of(id).filter(|_| connected);
        self.state(|state| state.set_drop_target(folder.unwrap_or(0) as i32));
    }

    pub fn drag_ended(&mut self) {
        self.state(|state| state.set_drop_target(0));
    }

    pub fn drop_files(&mut self, from: Vec<PathBuf>) {
        let mut folder = 0;
        self.state(|state| folder = state.get_drop_target());
        self.drag_ended();
        if folder != 0 {
            self.upload_files(folder as u32, from);
        }
    }

    /// Offers a file or a folder to the other windows.
    #[cfg(windows)]
    pub fn drag_file(&mut self, id: u32) {
        if let (Some(connection), Some((path, entry))) = (&self.connection, self.tree.file(id)) {
            crate::drag_out::start(crate::drag_out::Source {
                runtime: self.link.handle(),
                connection: connection.clone(),
                path,
                entry,
            });
        }
    }

    /// Lets the user choose what to upload, for those who do not drag it here.
    pub fn pick_uploads(&mut self, id: u32, folders: bool) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        // The dialog of Windows cannot be driven by a test.
        #[cfg(feature = "test-driver")]
        if let Some(picks) = std::env::var_os("INKEEPER_PICKS").filter(|picks| !picks.is_empty()) {
            return self.upload_files(id, std::env::split_paths(&picks).collect());
        }
        let dialog = rfd::FileDialog::new()
            .set_parent(&slint::ComponentHandle::window(&app).window_handle());
        // The dialog runs its own message loop, so it gets its own thread.
        std::thread::spawn(move || {
            let picked = if folders {
                dialog.pick_folders()
            } else {
                dialog.pick_files()
            };
            if let Some(picked) = picked {
                let _ = slint::invoke_from_event_loop(move || {
                    with_shell(|shell| shell.upload_files(id, picked))
                });
            }
        });
    }

    fn start(&mut self, job: Job) {
        self.work.add(job);
        self.next_job();
    }

    pub(super) fn try_again(&mut self) {
        if let Some(job) = self.work.failed.take() {
            self.start(job);
        }
    }

    pub fn cancel_work(&mut self) {
        let cancelled = self.work.cancel();
        if let (
            Some(Job::Upload {
                from,
                folder,
                number,
            }),
            Some(connection),
        ) = (&cancelled, &self.connection)
        {
            let draft = upload::draft(from, folder, *number);
            self.link.discard(connection.clone(), draft);
        }
        // Part of a folder may be deleted already.
        if let Some(Job::Remove { .. }) = cancelled {
            self.refresh_files();
        }
        self.next_job();
    }

    /// Everything goes on once there is a connection again.
    pub(super) fn pause_work(&mut self) {
        if let Some(job) = self.work.pause() {
            self.toasts
                .show(ToastKind::ExtractStopped, readable(&job.path()));
            self.work.failed = Some(job);
        }
        self.show_work();
    }

    /// Starts the next one, if nothing runs. Without a connection it waits for the next.
    pub(super) fn next_job(&mut self) {
        if let (Some(connection), Some((number, job))) = (&self.connection, self.work.next()) {
            let progress = Arc::new(Progress::default());
            let task = self.link.work(
                connection.clone(),
                number,
                job,
                self.downloads_folder(),
                progress.clone(),
            );
            self.work.started(number, progress, task);
        }
        self.show_work();
    }

    pub(super) fn worked(&mut self, number: u64, outcome: Outcome) {
        // It goes on once the connection is back.
        if link::is_gone(&outcome) && self.connection.as_ref().is_none_or(|c| c.is_over()) {
            return;
        }
        let Some(job) = self.work.ended(number) else {
            return;
        };
        let path = readable(&job.path());
        if !matches!(outcome, Outcome::Downloaded(_)) {
            self.refresh_files();
        }
        let message = match outcome {
            Outcome::Downloaded(Ok(copied)) => {
                let shown = key_files::shown_path(&copied.path);
                self.work.finished = Some(copied.path);
                Some(match copied.skipped {
                    0 => (ToastKind::Downloaded, shown),
                    skipped => (ToastKind::DownloadedPartly, skipped.to_string()),
                })
            }
            // What is new or gone shows in the tree.
            Outcome::Uploaded(Ok(sent)) => {
                (sent.skipped > 0).then(|| (ToastKind::UploadedPartly, sent.skipped.to_string()))
            }
            Outcome::Removed(Ok(())) | Outcome::Extracted(Ok(_)) => None,
            Outcome::Downloaded(Err(failure)) => Some(not_downloaded(failure, path)),
            Outcome::Uploaded(Err(failure)) => Some(not_uploaded(failure, &job, path)),
            Outcome::Removed(Err(failure)) => Some(not_removed(failure, path)),
            Outcome::Extracted(Err(failure)) => Some(not_extracted(failure, path)),
        };
        if let Some((kind, detail)) = message {
            if !matches!(
                kind,
                ToastKind::Downloaded | ToastKind::DownloadedPartly | ToastKind::UploadedPartly
            ) {
                self.work.failed = Some(job);
            }
            self.toasts.show(kind, detail);
        }
        self.next_job();
    }

    pub(super) fn show_work(&self) {
        let info = self.work.shown().map(|shown| WorkInfo {
            kind: shown.job.kind(),
            name: readable(&shown.job.name()).into(),
            percent: shown.percent,
            count: shown.done.min(i32::MAX as u64) as i32,
            waiting: shown.waiting as i32,
            running: self.work.is_running(),
        });
        self.state(|state| state.set_work(info.unwrap_or_default()));
        if !self.work.is_running() {
            self.progress.stop();
        } else if !self.progress.running() {
            let often = Duration::from_millis(200);
            self.progress.start(TimerMode::Repeated, often, || {
                with_shell(|shell| shell.show_work())
            });
        }
    }
}

type Message = (ToastKind, String);

fn with_reason(path: &str, reason: &str) -> String {
    format!("{path}\n{reason}").trim_end().to_owned()
}

fn not_downloaded(failure: transfer::Failure, path: String) -> Message {
    use transfer::Failure;
    match failure {
        Failure::Server(Problem::Denied) => (ToastKind::DownloadDenied, path),
        Failure::Server(Problem::Missing) => (ToastKind::DownloadMissing, path),
        Failure::DiskFull => (ToastKind::DiskFull, path),
        Failure::Server(Problem::Other(reason) | Problem::Gone(reason)) | Failure::Disk(reason) => {
            (ToastKind::DownloadFailed, with_reason(&path, &reason))
        }
        // Not offered for these; it has changed since the folder was read.
        Failure::NoContent => (ToastKind::DownloadFailed, path),
    }
}

fn not_uploaded(failure: upload::Failure, job: &Job, path: String) -> Message {
    use upload::Failure;
    let folder = match job {
        Job::Upload { folder, .. } => readable(folder),
        _ => String::new(),
    };
    match failure {
        Failure::Server(Problem::Denied) => (ToastKind::UploadDenied, folder),
        Failure::Server(Problem::Missing) => (ToastKind::UploadMissing, folder),
        Failure::DiskFull => (ToastKind::ServerFull, path),
        Failure::Server(Problem::Other(reason) | Problem::Gone(reason))
        | Failure::Unreadable(reason) => (ToastKind::UploadFailed, with_reason(&path, &reason)),
    }
}

fn not_removed(failure: remove::Failure, path: String) -> Message {
    use remove::Failure;
    match failure {
        Failure::Protected => (ToastKind::RemoveProtected, path),
        Failure::Left {
            path,
            problem: Problem::Denied,
            ..
        } => (ToastKind::RemoveDenied, readable(&path)),
        Failure::Left {
            path,
            problem: Problem::Other(reason) | Problem::Gone(reason),
            ..
        } => (
            ToastKind::RemoveFailed,
            with_reason(&readable(&path), &reason),
        ),
        Failure::Left { path, .. } => (ToastKind::RemoveFailed, readable(&path)),
        Failure::Gone(reason) => (ToastKind::RemoveFailed, with_reason(&path, &reason)),
    }
}

fn not_extracted(failure: extract::Failure, path: String) -> Message {
    use extract::Failure;
    match failure {
        Failure::Denied => (ToastKind::ExtractDenied, path),
        Failure::Password => (ToastKind::ExtractPassword, path),
        Failure::DiskFull => (ToastKind::ServerFull, path),
        Failure::ToolMissing(tool) => (ToastKind::ExtractToolMissing, tool),
        Failure::Other(reason) | Failure::Gone(reason) => {
            (ToastKind::ExtractFailed, with_reason(&path, &reason))
        }
    }
}
