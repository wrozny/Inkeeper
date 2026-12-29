//! What a service needs from the machine it is on: to start with it, and to be reached from outside.

use crate::{
    admin::{self, Failure},
    command,
    connection::Connection,
};
use std::time::Duration;
use tokio::{net::TcpStream, time::timeout};

/// Names the unit of systemd that starts the service in a folder. `$user` is the one it belongs to.
pub(super) const UNIT: &str = r#"
unit_of() {
  printf 'inkeeper-%s-%s.service' "$user" "$(printf '%s' "${1##*/}" | tr -c 'A-Za-z0-9._-' _)"
}
"#;

/// The scripts start and stop it as they do by hand. The unit stays active after the start, so that
/// systemd saves the world with `stop.sh` before the machine goes down.
const BOOT: &str = r#"
unit=$(unit_of "$1") file=/etc/systemd/system/$(unit_of "$1")
command -v systemctl >/dev/null || { echo "This server has no systemd" >&2; exit 1; }
if [ "$2" = off ]; then
  systemctl disable "$unit" >/dev/null 2>&1
  rm -f "$file" && systemctl daemon-reload
  exit
fi
# In a unit a percent sign has a meaning.
folder=$(printf '%s' "$1" | sed 's/%/%%/g')
cat > "$file" <<END || exit 1
[Unit]
Description=${1##*/} (set up by Inkeeper)
Wants=network-online.target
After=network-online.target

[Service]
Type=oneshot
RemainAfterExit=yes
User=$user
WorkingDirectory=$folder
ExecStart=/bin/sh ./start.sh
ExecStop=/bin/sh ./stop.sh
TimeoutStopSec=200

[Install]
WantedBy=multi-user.target
END
systemctl daemon-reload && systemctl enable "$unit" 2>&1 || exit 1
# It runs already, so this starts nothing. From now on systemd also stops it.
if [ "$3" = running ]; then systemctl start --no-block "$unit"; fi
exit 0
"#;

/// Whether the service in this folder starts together with the machine.
pub async fn boot(
    connection: &Connection,
    folder: &str,
    on: bool,
    running: bool,
    password: Option<&str>,
) -> Result<(), Failure> {
    let on = if on { "on" } else { "off" };
    let running = if running { "running" } else { "" };
    let script = [UNIT, BOOT].concat();
    admin::done(connection, &script, &[folder, on, running], password)
        .await
        .map(drop)
}

/// Lets others in at some ports, or no longer. Only what this script has added is ever taken away: it
/// says `opened` for that. The rule goes into the running firewall and into the file it is read from
/// at the next start.
const PORTS: &str = r#"
do=$1
shift
has() { command -v "$1" >/dev/null 2>&1; }

if has ufw && ufw status | grep -q '^Status: active'; then
  for port; do
    if [ "$do" = close ]; then ufw delete allow "$port/tcp" >/dev/null 2>&1
    elif ! ufw status | grep -Eq "^$port(/tcp)? +ALLOW +Anywhere"; then
      ufw allow "$port/tcp" >/dev/null || exit 1
      echo "opened $port"
    fi
  done
  exit 0
fi

if has firewall-cmd && firewall-cmd --state >/dev/null 2>&1; then
  for port; do
    if [ "$do" = close ]; then
      firewall-cmd -q --remove-port="$port/tcp"
      firewall-cmd -q --permanent --remove-port="$port/tcp"
    elif ! firewall-cmd -q --query-port="$port/tcp"; then
      firewall-cmd -q --add-port="$port/tcp" && firewall-cmd -q --permanent --add-port="$port/tcp" || exit 1
      echo "opened $port"
    fi
  done
  exit 0
fi

has iptables || exit 0
# Puts the rule before the others of its chain. The file is only replaced by one that can be read.
keep() {
  grep -Fxq -- "$rule" "$file" && return
  new=$(mktemp) || return 1
  awk -v rule="$rule" '
    /^\*/ { filter = ($0 == "*filter") }
    filter && !done && (/^-A INPUT / || /^COMMIT/) { print rule; done = 1 }
    { print }' "$file" > "$new" &&
    $table-restore --test < "$new" && cat "$new" > "$file"
  kept=$?
  rm -f "$new"
  return $kept
}
for table in iptables ip6tables; do
  has $table || continue
  rules=$($table -w -S INPUT) || { [ $table = iptables ] && exit 1; continue; }
  file=
  if [ $table = iptables ]; then set -- "$@" /etc/iptables/rules.v4 /etc/sysconfig/iptables
  else set -- "$@" /etc/iptables/rules.v6 /etc/sysconfig/ip6tables; fi
  count=$(($# - 2)) at=0 ports=
  for one; do
    at=$((at + 1))
    if [ $at -le $count ]; then ports="$ports $one"
    elif [ -z "$file" ] && [ -f "$one" ]; then file=$one; fi
  done
  set -- $ports
  for port; do
    rule="-A INPUT -p tcp -m tcp --dport $port -m comment --comment Inkeeper -j ACCEPT"
    if [ "$do" = close ]; then
      while $table -w -D ${rule#-A } 2>/dev/null; do :; done
      if [ -n "$file" ] && grep -Fxq -- "$rule" "$file"; then
        new=$(mktemp) || exit 1
        grep -Fxv -- "$rule" "$file" > "$new" && cat "$new" > "$file"
        rm -f "$new"
      fi
      continue
    fi
    # Without a rule that could stop anybody there is nothing to open.
    printf '%s\n' "$rules" | grep -Eq '^-P INPUT (DROP|REJECT)' ||
      printf '%s\n' "$rules" | grep '^-A INPUT' | grep -qv -- '-j ACCEPT' || continue
    if ! $table -w -C ${rule#-A } 2>/dev/null; then
      $table -w -I INPUT 1 ${rule#-A INPUT } || exit 1
      echo "opened $port"
    fi
    if [ -z "$file" ]; then echo unsaved
    else keep || { echo "The rule works, but could not be written to $file" >&2; exit 1; }; fi
  done
done
exit 0
"#;

/// Which ports were opened from here, so that they can be closed again.
const REMEMBER: &str = r#"
folder=$HOME/.local/share/inkeeper file=$HOME/.local/share/inkeeper/ports
mkdir -p "$folder" && touch "$file" || exit 1
do=$1
shift
for port; do
  grep -Fxv "$port" "$file" > "$file.new"
  if [ "$do" = open ]; then echo "$port" >> "$file.new"; fi
  mv "$file.new" "$file" || exit 1
done
"#;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Opened {
    Yes,
    /// Until the machine starts again: nobody knows where its firewall keeps the rules.
    ForNow,
    /// The firewall of the server lets everybody in, so another one is in the way.
    NothingBlocks,
}

pub async fn open(
    connection: &Connection,
    ports: &[u16],
    password: Option<&str>,
) -> Result<Opened, Failure> {
    let said = change("open", connection, ports, password).await?;
    let opened: Vec<u16> = (said.lines())
        .filter_map(|line| line.strip_prefix("opened ")?.parse().ok())
        .collect();
    remember("open", connection, &opened).await?;
    Ok(if said.lines().any(|line| line == "unsaved") {
        Opened::ForNow
    } else if opened.is_empty() {
        Opened::NothingBlocks
    } else {
        Opened::Yes
    })
}

pub async fn close(
    connection: &Connection,
    ports: &[u16],
    password: Option<&str>,
) -> Result<(), Failure> {
    if ports.is_empty() {
        return Ok(());
    }
    change("close", connection, ports, password).await?;
    remember("close", connection, ports).await
}

/// Those of these ports that were opened from here, as the server knows it now.
pub async fn opened(connection: &Connection, among: &[u16]) -> Result<Vec<u16>, Failure> {
    let list = r#"cat "$HOME/.local/share/inkeeper/ports" 2>/dev/null; exit 0"#;
    let line = command::script(list, &[]);
    let output = command::run(connection, &line, None, command::LIMIT).await;
    let output = output.map_err(|error| Failure::Gone(error.to_string()))?;
    let known = String::from_utf8_lossy(&output.out);
    let mut known: Vec<u16> = known.lines().filter_map(|line| line.parse().ok()).collect();
    known.retain(|port| among.contains(port));
    Ok(known)
}

fn words<'a>(what: &'a str, ports: &'a [String]) -> Vec<&'a str> {
    let ports = ports.iter().map(String::as_str);
    std::iter::once(what).chain(ports).collect()
}

async fn change(
    what: &str,
    connection: &Connection,
    ports: &[u16],
    password: Option<&str>,
) -> Result<String, Failure> {
    let ports: Vec<String> = ports.iter().map(u16::to_string).collect();
    admin::done(connection, PORTS, &words(what, &ports), password).await
}

async fn remember(what: &str, connection: &Connection, ports: &[u16]) -> Result<(), Failure> {
    if ports.is_empty() {
        return Ok(());
    }
    let ports: Vec<String> = ports.iter().map(u16::to_string).collect();
    let words: Vec<&[u8]> = (words(what, &ports).into_iter())
        .map(str::as_bytes)
        .collect();
    let line = command::script(REMEMBER, &words);
    let gone = |error: russh::Error| Failure::Gone(error.to_string());
    let output = command::run(connection, &line, None, command::LIMIT).await;
    match output.map_err(gone)? {
        output if output.status == Some(0) => Ok(()),
        output => {
            let said = String::from_utf8_lossy(&output.errors);
            Err(Failure::Other(said.trim().to_owned()))
        }
    }
}

/// Whether this computer gets through to all of these ports, as somebody else on the internet would.
pub async fn is_reachable(host: &str, ports: &[u16]) -> bool {
    for port in ports {
        let answer = timeout(Duration::from_secs(5), TcpStream::connect((host, *port))).await;
        if !matches!(answer, Ok(Ok(_))) {
            return false;
        }
    }
    true
}

/// The address the domain has to get, if it does not lead to the server yet.
pub async fn missing_record(domain: &str, host: &str) -> Option<String> {
    let find = |name: String| async move {
        let found = tokio::net::lookup_host((name, 80)).await;
        let all = found.map(|all| all.map(|one| one.ip()).collect::<Vec<_>>());
        all.unwrap_or_default()
    };
    let server = find(host.to_owned()).await;
    let there = find(domain.to_owned()).await;
    // Without a connection to the internet nobody can tell.
    let wanted = server.iter().find(|one| one.is_ipv4()).or(server.first())?;
    (!there.iter().any(|one| server.contains(one))).then(|| wanted.to_string())
}
