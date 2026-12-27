//! Unpacks archives on the server itself, with the programs that are there.

use crate::{
    command::{self, LIMIT},
    connection::Connection,
    files,
};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Zip,
    /// With the option for its compression.
    Tar(&'static str),
    /// A single file, with the program that unpacks it.
    Packed(&'static str),
}

const ENDINGS: [(&str, Kind); 13] = [
    (".tar.gz", Kind::Tar("z")),
    (".tgz", Kind::Tar("z")),
    (".tar.xz", Kind::Tar("J")),
    (".txz", Kind::Tar("J")),
    (".tar.bz2", Kind::Tar("j")),
    (".tbz2", Kind::Tar("j")),
    (".tbz", Kind::Tar("j")),
    (".tar", Kind::Tar("")),
    (".zip", Kind::Zip),
    (".jar", Kind::Zip),
    (".gz", Kind::Packed("gzip")),
    (".xz", Kind::Packed("xz")),
    (".bz2", Kind::Packed("bzip2")),
];

#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    Denied,
    /// The archive needs a password.
    Password,
    DiskFull,
    /// The server lacks this program.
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

/// Takes the archive, the way without its ending, how to unpack and an option. Never replaces
/// anything, and leaves nothing behind when it fails. When its input ends, because the user has
/// cancelled or the connection is lost, it stops.
const SCRIPT: &str = r#"
export LC_ALL=C.UTF-8
archive=$1 stem=$2 how=$3 option=$4
target=$stem number=1
case $how in
packed) command -v "$option" >/dev/null || { echo "$option" >&2; exit 90; } ;;
tar) command -v tar >/dev/null || { echo tar >&2; exit 90; }
  case $option in z) tool=gzip ;; J) tool=xz ;; j) tool=bzip2 ;; *) tool=tar ;; esac
  command -v $tool >/dev/null || { echo $tool >&2; exit 90; } ;;
zip) if command -v unzip >/dev/null; then how=unzip
  elif command -v python3 >/dev/null; then how=python
  else echo unzip >&2; exit 90; fi ;;
esac
[ -r "$archive" ] || { echo "Permission denied" >&2; exit 1; }
# Unzip only skips what it has no password for, and calls that a success.
if [ "$how" = unzip ] && unzip -Z -v "$archive" 2>/dev/null </dev/null | grep -q "security status: *encrypted"; then
  echo "needs a password" >&2; exit 1
fi
make() {
  if [ "$how" = packed ]; then (set -C; : > "$target") 2>/dev/null
  else mkdir "$target" 2>/dev/null; fi
}
until make; do
  [ -e "$target" ] || [ -L "$target" ] || { echo "Permission denied" >&2; exit 1; }
  number=$((number + 1))
  target="$stem ($number)"
done
unpack() {
  case $how in
  packed) exec "$option" -dc < "$archive" > "$target" ;;
  tar) exec tar "-x$option" -f - -C "$target" < "$archive" ;;
  unzip) exec unzip -qq -o "$archive" -d "$target" < /dev/null ;;
  python) exec python3 -I -c "import sys, zipfile; zipfile.ZipFile(sys.argv[1]).extractall(sys.argv[2])" "$archive" "$target" < /dev/null ;;
  esac
}
exec 3<&0
unpack 3<&- &
work=$!
(cat <&3; kill $work) >/dev/null 2>&1 &
watch=$!
exec 3<&-
wait $work
status=$?
kill $watch 2>/dev/null
[ "$how" = unzip ] && [ $status = 1 ] && status=0
if [ $status != 0 ]; then
  chmod -R u+rwX "$target" 2>/dev/null
  rm -rf "$target"
  exit $status
fi
name=${stem##*/}
if [ -d "$target/$name" ] && [ ! -L "$target/$name" ] && [ "$(ls -A "$target")" = "$name" ]; then
  part="$target.inkeeper-part"
  if [ ! -e "$part" ] && mv "$target/$name" "$part"; then
    rmdir "$target" && mv "$part" "$target"
  fi
fi
printf "unpacked:%s" "$target"
"#;

/// Unpacks an archive beside it and tells where. Several files get a new folder with its name.
pub async fn extract(connection: &Connection, path: &[u8]) -> Result<Vec<u8>, Failure> {
    let (folder, name) = files::split(path);
    let Some((kind, stem)) = kind(name) else {
        return Err(Failure::Other(String::new()));
    };
    let (how, option) = match kind {
        Kind::Zip => ("zip", ""),
        Kind::Tar(option) => ("tar", option),
        Kind::Packed(program) => ("packed", program),
    };
    let stem = files::join(folder, stem);
    let command = command::script(SCRIPT, &[path, &stem, how.as_bytes(), option.as_bytes()]);
    let output = command::run(connection, &command, None, LIMIT)
        .await
        .map_err(|error| Failure::Gone(error.to_string()))?;
    // The shell of the user may greet before.
    let marker = b"unpacked:";
    let place = output
        .out
        .windows(marker.len())
        .position(|part| part == marker);
    if let (Some(0), Some(place)) = (output.status, place) {
        return Ok(output.out[place + marker.len()..].to_vec());
    }
    let errors = String::from_utf8_lossy(&output.errors);
    let last = errors.lines().rfind(|line| !line.trim().is_empty());
    let last = last.unwrap_or_default().trim().to_owned();
    let has = |part: &str| errors.to_lowercase().contains(part);
    Err(if output.status == Some(90) {
        Failure::ToolMissing(last)
    } else if has("password") {
        Failure::Password
    } else if has("no space left") || has("quota exceeded") {
        Failure::DiskFull
    } else if last.ends_with("Permission denied") {
        Failure::Denied
    } else {
        Failure::Other(last)
    })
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
