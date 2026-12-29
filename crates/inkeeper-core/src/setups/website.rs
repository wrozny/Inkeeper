//! Websites: files that are there, or an application on a port of the server.
//!
//! Each one has a folder of its own in `~/websites` with a file `inkeeper.json`. Caddy serves them all
//! and gets the certificates. It runs as the user, not as the administrator, so that it can read the
//! files of the user and nothing else. An administrator is needed once, for the unit of systemd that
//! starts it and lets it use the ports 80 and 443. Whatever comes later is a file in `~/websites/.caddy`.

use super::{machine, minecraft};
use crate::{admin, command, connection::Connection, web};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    Admin(admin::Failure),
    /// Another program serves websites on this server already.
    PortTaken,
    /// Another site has the same domain, or has none as well.
    SameAddress,
    /// There is no Caddy for its processor.
    Processor(String),
    Offline(String),
    Other(String),
    Gone(String),
}

impl From<russh::Error> for Failure {
    fn from(error: russh::Error) -> Self {
        Self::Gone(error.to_string())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct About {
    pub setup: String,
    pub name: String,
    /// Without one it can be reached by the address of the server.
    #[serde(default)]
    pub domain: String,
    /// Where an application listens, 0 for files.
    #[serde(default)]
    pub port: u16,
    /// What only a newer Inkeeper knows is kept.
    #[serde(flatten)]
    pub other: BTreeMap<String, serde_json::Value>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Site {
    pub folder: String,
    pub on: bool,
    /// Something listens on the port of its application.
    pub answers: bool,
    pub about: About,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sites {
    pub processor: String,
    /// Caddy runs.
    pub ready: bool,
    /// Another program has port 80.
    pub taken: bool,
    pub sites: Vec<Site>,
}

/// With a domain visitors come by both: the first one leads to the second.
pub fn ports(about: &About) -> &'static [u16] {
    if about.domain.is_empty() {
        &[80]
    } else {
        &[80, 443]
    }
}

/// A domain as it is written into the configuration, or None when it is none.
pub fn domain(text: &str) -> Option<String> {
    let text = text.trim().to_ascii_lowercase();
    let text = text
        .strip_prefix("https://")
        .or(text.strip_prefix("http://"))
        .unwrap_or(&text);
    let text = text.trim_end_matches(['/', '.']);
    let is_part = |part: &str| {
        let safe = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'-';
        !part.is_empty() && part.len() < 64 && part.bytes().all(safe) && !part.starts_with('-')
    };
    let letters = |part: &str| part.bytes().any(|byte| byte.is_ascii_alphabetic());
    let is_domain = text.contains('.')
        && text.len() < 254
        && text.split('.').all(is_part)
        // An address of numbers gets no certificate.
        && text.rsplit('.').next().is_some_and(letters);
    is_domain.then(|| text.to_owned())
}

const COMMON: &str = r#"
export LC_ALL=C
base=$HOME/websites own=$HOME/websites/.caddy
caddy=$HOME/.local/share/inkeeper/caddy/caddy
unit=inkeeper-web-$(id -un).service
has() { command -v "$1" >/dev/null 2>&1; }
fail() { echo "$1" >&2; exit 1; }
listens() {
  if has ss; then [ -n "$(ss -ltn "sport = :$1" 2>/dev/null | sed 1d)" ]
  else grep -qi ":$(printf %04X "$1") [0-9A-F]*:0000 0A " /proc/net/tcp /proc/net/tcp6 2>/dev/null; fi
}
"#;

const LOOK: &str = r#"
echo "processor $(uname -m)"
ready=
systemctl is-active --quiet "$unit" 2>/dev/null && ready=yes && echo ready
some=
for file in "$base"/*/inkeeper.json; do
  [ -f "$file" ] || continue
  folder=${file%/*} state=off answers=no
  [ -f "$own/sites/${folder##*/}.caddy" ] && some=yes && [ -n "$ready" ] && state=on
  port=$(sed -n 's/.*"port":\([0-9][0-9]*\).*/\1/p' "$file" | head -n 1)
  [ "${port:-0}" -gt 0 ] && listens "$port" && answers=yes
  printf 'site %s\t%s\t%s\t' $state $answers "$folder"
  tr -d '\n\r' < "$file"
  echo
done
[ -n "$some" ] && [ -n "$ready" ] || ! listens 80 || echo taken
echo "that is all"
"#;

/// Brings Caddy into the home folder, unless it is there.
const FETCH: &str = r#"
[ -x "$caddy" ] && exit 0
draft=$HOME/.local/share/inkeeper/.caddy-$$
trap 'rm -rf "$draft"' EXIT
mkdir -p "$draft" "${caddy%/*}" || exit 1
if has curl; then curl -gfsSL --retry 3 --connect-timeout 20 -o "$draft/all" -- "$1"
elif has wget; then wget -q --tries=3 --timeout=60 -O "$draft/all" -- "$1"
else fail "The server has neither curl nor wget"; fi || fail "Caddy could not be downloaded: $1"
[ "$(sha256sum < "$draft/all" | cut -d' ' -f1)" = "$2" ] || fail "The download of Caddy is damaged"
tar -xzf "$draft/all" -C "$draft" caddy && "$draft/caddy" version >/dev/null || fail "Caddy does not run on this server"
mv "$draft/caddy" "$caddy"
"#;

/// The files of Caddy itself, before it starts.
const PREPARE: &str = r#"
mkdir -p "$own/sites" && chmod 700 "$own" || exit 1
printf '{\n\tadmin "unix/%s/admin.sock"\n}\nimport sites/*.caddy\n' "$own" > "$own/Caddyfile"
printf '#!/bin/sh\nexec "%s" run --config "%s/Caddyfile" --adapter caddyfile\n' "$caddy" "$own" > "$own/run.sh"
"#;

/// As administrator. A shell starts it, because some systems let no unit run a program from a home
/// folder.
const INSTALL: &str = r#"
command -v systemctl >/dev/null || { echo "This server has no systemd" >&2; exit 1; }
unit=inkeeper-web-$user.service
folder=$(printf '%s' "$home/websites/.caddy" | sed 's/%/%%/g')
cat > "/etc/systemd/system/$unit" <<END || exit 1
[Unit]
Description=Websites (set up by Inkeeper)
Wants=network-online.target
After=network-online.target

[Service]
User=$user
WorkingDirectory=$folder
ExecStart=/bin/sh ./run.sh
Restart=on-failure
RestartSec=5
LimitNOFILE=65536
AmbientCapabilities=CAP_NET_BIND_SERVICE

[Install]
WantedBy=multi-user.target
END
systemctl daemon-reload && systemctl enable "$unit" 2>&1 && systemctl restart "$unit" || exit 1
sleep 1
systemctl is-active --quiet "$unit" || { journalctl -u "$unit" -n 5 --no-pager >&2; exit 1; }
"#;

const UNINSTALL: &str = r#"
unit=inkeeper-web-$user.service
systemctl disable --now "$unit" >/dev/null 2>&1
rm -f "/etc/systemd/system/$unit" && systemctl daemon-reload
"#;

/// Puts one site into the configuration, or takes it out. The input is its `inkeeper.json`, or empty to
/// leave it. What Caddy does not accept is taken back.
const PUT: &str = r#"
folder=$1 name=$2 domain=$3 port=$4 on=$5 title=$6 made=
IFS= read -r about
if [ -z "$folder" ]; then
  folder=$base/$name number=1
  while [ -e "$folder" ]; do
    number=$((number + 1))
    folder=$base/$name-$number
  done
  mkdir -p "$folder" || exit 1
  made=yes
fi
if [ "$port" = 0 ] && [ ! -d "$folder/public" ]; then
  mkdir "$folder/public" || exit 1
  printf '<!doctype html>\n<html>\n<head>\n  <meta charset="utf-8">\n  <title>%s</title>\n</head>\n<body>\n  <h1>%s</h1>\n</body>\n</html>\n' "$title" "$title" > "$folder/public/index.html"
fi
file=$own/sites/${folder##*/}.caddy
rm -f "$own/before"
[ -f "$file" ] && cp "$file" "$own/before"
if [ "$on" = on ]; then
  {
    printf '%s {\n' "${domain:-:80}"
    if [ "$port" = 0 ]; then
      printf '\troot * "%s/public"\n\tencode gzip\n\tfile_server {\n\t\thide .git* .env* .ht*\n\t}\n' "$folder"
    else printf '\treverse_proxy localhost:%s\n' "$port"; fi
    echo "}"
  } > "$file" || exit 1
else rm -f "$file"; fi
said=$("$caddy" reload --config "$own/Caddyfile" --adapter caddyfile 2>&1) || {
  if [ -f "$own/before" ]; then mv "$own/before" "$file"; else rm -f "$file"; fi
  [ -z "$made" ] || rm -rf -- "$folder"
  fail "$(printf '%s' "$said" | tail -n 2)"
}
rm -f "$own/before"
[ -z "$about" ] || { printf '%s\n' "$about" > "$folder/.inkeeper.new" && mv "$folder/.inkeeper.new" "$folder/inkeeper.json"; }
"#;

/// Only forgets the site, or deletes its files as well.
const DELETE: &str = r#"
name=${1##*/}
[ -n "$name" ] && [ "$1" -ef "$base/$name" ] && [ -f "$1/inkeeper.json" ] || fail "There is no website of Inkeeper in $1"
rm -f "$own/sites/$name.caddy"
if systemctl is-active --quiet "$unit" 2>/dev/null; then
  "$caddy" reload --config "$own/Caddyfile" --adapter caddyfile >/dev/null 2>&1
fi
if [ "$2" = files ]; then
  doomed=$base/.inkeeper-deleted-$$
  mv -- "$1" "$doomed" && rm -rf -- "$doomed"
else rm -f "$1/inkeeper.json"; fi
"#;

async fn say(
    connection: &Connection,
    script: &str,
    arguments: &[&str],
    input: &str,
) -> Result<String, Failure> {
    let arguments: Vec<&[u8]> = arguments.iter().map(|one| one.as_bytes()).collect();
    let line = command::script(&[COMMON, script].concat(), &arguments);
    let input = format!("{input}\n");
    let output = command::run(connection, &line, Some(input.as_bytes()), command::LIMIT).await?;
    if output.status == Some(0) {
        return Ok(String::from_utf8_lossy(&output.out).into_owned());
    }
    let said = String::from_utf8_lossy(&output.errors);
    Err(Failure::Other(said.trim().to_owned()))
}

pub async fn look(connection: &Connection) -> Result<Sites, Failure> {
    Ok(read(&say(connection, LOOK, &[], "").await?))
}

fn read(text: &str) -> Sites {
    let mut all = Sites::default();
    for line in text.lines() {
        let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
        match word {
            "processor" => all.processor = rest.to_owned(),
            "ready" => all.ready = true,
            "taken" => all.taken = true,
            "site" => all.sites.extend(read_site(rest)),
            _ => {}
        }
    }
    all
}

fn read_site(line: &str) -> Option<Site> {
    let mut parts = line.splitn(4, '\t');
    let (on, answers) = (parts.next()? == "on", parts.next()? == "yes");
    let folder = parts.next()?.to_owned();
    let about: About = serde_json::from_str(parts.next()?).ok()?;
    (about.setup == "website").then_some(Site {
        folder,
        on,
        answers,
        about,
    })
}

/// Where Caddy is for this processor, and its sum.
async fn program(processor: &str) -> Result<(String, String), Failure> {
    #[derive(Deserialize)]
    struct Release {
        assets: Vec<Asset>,
    }
    #[derive(Deserialize)]
    struct Asset {
        name: String,
        browser_download_url: String,
        #[serde(default)]
        digest: Option<String>,
    }
    let ending = match processor {
        "x86_64" | "amd64" => "_linux_amd64.tar.gz",
        "aarch64" | "arm64" => "_linux_arm64.tar.gz",
        "armv7l" => "_linux_armv7.tar.gz",
        _ => return Err(Failure::Processor(processor.to_owned())),
    };
    let url = "https://api.github.com/repos/caddyserver/caddy/releases/latest";
    let release: Release = web::json(url, None).await.map_err(|why| match why {
        web::Failure::NoAnswer(reason) => Failure::Offline(reason),
        why => Failure::Other(format!("{why:?}")),
    })?;
    let mut assets = release.assets.into_iter();
    let asset = assets.find(|one| one.name.ends_with(ending));
    let asset = asset.ok_or_else(|| Failure::Processor(processor.to_owned()))?;
    let sum = asset
        .digest
        .as_deref()
        .and_then(|sum| sum.strip_prefix("sha256:"));
    // What cannot be checked is not run.
    let sum =
        sum.ok_or_else(|| Failure::Other("There is no sum for the download of Caddy".into()))?;
    Ok((web::address(&asset.browser_download_url), sum.to_owned()))
}

/// Makes a site, or changes the one in `folder`. The first one on a server brings Caddy with it. After
/// `Admin(PasswordNeeded)` it can be called again and goes on where it was.
pub async fn put(
    connection: &Connection,
    folder: &str,
    mut about: About,
    password: Option<&str>,
) -> Result<(), Failure> {
    let there = look(connection).await?;
    let old = there.sites.iter().find(|site| site.folder == folder);
    let mut others = there.sites.iter().filter(|site| site.folder != folder);
    if others.any(|site| site.about.domain == about.domain) {
        return Err(Failure::SameAddress);
    }
    if there.taken {
        return Err(Failure::PortTaken);
    }
    if !there.ready {
        let (url, sum) = program(&there.processor).await?;
        say(connection, FETCH, &[&url, &sum], "").await?;
        say(connection, PREPARE, &[], "").await?;
        admin::done(connection, INSTALL, &[], password)
            .await
            .map_err(Failure::Admin)?;
    }
    if let Some(old) = old {
        about.other.clone_from(&old.about.other);
    }
    about.setup = "website".into();
    // One that is off stays off.
    let on = old.is_none_or(|old| old.on);
    write(connection, folder, &about, on, true).await
}

async fn write(
    connection: &Connection,
    folder: &str,
    about: &About,
    on: bool,
    keep: bool,
) -> Result<(), Failure> {
    let name = minecraft::safe_name(&about.name, "website");
    let title = about.name.replace('&', "&amp;").replace('<', "&lt;");
    let port = about.port.to_string();
    let on = if on { "on" } else { "off" };
    let input = if keep {
        serde_json::to_string(about).map_err(|error| Failure::Other(error.to_string()))?
    } else {
        String::new()
    };
    let arguments = [folder, &name, &about.domain, &port, on, &title];
    say(connection, PUT, &arguments, &input).await.map(drop)
}

pub async fn switch(connection: &Connection, site: &Site, on: bool) -> Result<(), Failure> {
    write(connection, &site.folder, &site.about, on, false).await
}

pub async fn delete(connection: &Connection, folder: &str, files: bool) -> Result<(), Failure> {
    let files = if files { "files" } else { "" };
    say(connection, DELETE, &[folder, files], "")
        .await
        .map(drop)
}

/// Ends Caddy, once there is no site any more, and closes what was opened for it.
pub async fn retire(
    connection: &Connection,
    opened: &[u16],
    password: Option<&str>,
) -> Result<(), admin::Failure> {
    admin::done(connection, UNINSTALL, &[], password).await?;
    machine::close(connection, opened, password).await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Asks the real one: `cargo test -p inkeeper-core -- --ignored`.
    #[tokio::test]
    #[ignore = "needs the internet"]
    async fn caddy_is_there() {
        for processor in ["x86_64", "aarch64", "armv7l"] {
            let (url, sum) = program(processor).await.unwrap();
            assert!(
                url.starts_with("https://github.com/") && sum.len() == 64,
                "{url} {sum}"
            );
        }
    }

    #[test]
    fn domains() {
        for (written, meant) in [
            ("Example.com", Some("example.com")),
            (" https://www.example.com/ ", Some("www.example.com")),
            ("example", None),
            ("10.0.0.1", None),
            ("a b.com", None),
            ("evil.com {", None),
            ("-a.com", None),
            ("a..com", None),
        ] {
            assert_eq!(domain(written).as_deref(), meant, "{written}");
        }
    }

    #[test]
    fn what_the_server_says() {
        let all = read(
            "processor x86_64\nready\nsite on\tno\t/h/websites/a\t{\"setup\":\"website\",\"name\":\"A b\",\"port\":3000}\nsite off\tno\t/h/x\t{}\nthat is all\n",
        );
        assert!(all.ready && !all.taken);
        assert_eq!(all.sites.len(), 1);
        assert_eq!(all.sites[0].about.port, 3000);
        assert!(all.sites[0].on && !all.sites[0].answers);
        assert_eq!(ports(&all.sites[0].about), [80]);
    }
}
