//! Packs files and folders: on the server itself, or on the way between it and this computer. A
//! folder with many small files travels much faster as one.

use crate::{
    command::{self, HELPERS, LIMIT},
    connection::Connection,
    extract::{self, after, failure},
    files::{self, Entry, Files, Problem},
    stream,
    transfer::{self, Copied, Progress, local_name},
    upload::{self, Sent, Taken, shown_name, upload},
};
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
use tokio::task::block_in_place;
use zip::{
    CompressionMethod, ZipWriter,
    write::{ExtendedFileOptions, FileOptions},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Zip,
    /// Keeps owners, rights and links, as Linux needs them.
    TarGz,
}

impl Kind {
    pub fn ending(self) -> &'static str {
        match self {
            Self::Zip => ".zip",
            Self::TarGz => ".tar.gz",
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct Packed {
    pub path: Vec<u8>,
    /// Files that could not be read, special files and, in a zip, links to folders.
    pub skipped: usize,
}

/// Packs names of the folder to `out`. A zip gets what links lead to, because Windows has no use for
/// the links themselves.
const PACK: &str = r#"
how=$1 name=$2 folder=$3
shift 3
has() { command -v "$1" >/dev/null 2>&1; }
missing() { echo "$1" >&2; exit 90; }
case $how in
zip) if has python3; then how=python; elif ! has zip; then missing zip; fi ;;
tar) has tar || missing tar; has gzip || missing gzip ;;
esac
cd -- "$folder" || { echo "Permission denied" >&2; exit 1; }
"#;

/// Files without permission are left out. Zip says 18 then, tar 2, or 1 when a file has changed.
const PACK_ALL: &str = r#"
pack() {
  case $how in
  python) exec python3 -I -X utf8 -c "$PYTHON" "$@" < /dev/null ;;
  zip) for one; do
      find "./$one" \( -type d -o -type f -o -type l -exec test -f {} \; \) -print
    done | zip -q - -@ &
    ended $!
    [ $status = 18 ] && status=0 ;;
  tar) log=$(mktemp) || return 1
    tar -czf - -- "$@" 2> "$log" < /dev/null &
    ended $!
    cat "$log" >&2
    [ $status = 2 ] && grep -q "ermission denied" "$log" && ! grep -qi "no space\|quota\|write error" "$log" && status=0
    [ $status = 1 ] && status=0
    rm -f "$log" ;;
  esac
  return $status
}
# Waits for a program, which ends together with this one.
ended() {
  trap "kill $1" TERM
  wait $1
  status=$?
}
"#;

const PYTHON: &str = r#"
import os, sys, zipfile
skipped = 0
def lost(error):
    global skipped
    skipped += 1
def text(path):
    return os.fsencode(path).decode("utf-8", "replace")
old = {} if sys.version_info < (3, 8) else {"strict_timestamps": False}
with zipfile.ZipFile(sys.stdout.buffer, "w", zipfile.ZIP_DEFLATED, **old) as archive:
    def add(path):
        try:
            archive.write(path, text(path))
        except (OSError, ValueError) as error:
            if isinstance(error, BrokenPipeError) or getattr(error, "errno", 0) in (28, 122):
                raise
            lost(error)
    for name in sys.argv[1:]:
        if not os.path.isdir(name):
            add(name) if os.path.isfile(name) else lost(None)
            continue
        for folder, folders, names in os.walk(name, onerror=lost):
            add(folder)
            for one in list(folders):
                if os.path.islink(os.path.join(folder, one)):
                    folders.remove(one)
                    lost(None)
            for one in names:
                path = os.path.join(folder, one)
                add(path) if os.path.isfile(path) else lost(None)
sys.stderr.write("skipped:%d\n" % skipped)
"#;

/// Makes the archive in the folder, under a name that is free.
const HERE: &str = r#"
draft=./.$$.inkeeper-part
(set -C; : > "$draft") 2>/dev/null || { echo "Permission denied" >&2; exit 1; }
to_draft() { pack "$@" > "$draft"; }
watched to_draft "$@" || { status=$?; rm -f "$draft"; exit $status; }
free "$folder" "$name" file
mv "$draft" "$place" && printf "packed:%s" "$place"
"#;

