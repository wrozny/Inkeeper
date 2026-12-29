//! What the user can set for a Minecraft that is there. The memory is in its `start.sh`, all the rest in
//! `server.properties`, and the port in `inkeeper.json` as well. Whatever else is in these files stays as it is.

use super::{
    minecraft::{Failure, PORT},
    script,
};
use crate::{command, connection::Connection};

/// As the game has them in `server.properties`, by their number in old versions.
const DIFFICULTIES: [&str; 4] = ["peaceful", "easy", "normal", "hard"];

#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    /// In megabytes, None when the script does not have it where Inkeeper writes it.
    pub memory: Option<u32>,
    pub port: u16,
    pub players: u32,
    /// What players see in their list of servers.
    pub message: String,
    /// Its place from peaceful to hard.
    pub difficulty: usize,
    /// In chunks.
    pub distance: u32,
    /// Only players on the whitelist may join.
    pub whitelist: bool,
}

impl Default for Options {
    /// What the game takes when nothing is said.
    fn default() -> Self {
        Self {
            memory: None,
            port: PORT,
            players: 20,
            message: "A Minecraft Server".into(),
            difficulty: 1,
            distance: 10,
            whitelist: false,
        }
    }
}

const READ: &str = r#"
cd "$1" || exit 1
sed -n 's/^MEMORY=\([0-9][0-9]*[MmGg]\)[[:space:]]*$/\1/p' start.sh 2>/dev/null | head -n 1
echo "that is all"
[ ! -f server.properties ] || cat server.properties
"#;

/// Runs before `WRITE`, after `LISTENS`, when there is a new port. Ends with 93 when it is taken, also by a
/// service that is off now.
const CHECK: &str = r#"
has() { command -v "$1" >/dev/null 2>&1; }
if [ "$5" = new ]; then
  listens "$4" && exit 93
  for file in "$HOME"/minecraft/*/inkeeper.json "$HOME"/websites/*/inkeeper.json; do
    [ -f "$file" ] && ! [ "$file" -ef "$1/inkeeper.json" ] || continue
    grep -Eq "\"port\": *$4([^0-9]|\$)" "$file" && exit 93
  done
fi
"#;

/// The new properties come over the input. The script is written in place, so it keeps its rights.
const WRITE: &str = r#"
cd "$1" || exit 1
cat > .properties.new && [ "$(wc -c < .properties.new)" -eq "$3" ] || { rm -f .properties.new; exit 1; }
if [ -n "$2" ]; then
  sed "s/^MEMORY=[0-9][0-9]*[MmGg][[:space:]]*\$/MEMORY=$2M/" start.sh > .start.new &&
    [ -s .start.new ] && cat .start.new > start.sh || exit 1
  rm -f .start.new
fi
sed "s/\"port\": *[0-9][0-9]*/\"port\":$4/" inkeeper.json > .inkeeper.new && [ -s .inkeeper.new ] &&
  mv .inkeeper.new inkeeper.json && mv .properties.new server.properties
"#;

pub async fn read(connection: &Connection, folder: &str) -> Result<Options, Failure> {
    let (memory, properties) = load(connection, folder).await?;
    Ok(understood(memory, &properties))
}

/// Changes what differs from now. The game reads it at its next start.
pub async fn write(connection: &Connection, folder: &str, new: &Options) -> Result<(), Failure> {
    let (memory, properties) = load(connection, folder).await?;
    let old = understood(memory, &properties);
    let properties = changed(&properties, &old, new);
    let memory = new.memory.filter(|_| new.memory != old.memory);
    let memory = memory.filter(|_| old.memory.is_some());
    let memory = memory.map(|size| size.to_string()).unwrap_or_default();
    let length = properties.len().to_string();
    let port = new.port.to_string();
    let is_new = if new.port == old.port { "" } else { "new" };
    let line = command::script(
        &[script::LISTENS, CHECK, WRITE].concat(),
        &[folder, &memory, &length, &port, is_new].map(str::as_bytes),
    );
    let output = command::run(connection, &line, Some(&properties), command::LIMIT).await?;
    match output.status {
        Some(0) => return Ok(()),
        Some(93) => return Err(Failure::PortTaken),
        _ => {}
    }
    let said = String::from_utf8_lossy(&output.errors);
    Err(Failure::Other(said.trim().to_owned()))
}

async fn load(connection: &Connection, folder: &str) -> Result<(Option<u32>, Vec<u8>), Failure> {
    let line = command::script(READ, &[folder.as_bytes()]);
    let output = command::run(connection, &line, None, command::LIMIT).await?;
    let end = b"that is all\n";
    let place = output.out.windows(end.len()).position(|part| part == end);
    let (Some(0), Some(place), false) = (output.status, place, output.cut) else {
        let said = String::from_utf8_lossy(&output.errors);
        return Err(Failure::Other(said.trim().to_owned()));
    };
    let memory = String::from_utf8_lossy(&output.out[..place]);
    let memory = memory.lines().last().and_then(megabytes);
    Ok((memory, output.out[place + end.len()..].to_vec()))
}

fn megabytes(text: &str) -> Option<u32> {
    let number = text.get(..text.len().checked_sub(1)?)?;
    let number: u32 = number.parse().ok()?;
    if text.ends_with(['G', 'g']) {
        number.checked_mul(1024)
    } else {
        Some(number)
    }
}

/// The name and the value of a line. The value still has its escapes.
fn property(line: &[u8]) -> Option<(&[u8], &[u8])> {
    let line = line.trim_ascii_start();
    if line.starts_with(b"#") || line.starts_with(b"!") {
        return None;
    }
    let end = line.iter().position(|byte| b"=:".contains(byte))?;
    let value = line[end + 1..].trim_ascii_start();
    Some((
        line[..end].trim_ascii_end(),
        value.strip_suffix(b"\r").unwrap_or(value),
    ))
}

