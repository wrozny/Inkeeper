//! What runs on the server while a Minecraft is set up, and the scripts that stay there.

/// Comes after `extract::PYTHON`. The first argument is the step. The input begins with the API key, or an empty line, and with the
/// files to fetch: a flag, the sum, the name and the address of each, separated by tabs, up to a line
/// with a dot. Then it stays open: when it ends, the user has cancelled or the connection is lost, and
/// everything stops and the draft goes.
pub(super) const SETUP: &str = r#"
export LC_ALL=C
step=$1 draft=$2
shift 2
base=$HOME/minecraft
programs=$HOME/.local/share/inkeeper/java
has() { command -v "$1" >/dev/null 2>&1; }
fail() { echo "$1" >&2; exit "${2:-1}"; }

IFS= read -r key
list=
while IFS= read -r line && [ "$line" != . ]; do
  list="$list$line
"
done

# The key goes to the program over its input, so that no other user of the server can see it.
get() {
  if has curl; then
    if [ "$1" = key ]; then printf 'header = "x-api-key: %s"\n' "$key"; fi |
      curl -gfsSL --retry 3 --connect-timeout 20 -K - -o "$2" -- "$3"
  else
    if [ "$1" = key ]; then printf 'header = x-api-key: %s\n' "$key"; fi |
      wget -q --tries=3 --timeout=60 --config=/dev/stdin -O "$2" -- "$3"
  fi
}
# A download that is not what it should be is never used.
is_right() {
  case ${#1} in
  40) [ "$(sha1sum < "$2" | cut -d' ' -f1)" = "$1" ] ;;
  64) [ "$(sha256sum < "$2" | cut -d' ' -f1)" = "$1" ] ;;
  *) [ -s "$2" ] ;;
  esac
}
one() {
  # Several come at once, so each has a file of its own for what goes wrong.
  if get "$1" "$4/$3" "$5" 2>"$4/.$3.error" && is_right "$2" "$4/$3"; then rm -f "$4/.$3.error"
  else { echo "$3"; cat "$4/.$3.error"; } >> "$draft/.failed" 2>/dev/null; fi
}
# Everything from the list into a folder, a few at a time.
fetch() {
  into=$1 tab=$(printf '\t') running=0
  mkdir -p "$into" || exit 1
  rm -f "$draft/.failed"
  before=$(du -sk "$into" | cut -f1)
  while :; do
    now=$(du -sk "$into" 2>/dev/null | cut -f1)
    echo "at $(((${now:-$before} - before) * 1024))"
    sleep 1
  done &
  ticks=$!
  while IFS=$tab read -r flag sum name url; do
    [ -n "$url" ] || continue
    one "$flag" "$sum" "$name" "$into" "$url" &
    running=$((running + 1))
    jobs_of="$jobs_of $!"
    if [ $running = 6 ]; then wait $jobs_of; running=0 jobs_of=; fi
  done <<END
$list
END
  wait $jobs_of
  jobs_of=
  kill $ticks 2>/dev/null
  if [ -s "$draft/.failed" ]; then
    df -Pk "$into" | awk 'NR==2 && $4 < 1024 { print "No space left on device" }' >&2
    head -n 6 "$draft/.failed" >&2
    exit 92
  fi
}
unpack() {
  mkdir -p "$2" && python3 -I -X utf8 -c "$PYTHON" "$1" "$2" || exit 1
  rm -f "$1"
}