const STREAM: &str = r#"
watched pack "$@"
"#;

fn script(rest: &str) -> String {
    let python = format!("PYTHON='{PYTHON}'\n");
    [PACK, HELPERS, &python, PACK_ALL, rest].concat()
}

/// How much a script has left out.
fn left_out(errors: &[u8]) -> usize {
    let said = String::from_utf8_lossy(errors);
    let known = said.lines().find_map(|line| line.strip_prefix("skipped:"));
    known
        .and_then(|count| count.trim().parse().ok())
        .unwrap_or_else(|| {
            let unread = |line: &&str| {
                line.starts_with("find: ")
                    || line.contains("could not open for reading")
                    || line.contains("Cannot open: Permission denied")
            };
            said.lines().filter(unread).count()
        })
}

/// Packs files of one folder into a new archive in it.
pub async fn pack(
    connection: &Connection,
    folder: &[u8],
    names: &[Vec<u8>],
    name: &[u8],
    kind: Kind,
) -> Result<Packed, extract::Failure> {
    let how: &[u8] = match kind {
        Kind::Zip => b"zip",
        Kind::TarGz => b"tar",
    };
    let mut words = vec![how, name, folder];
    words.extend(names.iter().map(Vec::as_slice));
    let line = command::script(&script(HERE), &words);
    let output = command::run(connection, &line, None, LIMIT)
        .await
        .map_err(|error| extract::Failure::Gone(error.to_string()))?;
    match (output.status, after(&output.out, b"packed:")) {
        (Some(0), Some(path)) => Ok(Packed {
            path: path.to_vec(),
            skipped: left_out(&output.errors),
        }),
        _ => Err(failure(output.status, &output.errors)),
    }
}

/// Counts what goes through, and keeps the reason when it cannot.
struct Counted<'a, W> {
    to: W,
    progress: &'a Progress,
    error: Option<io::Error>,
}

impl<W: Write> Write for Counted<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.to.write(bytes);
        match &written {
            Ok(count) => {
                let count = *count as u64;
                self.progress.done.fetch_add(count, Ordering::Relaxed);
            }
            Err(error) => {
                let same = io::Error::new(error.kind(), error.to_string());
                self.error.get_or_insert(same);
            }
        }
        written
    }

    fn flush(&mut self) -> io::Result<()> {
        self.to.flush()
    }
}

/// Writes a file or a folder of the server as a zip and tells how much was left out. The server
/// packs it, or this computer if the server cannot. Nobody knows before how large it gets. Needs a
/// runtime with several threads.
pub async fn send_zip(
    connection: &Connection,
    files: &Files,
    path: &[u8],
    entry: &Entry,
    to: impl Write + Send,
    progress: &Progress,
) -> Result<usize, transfer::Failure> {
    let (folder, name) = files::split(path);
    let line = command::script(&script(STREAM), &[b"zip", b"", folder, name]);
    let mut to = Counted {
        to,
        progress,
        error: None,
    };
    let output = command::run_into(connection, &line, &mut to).await;
    if let Some(error) = to.error {
        return Err(error.into());
    }
    let output = output.map_err(|error| Problem::Gone(error.to_string()))?;
    if output.status == Some(0) {
        return Ok(left_out(&output.errors));
    }
    let problem = match failure(output.status, &output.errors) {
        extract::Failure::ToolMissing(_) => {
            return zip_from_server(files, path, entry, to.to, progress).await;
        }
        extract::Failure::Denied => Problem::Denied,
        extract::Failure::Gone(reason) | extract::Failure::Other(reason) => Problem::Other(reason),
        other => Problem::Other(format!("{other:?}")),
    };
    Err(problem.into())
}

/// With the time of the last change in seconds since 1970, which has no time zone.
fn options(modified: Option<u32>, size: u64) -> FileOptions<'static, 'static, ExtendedFileOptions> {
    let mut options = FileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .large_file(size > 0xf000_0000);
    if let Some(time) = modified {
        let field = [&[1][..], &time.to_le_bytes()].concat();
        let _ = options.add_extra_field(0x5455, field, false);
    }
    options
}

