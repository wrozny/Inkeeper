//! Unpacks archives on the server itself, with the programs that are there, and tells what is in them.

use crate::{
    command::{self, HELPERS, LIMIT},
    connection::Connection,
    files,
};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Zip,
    Seven,
    Rar,
    /// With the program for its compression, or empty.
    Tar(&'static str),
    /// A single file, with the program that unpacks it.
    Packed(&'static str),
}

const ENDINGS: [(&str, Kind); 18] = [
    (".tar.gz", Kind::Tar("gzip")),
    (".tgz", Kind::Tar("gzip")),
    (".tar.xz", Kind::Tar("xz")),
    (".txz", Kind::Tar("xz")),
    (".tar.bz2", Kind::Tar("bzip2")),
    (".tbz2", Kind::Tar("bzip2")),
    (".tbz", Kind::Tar("bzip2")),
    (".tar.zst", Kind::Tar("zstd")),
    (".tzst", Kind::Tar("zstd")),
    (".tar", Kind::Tar("")),
    (".zip", Kind::Zip),
    (".jar", Kind::Zip),
    (".7z", Kind::Seven),
    (".rar", Kind::Rar),
    (".gz", Kind::Packed("gzip")),
    (".xz", Kind::Packed("xz")),
    (".bz2", Kind::Packed("bzip2")),
    (".zst", Kind::Packed("zstd")),
];

/// Where the content of an archive goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Place<'a> {
    /// A new folder beside the archive, with its name.
    OwnFolder,
    /// This folder, which is made when it is missing.
    Folder(&'a [u8]),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    Denied,
    /// The archive needs a password.
    Password,
    DiskFull,
    /// The server lacks this program. `tools::install` knows it by this name.
    ToolMissing(String),
    /// Usually a damaged archive. With what the program has said.
    Other(String),
    Gone(String),
}

/// The kind of an archive and the name of what comes out of it.
fn kind(name: &[u8]) -> Option<(Kind, &[u8])> {
    ENDINGS.iter().find_map(|(ending, kind)| {
        let stem = name.len().checked_sub(ending.len()).filter(|at| *at > 0)?;
        name[stem..]
            .eq_ignore_ascii_case(ending.as_bytes())
            .then_some((*kind, &name[..stem]))
    })
}

pub fn is_archive(name: &[u8]) -> bool {
    kind(name).is_some()
}

/// The folder an archive would get for itself. None for no archive, and for a single packed file.
pub fn own_folder(name: &[u8]) -> Option<&[u8]> {
    match kind(name)? {
        (Kind::Packed(_), _) => None,
        (_, stem) => Some(stem),
    }
}

impl Kind {
    fn words(self) -> (&'static str, &'static str) {
        match self {
            Self::Zip => ("zip", ""),
            Self::Seven => ("7z", ""),
            Self::Rar => ("rar", ""),
            Self::Tar(program) => ("tar", program),
            Self::Packed(program) => ("packed", program),
        }
    }
}

/// Lists a zip, or unpacks it to a folder. Python takes names for those of old DOS when the zip does
/// not say that they are UTF-8, but Linux leaves that out.
pub(crate) const PYTHON: &str = r#"
PYTHON='
import sys, zipfile
archive = zipfile.ZipFile(sys.argv[1])
for one in archive.infolist():
    if not one.flag_bits & 0x800:
        try:
            one.filename = one.filename.encode("cp437").decode()
        except ValueError:
            pass
    if len(sys.argv) > 2:
        archive.extract(one, sys.argv[2])
    else:
        print(one.filename)
'
"#;

/// Sets `how` to the program that is there, or tells which one is missing.
const CHOOSE: &str = r#"
has() { command -v "$1" >/dev/null 2>&1; }
missing() { echo "$1" >&2; exit 90; }
first() {
  lacks=$1; shift
  for how in "$@"; do has "$how" && return; done
  missing "$lacks"
}
case $how in
packed) has "$tool" || missing "$tool" ;;
tar) has tar || missing tar
  [ -z "$tool" ] || has "$tool" || missing "$tool" ;;
zip) first unzip unzip python3 7zz 7z 7za bsdtar ;;
7z) first 7z 7zz 7z 7za bsdtar ;;
rar) first unrar unrar unar bsdtar ;;
esac
[ -r "$archive" ] || { echo "Permission denied" >&2; exit 1; }
# Unzip only skips what it has no password for, and calls that a success.
if [ "$how" = unzip ] && unzip -Z -v "$archive" 2>/dev/null </dev/null | grep -q "security status: *encrypted"; then
  echo "needs a password" >&2; exit 1
fi
"#;