main() {
  case $step in
  begin)
    mkdir -p "$draft" ;;
  drop)
    rm -rf -- "$draft" ;;
  # Where the Java is, and then its own folder.
  java)
    [ -x "$programs/$1/bin/java" ] && exit 0
    fetch "$draft/.java"
    mkdir -p "$draft/.java/new" "$programs" || exit 1
    tar -xzf "$draft/.java/java.tar.gz" -C "$draft/.java/new" --strip-components=1 || exit 1
    "$draft/.java/new/bin/java" -version >/dev/null 2>&1 || fail "Java does not run on this server"
    rm -rf "${programs:?}/$1"
    mv "$draft/.java/new" "$programs/$1" || exit 1
    rm -rf "$draft/.java" ;;
  # What the makers of a pack offer for servers, sometimes in a folder of its own.
  serverpack)
    fetch "$draft/.server"
    unpack "$draft/.server/pack.zip" "$draft/.server/all"
    from=$draft/.server/all
    while [ ! -d "$from/mods" ] && [ "$(ls -A "$from" | wc -l)" -eq 1 ]; do
      inner=$from/$(ls -A "$from")
      [ -d "$inner" ] || break
      from=$inner
    done
    cp -R "$from/." "$draft/" && rm -rf "$draft/.server" || exit 1
    [ -n "$(ls "$draft/mods" 2>/dev/null)" ] && echo "has mods"
    exit 0 ;;
  # What players get. Tells what is in it.
  pack)
    fetch "$draft/.pack"
    unpack "$draft/.pack/pack.zip" "$draft/.pack/all"
    [ -f "$draft/.pack/all/manifest.json" ] || fail "no manifest.json in the modpack"
    printf 'manifest '
    tr -d '\n\r' < "$draft/.pack/all/manifest.json"
    echo ;;
  overrides)
    # What the server pack has brought is made for servers and stays. With mods it is complete.
    if [ "$1" = all ] && [ -d "$draft/.pack/all/overrides" ]; then
      (cd "$draft/.pack/all/overrides" && find . -type d -exec mkdir -p "$draft/{}" \; &&
        find . -type f | while IFS= read -r file; do
          [ -e "$draft/$file" ] || mv "$file" "$draft/$file"
        done)
    fi
    rm -rf "$draft/.pack" ;;
  program)
    fetch "$draft/.program"
    mv "$draft/.program/server.jar" "$draft/server.jar" && rm -rf "$draft/.program"
    echo "starts -jar server.jar" ;;
  # The installer of a loader writes how it wants to be started into run.sh.
  loader)
    fetch "$draft/.program"
    cd "$draft" || exit 1
    mv .program/installer.jar .installer.jar && rm -rf .program run.sh
    "$programs/$1/bin/java" -jar .installer.jar --installServer > .installer.log 2>&1 </dev/null ||
      fail "$(tail -n 5 .installer.log)"
    rm -f .installer.jar .installer*.log installer*.log run.bat
    if [ -f run.sh ]; then
      starts=$(sed -n 's/^java \(.*[^ ]\) *"\$@".*$/\1/p' run.sh | head -n 1)
      rm -f run.sh
    else
      starts="-jar $(ls forge-*.jar 2>/dev/null | head -n 1)"
    fi
    [ -f user_jvm_args.txt ] && sed 's/^[[:space:]]*-Xm[xs]/# &/' user_jvm_args.txt > .args &&
      mv .args user_jvm_args.txt
    echo "starts $starts" ;;
  mods)
    fetch "$draft/mods" ;;
  # One more mod for a server that is there. None of its files is replaced.
  add)
    fetch "$draft"
    rm -f "$draft/.failed"
    for file in "$draft"/*; do
      [ -e "$1/mods/${file##*/}" ] || mv "$file" "$1/mods/" || exit 1
    done
    rm -rf -- "$draft"
    printf '%s\n' "$2" > "$1/.inkeeper.new" && mv "$1/.inkeeper.new" "$1/inkeeper.json" ;;
  finish)
    cd "$draft" || exit 1
    printf '%s\n' "$2" > inkeeper.json
    printf '%s' "$3" > start.sh
    printf '%s' "$4" > stop.sh
    chmod 755 start.sh stop.sh
    echo "eula=true" > eula.txt
    [ -f server.properties ] || echo "motd=$1" > server.properties
    grep -v '^server-port=' server.properties > .properties
    echo "server-port=$5" >> .properties
    mv .properties server.properties
    rm -f .failed
    mkdir -p logs mods
    place=$base/$1 number=1
    while [ -e "$place" ]; do
      number=$((number + 1))
      place=$base/$1-$number
    done
    cd "$base" && mv -- "$draft" "$place" && echo "place $place" ;;
  esac
}

exec 3<&0
main "$@" 3<&- </dev/null &
work=$!
(
  cat <&3
  # Everything that belongs to this session, and nothing else.
  trap '' TERM
  kill -TERM 0
  sleep 1
  rm -rf -- "$draft"
) >/dev/null 2>&1 &
watch=$!
exec 3<&-
wait $work
status=$?
kill $watch 2>/dev/null
exit $status
"#;

/// Functions of the scripts that stay, which are also used to look after a server from here.
pub(super) const RUNNING: &str = r#"
# Whether the game runs in this folder. The number alone could belong to another program by now.
running() {
  pid=$(cat .server.pid 2>/dev/null) && [ -n "$pid" ] &&
    [ "$(readlink "/proc/$pid/cwd" 2>/dev/null)" = "$(pwd -P)" ]
}
"#;

pub(super) const START: &str = r#"
if running; then echo "It is already running."; exit 0; fi
rm -f .server.pid
mkdir -p logs
# The console of the game. Whatever is written into it is a command, for example:
#   echo "say hello" > .console
[ -p .console ] || { rm -f .console; mkfifo -m 600 .console; } || exit 1
own=setsid
command -v setsid >/dev/null 2>&1 || own=nohup
$own sh -c 'echo $$ > .server.pid; exec "$@" 0<>.console' sh "$JAVA" -Xms1G "-Xmx$MEMORY" \
  @STARTS@ nogui > logs/console.log 2>&1 < /dev/null &
tries=0
while [ $tries -lt 5 ]; do
  sleep 1
  tries=$((tries + 1))
  if [ $tries -ge 3 ] && running; then
    echo "Started. Follow it with: tail -f $(pwd)/logs/console.log"
    exit 0
  fi
done
echo "It has ended right after the start:" >&2
tail -n 8 logs/console.log >&2
exit 1
"#;

pub(super) const STOP: &str = r#"
if ! running; then echo "It is not running."; exit 0; fi
echo stop > .console
tries=0
while running; do
  tries=$((tries + 1))
  if [ $tries -gt 180 ]; then
    echo "It has not ended within three minutes. It may still be saving the world." >&2
    exit 1
  fi
  sleep 1
done
rm -f .server.pid
echo "Stopped."
"#;

/// What the server is like and which Minecrafts are on it. Everything on lines of their own.
pub(super) const LOOK: &str = r#"
export LC_ALL=C
has() { command -v "$1" >/dev/null 2>&1; }
echo "processor $(uname -m)"
[ -f /etc/alpine-release ] && echo "musl"
echo "memory $(awk '/^MemTotal/ { print int($2 / 1024) }' /proc/meminfo 2>/dev/null)"
echo "room $(df -Pk "$HOME" | awk 'NR == 2 { print int($4 / 1024) }')"
has curl || has wget || echo "lacks curl"
has tar || echo "lacks tar"
has python3 || echo "lacks python3"
for file in "$HOME"/minecraft/*/inkeeper.json; do
  [ -f "$file" ] || continue
  cd "${file%/*}" || continue
  state=off
  if running; then
    state=starting
    grep -q 'Done (' logs/console.log 2>/dev/null && state=on
  fi
  printf 'server %s\t%s\t' $state "$(pwd)"
  tr -d '\n\r' < inkeeper.json
  echo
done
echo "that is all"
"#;