/// Starts a file in the zip only when its content comes.
struct Lazy<'a, W: Write + io::Seek> {
    zip: &'a mut ZipWriter<W>,
    name: String,
    item: &'a stream::Item,
    started: bool,
}

impl<W: Write + io::Seek> Lazy<'_, W> {
    fn start(&mut self) -> io::Result<()> {
        if !std::mem::replace(&mut self.started, true) {
            let options = options(self.item.modified, self.item.size);
            self.zip.start_file(self.name.as_str(), options)?;
        }
        Ok(())
    }
}

impl<W: Write + io::Seek> Write for Lazy<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.start()?;
        self.zip.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Fetches every file on its own and packs it here.
async fn zip_from_server(
    files: &Files,
    path: &[u8],
    entry: &Entry,
    to: impl Write + Send,
    progress: &Progress,
) -> Result<usize, transfer::Failure> {
    let items = stream::items(files, path, entry).await?;
    let size = items.iter().map(|item| item.size).sum();
    progress.total.store(size, Ordering::Relaxed);
    let mut zip = ZipWriter::new_stream(to);
    let mut skipped = 0;
    for item in &items {
        let name = item.place.join("/");
        if item.folder {
            let made = zip.add_directory(name, options(item.modified, 0));
            made.map_err(io::Error::from)?;
            continue;
        }
        let mut file = Lazy {
            zip: &mut zip,
            name,
            item,
            started: false,
        };
        match transfer::copy(files, &item.path, item.size, &mut file, progress).await {
            Ok(()) => file.start()?,
            Err(transfer::Failure::Server(Problem::Gone(reason))) => {
                return Err(Problem::Gone(reason).into());
            }
            Err(transfer::Failure::Server(_)) => skipped += 1,
            Err(failure) => return Err(failure),
        }
    }
    zip.finish().map_err(io::Error::from)?;
    Ok(skipped)
}

/// A file among the temporary ones of this computer. It is gone when this is dropped.
struct Temporary(PathBuf);

