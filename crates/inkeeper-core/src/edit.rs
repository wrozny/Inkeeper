//! Reads and writes text files for the editor and for agents.

use crate::{
    command::{self, LIMIT as OUTPUT_LIMIT},
    connection::Connection,
    files::{Files, Problem},
    transfer::PART,
};
use futures_util::{StreamExt, stream};
use russh_sftp::protocol::SftpHandle;

/// Larger files are for downloading. An editor that keeps the whole text would become slow.
pub const LIMIT: u64 = 1024 * 1024;

/// Which state of a file was read: the time of its last change and its size. Tells whether somebody
/// else has changed it since.
#[derive(Clone, Debug, PartialEq)]
pub struct Version(String);

#[derive(Clone, Debug, PartialEq)]
pub struct Text {
    /// With plain line breaks, whatever the file has.
    pub text: String,
    pub format: Format,
    pub version: Version,
}

/// What the text does not show but the file keeps.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Format {
    /// Lines end like in Windows.
    pub crlf: bool,
    pub bom: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum NotOpened {
    TooBig,
    /// No text, or one that is not in UTF-8. Saving it would destroy it.
    NoText,
    Server(Problem),
}

impl From<Problem> for NotOpened {
    fn from(problem: Problem) -> Self {
        Self::Server(problem)
    }
}

/// With whose rights to write.
#[derive(Clone, PartialEq)]
pub enum Rights {
    User,
    /// Through `sudo`. The password is only needed where `sudo` asks for one.
    Admin(Option<String>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum NotSaved {
    /// The file is another one than the one that was read, or is gone.
    Changed,
    Denied,
    /// `sudo` wants the password of the user.
    PasswordNeeded,
    PasswordWrong,
    /// There is no `sudo`, or the user may not use it.
    NoAdmin,
    DiskFull,
    Other(String),
    /// The connection is lost. Usually the file is unchanged.
    Gone(String),
}

pub fn decode(bytes: Vec<u8>) -> Option<(String, Format)> {
    let text = String::from_utf8(bytes)
        .ok()
        .filter(|text| !text.contains('\0'))?;
    let bom = text.starts_with('\u{feff}');
    let text = text.trim_start_matches('\u{feff}');
    // With mixed line ends every one stays as it is.
    let breaks = text.matches("\r\n").count();
    let crlf =
        breaks > 0 && breaks == text.matches('\n').count() && breaks == text.matches('\r').count();
    let text = if crlf {
        text.replace("\r\n", "\n")
    } else {
        text.to_owned()
    };
    Some((text, Format { crlf, bom }))
}

pub fn encode(text: &str, format: Format) -> Vec<u8> {
    let mut bytes = if format.bom {
        "\u{feff}".as_bytes().to_vec()
    } else {
        Vec::new()
    };
    if format.crlf {
        bytes.extend(text.replace("\r\n", "\n").replace('\n', "\r\n").bytes());
    } else {
        bytes.extend(text.bytes());
    }
    bytes
}

pub async fn open(files: &Files, path: &[u8]) -> Result<Text, NotOpened> {
    let (size, modified) = files.size_and_time(path).await?;
    if size > LIMIT {
        return Err(NotOpened::TooBig);
    }
    let handle = files.open_file(path).await?;
    // One more than allowed, because the file may have grown, or lie about its size.
    let bytes = read(files, &handle).await;
    files.close_file(handle).await;
    let bytes = bytes?;
    if bytes.len() as u64 > LIMIT {
        return Err(NotOpened::TooBig);
    }
    let (text, format) = decode(bytes).ok_or(NotOpened::NoText)?;
    Ok(Text {
        text,
        format,
        version: Version(format!("{modified} {size}")),
    })
}

async fn read(files: &Files, handle: &SftpHandle) -> Result<Vec<u8>, Problem> {
    // Several parts at a time, because each takes as long as the way to the server and back.
    let starts = (0..=LIMIT).step_by(PART);
    let mut parts = stream::iter(starts.map(|start| files.read(handle, start, PART))).buffered(16);
    let mut bytes = Vec::new();
    while let Some(part) = parts.next().await {
        let part = part?;
        bytes.extend(&part);
        if part.len() < PART {
            break;
        }
    }
    Ok(bytes)
}

/// Collects the whole text first, so that a connection that breaks in the middle changes nothing.
/// The first line of the input is the password for `sudo`, or empty.
const COLLECT: &str = r#"
export LC_ALL=C
length=$1 rights=$2 write=$3 target=$4 version=$5
IFS= read -r password
draft=$(mktemp) || exit 1
trap 'rm -f "$draft"' EXIT
trap 'exit 1' HUP INT TERM
cat > "$draft" || exit 1
[ "$(($(wc -c < "$draft")))" -eq "$length" ] || { echo "incomplete" >&2; exit 1; }
case $rights in
user) sh -c "$write" sh "$draft" "$target" "$version" ;;
admin) sudo -n sh -c "$write" sh "$draft" "$target" "$version" < /dev/null ;;
password) printf '%s\n' "$password" | sudo -k -S -p '' sh -c "$write" sh "$draft" "$target" "$version" ;;
esac
"#;

