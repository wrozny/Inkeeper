//! Work with the files of the server: downloads, uploads, deleting and unpacking.

use super::Shell;
use crate::{
    ToastKind, ToastRow, WorkInfo, link,
    toasts::first_lines,
    tree::{readable, size},
    with_shell,
    work::{Job, Outcome, Then},
};
use inkeeper_core::{
    arrange::{NotCopied, is_inside},
    extract::{self, Failure},
    files::{Entry, Problem, split},
    key_files,
    pack::Kind,
    remove,
    setups::minecraft::Failure as NotSetUp,
    transfer::{self, Progress},
    upload::{self, Taken},
};
use slint::TimerMode;
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

impl Shell {
    /// The files an action is for, when the menu of this one was used.
    pub(super) fn target_files(&self, id: u32) -> Vec<(Vec<u8>, Entry)> {
        let ids = self.tree.targets(id).into_iter();
        ids.filter_map(|id| self.tree.file(id)).collect()
    }

    /// Their whole paths, to be copied. As they are: whoever takes them knows how to quote them.
    pub fn paths_of(&self, id: u32) -> String {
        let files = self.target_files(id).into_iter();
        let paths = files.map(|(path, _)| String::from_utf8_lossy(&path).into_owned());
        paths.collect::<Vec<_>>().join("\n")
    }

    pub fn download_files(&mut self, id: u32) {
        for (path, entry) in self.target_files(id) {
            if !entry.special {
                self.work.add(Job::Download {
                    path,
                    entry,
                    to: None,
                    zip: false,
                });
            }
        }
        self.next_job();
    }

    pub fn remove_files(&mut self, id: u32) {
        for (path, entry) in self.target_files(id) {
            self.work.add(Job::Remove { path, entry });
        }
        self.next_job();
    }

    /// Unpacks an archive into its folder or into a new one beside it.
    pub fn extract_file(&mut self, id: u32, own_folder: bool) {
        if let Some((path, _)) = self.tree.file(id) {
            let folder = (!own_folder).then(|| split(&path).0.to_vec());
            self.start(Job::Extract { path, folder });
        }
    }

    pub fn pack_files(&mut self, id: u32, tar: bool) {
        let files = self.target_files(id).into_iter();
        let paths: Vec<_> = files.map(|file| file.0).collect();
        let Some(first) = paths.first() else {
            return;
        };
        // Into the folder that has all of them, also those that are deeper in it.
        let (mut folder, name) = split(first);
        while !paths.iter().all(|path| is_inside(path, folder)) {
            folder = split(folder).0;
        }
        let kind = if tar { Kind::TarGz } else { Kind::Zip };
        // Several get the name of the folder they are in.
        let name = match (paths.len(), split(folder).1) {
            (1, _) | (_, b"") => name,
            (_, folder) => folder,
        };
        let mut names = Vec::new();
        for path in &paths {
            let inner = path.strip_prefix(folder).unwrap_or(path);
            names.push(inner.strip_prefix(b"/").unwrap_or(inner).to_vec());
        }
        self.start(Job::Pack {
            name: [name, kind.ending().as_bytes()].concat(),
            folder: folder.to_vec(),
            names,
            kind,
        });
    }

    /// Copies files and folders of this computer into a folder.
    pub fn upload_files(&mut self, id: u32, from: Vec<PathBuf>, taken: Taken) {
        self.tree.open(id);
        let Some((folder, _)) = self.tree.file(id) else {
            return;
        };
        self.upload_into(&folder, from, taken);
    }