fn understood(memory: Option<u32>, properties: &[u8]) -> Options {
    let mut options = Options {
        memory,
        ..Default::default()
    };
    for (name, value) in properties.split(|byte| *byte == b'\n').filter_map(property) {
        let value = unescaped(value);
        let word = value.trim();
        match name {
            b"server-port" => options.port = word.parse().unwrap_or(options.port),
            b"max-players" => options.players = word.parse().unwrap_or(options.players),
            b"motd" => options.message = value,
            b"difficulty" => {
                let named = DIFFICULTIES.iter().position(|one| *one == word);
                let place = named.or_else(|| word.parse().ok());
                options.difficulty = place.filter(|place| *place < 4).unwrap_or(1);
            }
            b"view-distance" => options.distance = word.parse().unwrap_or(options.distance),
            b"white-list" => options.whitelist = word == "true",
            _ => {}
        }
    }
    options
}

fn changed(properties: &[u8], old: &Options, new: &Options) -> Vec<u8> {
    let mut lines: Vec<Vec<u8>> = (properties.split(|byte| *byte == b'\n'))
        .map(<[u8]>::to_vec)
        .collect();
    if lines.last().is_some_and(Vec::is_empty) {
        lines.pop();
    }
    let mut set = |name: &str, value: String| {
        let is_it = |line: &Vec<u8>| property(line).is_some_and(|one| one.0 == name.as_bytes());
        let line = format!("{name}={value}").into_bytes();
        // The last one is the one that counts.
        match lines.iter().rposition(is_it) {
            Some(place) => lines[place] = line,
            None => lines.push(line),
        }
    };
    if old.port != new.port {
        set("server-port", new.port.to_string());
    }
    if old.players != new.players {
        set("max-players", new.players.to_string());
    }
    if old.message != new.message {
        set("motd", escaped(&new.message));
    }
    if old.difficulty != new.difficulty {
        // Before 1.14 the game knows only numbers, and what is there shows which it is.
        let is_number =
            (properties.split(|byte| *byte == b'\n').filter_map(property)).any(|(name, value)| {
                name == b"difficulty" && value.first().is_some_and(u8::is_ascii_digit)
            });
        set(
            "difficulty",
            match DIFFICULTIES.get(new.difficulty) {
                Some(name) if !is_number => (*name).to_owned(),
                _ => new.difficulty.to_string(),
            },
        );
    }
    if old.distance != new.distance {
        set("view-distance", new.distance.to_string());
    }
    if old.whitelist != new.whitelist {
        set("white-list", new.whitelist.to_string());
    }
    let mut text = lines.join(&b'\n');
    text.push(b'\n');
    text
}

/// Java reads these files in different encodings, but knows this way to write a letter in all of them.
fn escaped(text: &str) -> String {
    let mut written = String::new();
    for one in text.chars() {
        match one {
            '\\' => written += "\\\\",
            '\n' => written += "\\n",
            // At the start it would be taken for a part of the space after the name.
            ' ' if written.is_empty() => written += "\\ ",
            ' '..='~' => written.push(one),
            one => {
                for unit in one.encode_utf16(&mut [0; 2]) {
                    written += &format!("\\u{unit:04x}");
                }
            }
        }
    }
    written
}

fn unescaped(value: &[u8]) -> String {
    let text = match std::str::from_utf8(value) {
        Ok(text) => text.to_owned(),
        Err(_) => value.iter().map(|byte| char::from(*byte)).collect(),
    };
    let mut units: Vec<u16> = Vec::new();
    let mut rest = text.chars();
    while let Some(one) = rest.next() {
        let one = match one {
            '\\' => match rest.next() {
                Some('n') => '\n',
                Some('t') => '\t',
                Some('r') => '\r',
                Some('u') => {
                    let digits: String = rest.by_ref().take(4).collect();
                    units.push(u16::from_str_radix(&digits, 16).unwrap_or(0xfffd));
                    continue;
                }
                Some(other) => other,
                None => break,
            },
            one => one,
        };
        units.extend_from_slice(one.encode_utf16(&mut [0; 2]));
    }
    String::from_utf16_lossy(&units)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn properties_keep_what_is_not_changed() {
        let before = b"#Minecraft\r\nmotd=A \\u00a7cred\\: one\nlevel-type=tfc\\:overworld\nmax-players = 5\ndifficulty=2\n";
        let old = understood(megabytes("6G"), before);
        assert_eq!((old.memory, old.players), (Some(6144), 5));
        assert_eq!(
            (old.message.as_str(), old.difficulty),
            ("A \u{a7}cred: one", 2)
        );
        assert_eq!(changed(before, &old, &old), before);
        let new = Options {
            port: 25570,
            players: 8,
            message: " Zażółć \\ 🎮".into(),
            difficulty: 3,
            whitelist: true,
            ..old.clone()
        };
        let after = changed(before, &old, &new);
        assert_eq!(understood(old.memory, &after), new);
        let text = String::from_utf8(after).unwrap();
        assert!(
            text.is_ascii() && text.starts_with("#Minecraft\r\nmotd="),
            "{text}"
        );
        assert!(text.contains(
            "\nlevel-type=tfc\\:overworld\nmax-players=8\ndifficulty=3\nserver-port=25570\nwhite-list=true\n"
        ));
        // A new server has none of them yet.
        let hard = Options {
            difficulty: 3,
            ..Default::default()
        };
        assert_eq!(
            changed(b"", &Options::default(), &hard),
            b"\ndifficulty=hard\n".trim_ascii_start()
        );
        assert_eq!(megabytes(""), None);
    }
}