/// Writes into the file that is there, which keeps its owner, its rights and links to it. What was
/// in it comes back when that fails.
const WRITE: &str = r#"
export LC_ALL=C
draft=$1 target=$2 version=$3
if [ -n "$version" ]; then
  [ -e "$target" ] || exit 91
  now=$(stat -Lc '%Y %s' -- "$target" 2>/dev/null)
  [ -z "$now" ] || [ "$now" = "$version" ] || exit 91
fi
if [ -e "$target" ]; then
  [ -f "$target" ] && [ -w "$target" ] || exit 93
  old=$(mktemp) || exit 1
  trap 'rm -f "$old"' EXIT
  cat < "$target" > "$old" || exit 1
  cat < "$draft" > "$target" || { status=$?; cat < "$old" > "$target"; exit $status; }
else
  [ -w "$(dirname -- "$target")" ] || exit 93
  (set -C; cat < "$draft" > "$target") || { rm -f -- "$target"; exit 1; }
fi
printf 'saved:%s:' "$(stat -Lc '%Y %s' -- "$target" 2>/dev/null)"
"#;

/// Writes a whole file, a new one as well. With a `version` only if the file is still that one.
pub async fn save(
    connection: &Connection,
    path: &[u8],
    bytes: &[u8],
    version: Option<&Version>,
    rights: &Rights,
) -> Result<Version, NotSaved> {
    let (rights, password) = match rights {
        Rights::User => ("user", ""),
        Rights::Admin(None) => ("admin", ""),
        Rights::Admin(Some(password)) => ("password", password.as_str()),
    };
    let mut input = password.replace(['\n', '\r'], "").into_bytes();
    input.push(b'\n');
    input.extend(bytes);
    let length = bytes.len().to_string();
    let version = version.map_or("", |version| &version.0);
    let command = command::script(
        COLLECT,
        &[
            length.as_bytes(),
            rights.as_bytes(),
            WRITE.as_bytes(),
            path,
            version.as_bytes(),
        ],
    );
    let output = command::run(connection, &command, Some(&input), OUTPUT_LIMIT)
        .await
        .map_err(|error| NotSaved::Gone(error.to_string()))?;
    let out = String::from_utf8_lossy(&output.out);
    let saved = out
        .split_once("saved:")
        .and_then(|(_, rest)| rest.split(':').next());
    if let (Some(0), Some(version)) = (output.status, saved) {
        return Ok(Version(version.to_owned()));
    }
    let errors = String::from_utf8_lossy(&output.errors);
    let has = |part: &str| errors.to_lowercase().contains(part);
    Err(match output.status {
        Some(91) => NotSaved::Changed,
        Some(93) => NotSaved::Denied,
        _ if has("no space left") || has("quota exceeded") => NotSaved::DiskFull,
        _ if rights == "admin" && has("password is required") => NotSaved::PasswordNeeded,
        _ if rights == "password"
            && (has("incorrect password") || has("no password was provided")) =>
        {
            NotSaved::PasswordWrong
        }
        _ if rights != "user"
            && (has("not found")
                || has("may not run sudo")
                || has("not in the sudoers")
                || has("not allowed")) =>
        {
            NotSaved::NoAdmin
        }
        _ => NotSaved::Other(errors.trim().to_owned()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_come_back_as_they_were() {
        for bytes in [
            &b""[..],
            b"a\nb\n",
            b"a\r\nb\r\n",
            b"a\r\nb\n",
            b"a\rb",
            b"a\r\r\n",
            b"\xEF\xBB\xBFa\r\n",
            "zażółć\n".as_bytes(),
        ] {
            let (text, format) = decode(bytes.to_vec()).unwrap();
            assert_eq!(encode(&text, format), bytes, "{text:?}");
        }
        assert_eq!(decode(b"\xBF".to_vec()), None);
        assert_eq!(decode(b"a\0b".to_vec()), None);
    }
}