/// Never replaces anything, and leaves nothing behind when it fails.
const UNPACK: &str = r#"
archive=$1 stem=$2 how=$3 tool=$4 mode=$5 folder=$6
denied() { echo "Permission denied" >&2; exit 1; }
"#;

const UNPACK_ALL: &str = r#"
unpack() {
  case $how in
  packed) exec "$tool" -dc < "$archive" > "$draft" ;;
  tar) case $tool in
    gzip) exec tar -xzf - -C "$draft" < "$archive" ;;
    xz) exec tar -xJf - -C "$draft" < "$archive" ;;
    bzip2) exec tar -xjf - -C "$draft" < "$archive" ;;
    zstd) exec tar -I zstd -xf - -C "$draft" < "$archive" ;;
    *) exec tar -xf - -C "$draft" < "$archive" ;;
    esac ;;
  unzip) exec unzip -qq -o "$archive" -d "$draft" < /dev/null ;;
  python3) exec python3 -I -X utf8 -c "$PYTHON" "$archive" "$draft" < /dev/null ;;
  7z*) exec "$how" x -y -p- -o"$draft" -- "$archive" < /dev/null > /dev/null ;;
  unrar) exec unrar x -idq -o+ -p- -- "$archive" "$draft/" < /dev/null >&2 ;;
  unar) exec unar -q -f -D -o "$draft" "$archive" < /dev/null >&2 ;;
  bsdtar) exec bsdtar -xf "$archive" -C "$draft" < /dev/null ;;
  esac
}
if [ -n "$folder" ]; then
  mkdir -p -- "$folder" 2>/dev/null
  [ -d "$folder" ] || denied
else
  folder=${archive%/*}/
fi
[ -w "$folder" ] || denied
draft=${folder%/}/.$$.inkeeper-part
if [ "$how" = packed ]; then (set -C; : > "$draft") 2>/dev/null || denied
else mkdir -- "$draft" 2>/dev/null || denied; fi
watched unpack
status=$?
[ "$how" = unzip ] && [ $status = 1 ] && status=0
# A damaged archive looks empty to this one.
[ "$how" = bsdtar ] && [ -z "$(ls -A "$draft")" ] && status=1
if [ $status != 0 ]; then
  chmod -R u+rwX "$draft" 2>/dev/null
  rm -rf -- "$draft"
  exit $status
fi
if [ "$how" = packed ]; then
  free "$folder" "$stem" file
  mv -- "$draft" "$place" && printf "unpacked:%s" "$place"
elif [ "$mode" = own ]; then
  free "$folder" "$stem" folder
  if [ -d "$draft/$stem" ] && [ ! -L "$draft/$stem" ] && [ "$(ls -A "$draft")" = "$stem" ]; then
    mv -- "$draft/$stem" "$place" && rmdir -- "$draft"
  else
    mv -- "$draft" "$place"
  fi && printf "unpacked:%s" "$place"
else
  last=
  for one in "$draft"/* "$draft"/.[!.]* "$draft"/..?*; do
    [ -e "$one" ] || [ -L "$one" ] || continue
    kind=file; [ -d "$one" ] && [ ! -L "$one" ] && kind=folder
    free "$folder" "${one##*/}" $kind
    mv -- "$one" "$place" || exit 1
    last=$place
  done
  rmdir -- "$draft" && printf "unpacked:%s" "${last:-$folder}"
fi
"#;

/// Unpacks an archive and tells where to: the new folder or file, or the last of several.
pub async fn extract(
    connection: &Connection,
    path: &[u8],
    into: Place<'_>,
) -> Result<Vec<u8>, Failure> {
    let (_, name) = files::split(path);
    let Some((kind, stem)) = kind(name) else {
        return Err(Failure::Other(String::new()));
    };
    run(connection, path, kind, stem, into).await
}

/// Unpacks a zip that has another name than others, as long as it is on its way.
pub(crate) async fn extract_zip(
    connection: &Connection,
    path: &[u8],
    folder: &[u8],
) -> Result<Vec<u8>, Failure> {
    run(connection, path, Kind::Zip, b"zip", Place::Folder(folder)).await
}

/// Whether the server can unpack what is sent to it as a zip.
pub(crate) async fn can_unzip(connection: &Connection) -> bool {
    let line = b"command -v unzip || command -v python3 || command -v 7z";
    let output = command::run(connection, line, None, LIMIT).await;
    output.is_ok_and(|output| output.status == Some(0))
}