    pub(super) fn upload_into(&mut self, folder: &[u8], from: Vec<PathBuf>, taken: Taken) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let now = now.as_millis() as u64;
        for (place, from) in from.into_iter().enumerate() {
            self.work.add(Job::Upload {
                from,
                folder: folder.to_vec(),
                number: now + place as u64,
                taken,
            });
        }
        self.next_job();
    }

    /// Lets the user choose what to upload, for those who do not drag it here.
    pub fn pick_uploads(&mut self, id: u32, folders: bool) {
        self.pick(rfd::FileDialog::new(), folders, move |shell, picked| {
            shell.bring(id, picked, false);
        });
    }

    /// Opens a dialog of Windows for several files, or folders.
    pub(super) fn pick(
        &mut self,
        dialog: rfd::FileDialog,
        folders: bool,
        then: impl FnOnce(&mut Self, Vec<PathBuf>) + Send + 'static,
    ) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        // The dialog of Windows cannot be driven by a test.
        #[cfg(feature = "test-driver")]
        if let Some(picks) = std::env::var_os("INKEEPER_PICKS").filter(|picks| !picks.is_empty()) {
            return then(self, std::env::split_paths(&picks).collect());
        }
        let dialog = dialog.set_parent(&slint::ComponentHandle::window(&app).window_handle());
        // The dialog runs its own message loop, so it gets its own thread.
        std::thread::spawn(move || {
            let picked = if folders {
                dialog.pick_folders()
            } else {
                dialog.pick_files()
            };
            if let Some(picked) = picked {
                let _ =
                    slint::invoke_from_event_loop(move || with_shell(|shell| then(shell, picked)));
            }
        });
    }

    pub(super) fn start(&mut self, job: Job) {
        self.work.add(job);
        self.next_job();
    }

    pub(super) fn try_again(&mut self, kind: ToastKind) {
        for job in self.work.take_failed(kind) {
            self.work.add(job);
        }
        self.next_job();
    }

    /// Tells what went wrong and keeps the job for another attempt. Several of a kind share a message.
    pub(super) fn show_failed(&mut self, row: ToastRow, job: Job) {
        let others = self.toasts.shows(row.kind);
        self.work.keep_failed(row.kind, job, others);
        self.toasts.pile(row);
    }

    pub fn cancel_work(&mut self) {
        let stopped = self.work.stopped().map(|one| one.folder.clone());
        let cancelled = self.work.cancel();
        if let (
            Some(Job::Upload {
                from,
                folder,
                number,
                ..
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
        // Players were there before the update.
        if let Some(folder) = stopped {
            self.restart_setup(folder);
        }
        self.next_job();
    }

    /// Everything goes on once there is a connection again.
    pub(super) fn pause_work(&mut self) {
        if let Some(job) = self.work.pause() {
            let kind = match job {
                Job::Copy { .. } | Job::BackUp { .. } => ToastKind::CopyStopped,
                Job::Pack { .. } => ToastKind::PackStopped,
                Job::Install { .. } => ToastKind::InstallStopped,
                Job::SetUp { .. } | Job::AddMod { .. } => ToastKind::SetupStopped,
                Job::Update { .. } => ToastKind::UpdateStopped,
                _ => ToastKind::ExtractStopped,
            };
            let row = ToastRow {
                kind,
                detail: readable(&job.path()).into(),
                ..Default::default()
            };
            self.show_failed(row, job);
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
        // The answer may be that a program has to be installed first.
        let outcome = match outcome {
            Outcome::Extracted(Err(Failure::ToolMissing(tool)))
            | Outcome::Packed(Err(Failure::ToolMissing(tool))) => {
                self.ask_install(tool, Then::Work(job));
                return self.next_job();
            }
            Outcome::Installed(result) => {
                self.installed(result, job);
                return self.next_job();
            }
            Outcome::BackedUp(result) => {
                self.backed_up(result, job);
                return self.next_job();
            }
            Outcome::SetUp(Err(NotSetUp::ToolMissing(tool)))
            | Outcome::Updated(Err(NotSetUp::ToolMissing(tool))) => {
                self.ask_install(tool, Then::Work(job));
                return self.next_job();
            }
            outcome => outcome,
        };
        let path = readable(&job.path());
        let uploaded = match &job {
            Job::Upload { folder, .. } => Some(folder.clone()),
            _ => None,
        };
        let sets_up = matches!(
            outcome,
            Outcome::SetUp(_) | Outcome::Updated(_) | Outcome::ModAdded(_)
        );
        if !matches!(outcome, Outcome::Downloaded(_)) {
            self.refresh_files();
        }
        let mut count = match &outcome {
            Outcome::Removed(Err(remove::Failure::Left { count, .. })) => *count,
            _ => 0,
        };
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
                count = sent.skipped.len();
                let names = first_lines(&sent.skipped.join("\n"));
                (count > 0).then_some((ToastKind::UploadedPartly, names))
            }
            Outcome::Copied(Ok(path)) => {
                self.awaited = Some(path);
                None
            }
            Outcome::Extracted(Ok(_)) => None,
            Outcome::Removed(Ok(())) => {
                self.text_is_gone(&job.path());
                None
            }
            Outcome::Packed(Ok(packed)) => {
                (packed.skipped > 0).then(|| (ToastKind::PackedPartly, packed.skipped.to_string()))
            }
            Outcome::Downloaded(Err(failure)) => Some(not_downloaded(failure, path)),
            Outcome::Uploaded(Err(failure)) => Some(not_uploaded(failure, &job, path)),
            Outcome::Removed(Err(failure)) => Some(not_removed(failure, path)),
            Outcome::Copied(Err(failure)) => Some(not_copied(failure, &job, path)),
            Outcome::Extracted(Err(failure)) => Some(not_extracted(failure, path)),
            Outcome::Packed(Err(failure)) => Some(not_packed(failure, path)),
            Outcome::SetUp(Ok(made)) => Some((ToastKind::SetupDone, made.about.name)),
            Outcome::ModAdded(Ok(files)) if files.is_empty() => Some((ToastKind::ModThere, path)),
            Outcome::ModAdded(Ok(files)) => Some((ToastKind::ModsAdded, files.join("\n"))),
            Outcome::Updated(Ok(updated)) => {
                if let Job::Update { to, .. } = &job {
                    self.setup_changed(&to.folder, updated.about);
                }
                if let Some(reason) = updated.failed_start {
                    self.toasts.show(ToastKind::SwitchFailed, reason);
                }
                if !updated.kept.is_empty() {
                    let files = first_lines(&updated.kept.join("\n"));
                    self.toasts.show(ToastKind::UpdateKept, files);
                }
                Some((ToastKind::SetupUpdated, updated.backup))
            }
            Outcome::SetUp(Err(failure))
            | Outcome::Updated(Err(failure))
            | Outcome::ModAdded(Err(failure)) => Some(not_set_up(failure, path)),
            Outcome::Installed(_) | Outcome::BackedUp(_) => unreachable!("done above"),
        };
        if let Some((kind, detail)) = message {
            let row = ToastRow {
                kind,
                detail: detail.into(),
                count: count as i32,
                updating: matches!(job, Job::Update { .. }),
                ..Default::default()
            };
            if !matches!(
                kind,
                ToastKind::Downloaded
                    | ToastKind::DownloadedPartly
                    | ToastKind::UploadedPartly
                    | ToastKind::PackedPartly
                    | ToastKind::SetupDone
                    | ToastKind::SetupUpdated
                    | ToastKind::ModThere
                    | ToastKind::ModsAdded
            ) {
                self.show_failed(row, job);
            } else if kind == ToastKind::UploadedPartly {
                self.toasts.pile(row);
            } else {
                self.toasts.add(row);
            }
        }
        if let Some(folder) = uploaded {
            self.uploaded_to(&folder);
        }
        if sets_up {
            self.look_again_at_setups();
        }
        self.next_job();
    }

    pub(super) fn show_work(&self) {
        let info = self.work.shown().map(|shown| WorkInfo {
            kind: shown.job.kind(),
            name: readable(&shown.job.name()).into(),
            percent: shown.percent,
            // How large a zip gets is only known at its end.
            amount: if shown.percent < 0 && shown.done > 0 {
                size(shown.done).into()
            } else {
                "".into()
            },
            count: shown.done.min(i32::MAX as u64) as i32,
            step: shown.step as i32,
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
        Failure::Server(Problem::Denied) => {
            let name = readable(&job.name());
            (ToastKind::UploadDenied, format!("{folder}\n{name}"))
        }
        Failure::Server(Problem::Missing) => (ToastKind::UploadMissing, folder),
        Failure::DiskFull => (ToastKind::ServerFull, path),
        Failure::Server(Problem::Other(reason) | Problem::Gone(reason))
        | Failure::Unreadable(reason) => (ToastKind::UploadFailed, with_reason(&path, &reason)),
    }
}

fn not_set_up(failure: NotSetUp, name: String) -> Message {
    match failure {
        NotSetUp::Offline(_) => (ToastKind::SetupOffline, name),
        NotSetUp::Key => (ToastKind::SetupKey, name),
        NotSetUp::Processor(processor) => (ToastKind::SetupProcessor, processor),
        NotSetUp::NoVersion => (ToastKind::SetupNoVersion, name),
        NotSetUp::Blocked(names) => (ToastKind::SetupBlocked, names.join("\n")),
        NotSetUp::DiskFull => (ToastKind::SetupFull, name),
        // Only the options can end with this one.
        NotSetUp::PortTaken => (ToastKind::SetupFailed, name),
        NotSetUp::Download(reason) => (ToastKind::SetupDownload, with_reason(&name, &reason)),
        NotSetUp::Other(reason) | NotSetUp::ToolMissing(reason) | NotSetUp::Gone(reason) => {
            (ToastKind::SetupFailed, with_reason(&name, &reason))
        }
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

fn not_copied(failure: NotCopied, job: &Job, path: String) -> Message {
    match failure {
        NotCopied::Missing(path) => (ToastKind::ChangeMissing, readable(&path)),
        NotCopied::Inside(path) => (ToastKind::MoveInside, readable(&path)),
        NotCopied::Denied => {
            let folder = match job {
                Job::Copy { folder, .. } => readable(folder),
                _ => String::new(),
            };
            (ToastKind::CopyDenied, format!("{path}\n{folder}"))
        }
        NotCopied::DiskFull => (ToastKind::ServerFull, path),
        NotCopied::Other(reason) | NotCopied::Gone(reason) => {
            (ToastKind::CopyFailed, with_reason(&path, &reason))
        }
    }
}

fn not_extracted(failure: extract::Failure, path: String) -> Message {
    use extract::Failure;
    match failure {
        Failure::Denied => (ToastKind::ExtractDenied, path),
        Failure::Password => (ToastKind::ExtractPassword, path),
        Failure::DiskFull => (ToastKind::ServerFull, path),
        // Asked about before.
        Failure::ToolMissing(reason) | Failure::Other(reason) | Failure::Gone(reason) => {
            (ToastKind::ExtractFailed, with_reason(&path, &reason))
        }
    }
}

fn not_packed(failure: extract::Failure, path: String) -> Message {
    use extract::Failure;
    match failure {
        Failure::Denied => (ToastKind::PackDenied, path),
        Failure::DiskFull => (ToastKind::ServerFull, path),
        Failure::Password => (ToastKind::PackFailed, path),
        Failure::ToolMissing(reason) | Failure::Other(reason) | Failure::Gone(reason) => {
            (ToastKind::PackFailed, with_reason(&path, &reason))
        }
    }
}