impl Temporary {
    fn new() -> io::Result<(Self, File)> {
        static LAST: AtomicU64 = AtomicU64::new(0);
        fs::create_dir_all(folder())?;
        loop {
            let number = LAST.fetch_add(1, Ordering::Relaxed);
            let path = folder().join(format!("{}-{number}.zip", std::process::id()));
            match File::create_new(&path) {
                Ok(file) => return Ok((Self(path), file)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn folder() -> PathBuf {
    std::env::temp_dir().join("Inkeeper")
}

/// Deletes what a program that has crashed has left among the temporary files.
pub fn tidy_up() {
    for file in fs::read_dir(folder()).into_iter().flatten().flatten() {
        let changed = file.metadata().and_then(|about| about.modified());
        let age = changed.ok().and_then(|time| time.elapsed().ok());
        if age.is_some_and(|age| age.as_secs() > 24 * 60 * 60) {
            let _ = fs::remove_file(file.path());
        }
    }
}

/// Copies a folder of the server into the folder `to`, as a zip. It is made among the temporary
/// files first, so that it is complete once it is there.
pub async fn download_zip(
    connection: &Connection,
    files: &Files,
    path: &[u8],
    entry: &Entry,
    to: &Path,
    progress: &Progress,
) -> Result<Copied, transfer::Failure> {
    let (temporary, file) = Temporary::new()?;
    let skipped = {
        let mut file = io::BufWriter::new(file);
        let skipped = send_zip(connection, files, path, entry, &mut file, progress).await?;
        block_in_place(|| file.flush())?;
        skipped
    };
    let name = format!("{}.zip", local_name(files::split(path).1));
    let path = block_in_place(|| transfer::bring(&temporary.0, to, &name))?;
    Ok(Copied { path, skipped })
}

/// Copies a file or a folder of this computer into a folder of the server. A folder travels as a
/// zip, which the server unpacks, or file by file if it cannot.
pub async fn upload_packed(
    connection: &Connection,
    files: &Files,
    from: &Path,
    folder: &[u8],
    number: u64,
    taken: Taken,
    progress: &Progress,
) -> Result<Sent, upload::Failure> {
    if !from.is_dir() || !extract::can_unzip(connection).await {
        return upload(files, from, folder, number, taken, progress).await;
    }
    let (temporary, file) = Temporary::new().map_err(upload::unreadable)?;
    let mut skipped = zip_here(from, file).await.map_err(upload::unreadable)?;
    let draft = upload::draft(from, folder, number);
    upload::discard(files, &draft).await?;
    // To replace files it is unpacked beside them first.
    let replaces = taken == Taken::Replace;
    let (zip, place) = if replaces {
        files.make_folder(&draft).await?;
        (files::join(&draft, b"zip"), draft.as_slice())
    } else {
        (draft.clone(), folder)
    };
    let unpacked = match upload::send(files, &temporary.0, folder, &zip, progress).await {
        Ok(()) => extract::extract_zip(connection, &zip, place).await,
        Err(failure) => {
            let _ = upload::discard(files, &draft).await;
            return Err(failure);
        }
    };
    let mut settled = Ok(());
    let unpacked = match unpacked {
        Ok(path) if replaces => {
            let name = upload::name(from);
            let put = upload::put_over(files, &path, folder, &name, false, &mut skipped);
            Ok(put.await.unwrap_or_else(|problem| {
                settled = Err(problem);
                Vec::new()
            }))
        }
        unpacked => unpacked,
    };
    let _ = upload::discard(files, &draft).await;
    settled?;
    match unpacked {
        Ok(path) => Ok(Sent { path, skipped }),
        Err(extract::Failure::Denied) => Err(Problem::Denied.into()),
        Err(extract::Failure::DiskFull) => Err(upload::Failure::DiskFull),
        Err(extract::Failure::Gone(reason)) => Err(Problem::Gone(reason).into()),
        // The programs differ, so the slow way may still work.
        Err(_) => {
            progress.done.store(0, Ordering::Relaxed);
            upload(files, from, folder, number, taken, progress).await
        }
    }
}

/// Packs a folder of this computer and tells what had to be left out.
async fn zip_here(from: &Path, to: File) -> io::Result<Vec<String>> {
    let modified = |about: &fs::Metadata| {
        let time = about.modified().ok()?;
        let time = time.duration_since(std::time::UNIX_EPOCH).ok()?;
        u32::try_from(time.as_secs()).ok()
    };
    let mut zip = ZipWriter::new(io::BufWriter::new(to));
    let (mut skipped, mut first) = (Vec::new(), true);
    let mut folders = vec![(from.to_owned(), shown_name(from))];
    while let Some((folder, place)) = folders.pop() {
        let entries = match fs::read_dir(&folder) {
            Err(error) if first => return Err(error),
            Err(_) => {
                skipped.push(place);
                continue;
            }
            Ok(entries) => entries,
        };
        first = false;
        let time = fs::metadata(&folder).ok().as_ref().and_then(modified);
        zip.add_directory(place.as_str(), options(time, 0))?;
        for entry in entries.flatten() {
            let path = entry.path();
            let inner = format!("{place}/{}", shown_name(&path));
            let link = entry.file_type().is_ok_and(|kind| kind.is_symlink());
            match fs::metadata(&path) {
                // Links to folders could lead round in circles.
                Ok(about) if about.is_dir() && !link => folders.push((path, inner)),
                Ok(about) if about.is_file() => match File::open(&path) {
                    Ok(mut file) => block_in_place(|| {
                        zip.start_file(inner, options(modified(&about), about.len()))?;
                        io::copy(&mut file, &mut zip).map(drop)
                    })?,
                    Err(_) => skipped.push(inner),
                },
                _ => skipped.push(inner),
            }
            // Here the user can cancel.
            tokio::task::yield_now().await;
        }
    }
    zip.finish()?.flush()?;
    Ok(skipped)
}