async fn run(
    connection: &Connection,
    path: &[u8],
    kind: Kind,
    stem: &[u8],
    into: Place<'_>,
) -> Result<Vec<u8>, Failure> {
    let (how, tool) = kind.words();
    let (mode, folder) = match into {
        Place::OwnFolder => ("own", &b""[..]),
        Place::Folder(folder) => ("folder", folder),
    };
    let script = [UNPACK, HELPERS, CHOOSE, PYTHON, UNPACK_ALL].concat();
    let command = command::script(
        &script,
        &[
            path,
            stem,
            how.as_bytes(),
            tool.as_bytes(),
            mode.as_bytes(),
            folder,
        ],
    );
    let output = command::run(connection, &command, None, LIMIT)
        .await
        .map_err(|error| Failure::Gone(error.to_string()))?;
    // The shell of the user may greet before.
    match (output.status, after(&output.out, b"unpacked:")) {
        (Some(0), Some(place)) => Ok(place.to_vec()),
        _ => Err(failure(output.status, &output.errors)),
    }
}

/// What a script has said behind its marker.
pub(crate) fn after<'a>(out: &'a [u8], marker: &[u8]) -> Option<&'a [u8]> {
    let place = out.windows(marker.len()).position(|part| part == marker)?;
    Some(&out[place + marker.len()..])
}

pub(crate) fn failure(status: Option<u32>, errors: &[u8]) -> Failure {
    let errors = String::from_utf8_lossy(errors);
    let says = |line: &&str| !line.trim().is_empty() && !line.contains("previous errors");
    let last = errors.lines().rfind(says);
    let last = last.unwrap_or_default().trim().to_owned();
    let has = |part: &str| errors.to_lowercase().contains(part);
    if status == Some(90) {
        Failure::ToolMissing(last)
    } else if has("password") || has("passphrase") || has("encrypted") || has("encryption is not") {
        Failure::Password
    } else if has("no space left") || has("quota exceeded") {
        Failure::DiskFull
    } else if last.ends_with("Permission denied") {
        Failure::Denied
    } else {
        Failure::Other(last)
    }
}

/// One name a line. 7z speaks of the archive itself first.
const LIST: &str = r#"
archive=$1 how=$2 tool=$3
export LC_ALL=C.UTF-8
"#;

const LIST_ALL: &str = r#"
exec < /dev/null
printf "content:"
case $how in
tar) case $tool in
  zstd) exec tar -I zstd -tf "$archive" ;;
  gzip) exec tar -tzf "$archive" ;;
  xz) exec tar -tJf "$archive" ;;
  bzip2) exec tar -tjf "$archive" ;;
  *) exec tar -tf "$archive" ;;
  esac ;;
unzip) exec unzip -Z1 "$archive" ;;
python3) exec python3 -I -X utf8 -c "$PYTHON" "$archive" ;;
7z*) "$how" l -slt -p- -- "$archive" | sed -n '1,/^----------/d; s/^Path = //p' ;;
unrar) exec unrar lb -p- -- "$archive" ;;
unar) lsar "$archive" | sed 1d ;;
bsdtar) exec bsdtar -tf "$archive" ;;
esac
"#;

/// The names of what is in an archive, folders with a slash at the end where the program tells.
pub async fn look(connection: &Connection, path: &[u8]) -> Result<Vec<Vec<u8>>, Failure> {
    let (_, name) = files::split(path);
    let (kind, stem) = kind(name).ok_or(Failure::Other(String::new()))?;
    if let Kind::Packed(_) = kind {
        return Ok(vec![stem.to_vec()]);
    }
    let (how, tool) = kind.words();
    let script = [LIST, CHOOSE, PYTHON, LIST_ALL].concat();
    let line = command::script(&script, &[path, how.as_bytes(), tool.as_bytes()]);
    let output = command::run(connection, &line, None, LIMIT)
        .await
        .map_err(|error| Failure::Gone(error.to_string()))?;
    let names: Vec<Vec<u8>> = after(&output.out, b"content:")
        .unwrap_or_default()
        .split(|byte| *byte == b'\n')
        .map(|name| name.strip_prefix(b"./").unwrap_or(name).to_vec())
        .filter(|name| !name.is_empty())
        .collect();
    if output.status == Some(0) && !(names.is_empty() && !output.errors.is_empty()) {
        Ok(names)
    } else {
        Err(failure(output.status, &output.errors))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endings() {
        let stem = |name: &str| {
            kind(name.as_bytes()).map(|(_, stem)| String::from_utf8(stem.to_vec()).unwrap())
        };
        assert_eq!(stem("a.tar.gz").as_deref(), Some("a"));
        assert_eq!(stem("A.TGZ").as_deref(), Some("A"));
        assert_eq!(stem("notes.txt.gz").as_deref(), Some("notes.txt"));
        for name in [".zip", ".tar.gz", "zip", "a.zip.txt", ""] {
            assert_ne!(stem(name).as_deref(), Some(""), "{name}");
        }
        assert!(!is_archive(b".zip") && !is_archive(b"a.txt"));
    }
}
