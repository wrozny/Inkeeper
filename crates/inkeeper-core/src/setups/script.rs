//! What runs on the server while a Minecraft is set up, and the scripts that stay there.

/// Comes after `extract::PYTHON`, `UPDATE`, `RUNNING` and `COPIES`. The first argument is the step. The input begins with
/// the API key and with what `inkeeper.json` has to say, both may be an empty line. Then come the files
/// to fetch: a flag, the sum, the name and the address of each, separated by tabs, up to a line with a
/// dot. Then it stays open: when it ends, the user has cancelled or the connection is lost, and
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
IFS= read -r about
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
  # Which files a pack has brought, as they are before anybody changes them.
  remember)
    rm -f "$draft/.failed"
    python3 -I -X utf8 -c "$UPDATE" remember "$draft" || exit 1 ;;
  listed)
    [ ! -f "$1/.inkeeper-files" ] || echo "list $1/.inkeeper-files" ;;
  names)
    python3 -I -X utf8 -c "$UPDATE" names "$1" "$draft" "$2" || exit 1 ;;
  # What is in the old folder and does not come from the pack goes into the new one.
  merge)
    python3 -I -X utf8 -c "$UPDATE" merge "$1" "$draft" "$2" "$3" "$4" || exit 1 ;;
  # The new folder takes the place of the old one, which stays as a copy.
  swap)
    (cd "$1" && running) && fail "it was started again meanwhile"
    place_for_copy "${1##*/}"
    # Between these two there is no server, so nothing may stop them.
    trap '' TERM
    mv -- "$1" "$place" || exit 1
    mv -- "$draft" "$1" || { mv -- "$place" "$1"; exit 1; }
    note_time "$place"
    thin_out "${1##*/}" "$2"
    echo "backup $place" ;;
  # A copy of a server that may go on running.
  backup)
    cd "$1" || exit 1
    if running; then
      grep -q 'Done (' logs/console.log 2>/dev/null || fail "It is still starting."
      # The game brings its files up to date and leaves them alone until the end.
      # Without one that reads, writing to its console would wait forever.
      trap 'if running; then echo save-on > .console; fi' EXIT
      trap 'exit 1' TERM
      before=$(wc -l < logs/console.log) tries=0
      echo save-off > .console
      echo "save-all flush" > .console
      until sed "1,${before}d" logs/console.log | grep -Eq 'Saved the (game|world)'; do
        tries=$((tries + 1))
        [ $tries -le 120 ] && running || break
        sleep 1
      done
    fi
    size=$(du -sk . | cut -f1)
    room=$(df -Pk "$base" | awk 'NR == 2 { print $4 }')
    [ "${room:-0}" -gt $((size + 262144)) ] || fail "No space left on device"
    echo "of $((size * 1024))"
    while sleep 1; do
      now=$(du -sk "$draft" 2>/dev/null | cut -f1)
      echo "at $((${now:-0} * 1024))"
    done &
    ticks=$!
    status=0
    for one in * .[!.]* ..?*; do
      case $one in .console | .server.pid) continue ;; esac
      [ -e "$one" ] || [ -L "$one" ] || continue
      cp -a -- "$one" "$draft/" || { status=1; break; }
    done
    kill $ticks 2>/dev/null
    [ $status = 0 ] || exit 1
    place_for_copy "${1##*/}"
    note_time "$draft"
    mv -- "$draft" "$place" || exit 1
    thin_out "${1##*/}" "$2" ;;
  # One more mod for a server that is there. None of its files is replaced, but another version of the
  # mod is taken out.
  add)
    fetch "$draft"
    rm -f "$draft/.failed"
    printf '%s\n' "$3" | while IFS= read -r name; do
      [ -z "$name" ] && continue
      mkdir -p "$1/mods-removed" && mv -f -- "$1/mods/$name" "$1/mods-removed/$name" || exit 1
    done || exit 1
    for file in "$draft"/*; do
      [ -e "$1/mods/${file##*/}" ] || mv "$file" "$1/mods/" || exit 1
    done
    rm -rf -- "$draft"
    # What was taken out before is there again.
    printf '%s\n' "$2" | while IFS= read -r name; do
      [ -z "$name" ] || rm -f -- "$1/mods-removed/$name"
    done
    printf '%s\n' "$about" > "$1/.inkeeper.new" && mv "$1/.inkeeper.new" "$1/inkeeper.json" ;;
  scripts)
    cd "$draft" || exit 1
    printf '%s\n' "$about" > inkeeper.json
    printf '%s' "$1" > start.sh
    printf '%s' "$2" > stop.sh
    chmod 755 start.sh stop.sh
    rm -f .failed
    mkdir -p logs mods ;;
  finish)
    cd "$draft" || exit 1
    echo "eula=true" > eula.txt
    [ -f server.properties ] || echo "motd=$1" > server.properties
    grep -v '^server-port=' server.properties > .properties
    echo "server-port=$2" >> .properties
    mv .properties server.properties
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

/// Brings a new version of a pack together with what has grown in the old folder. Sums tell what the
/// owner has changed: what is as the pack had brought it belongs to the pack, all the rest stays.
pub(super) const UPDATE: &str = r#"
UPDATE='
import hashlib, json, os, re, shutil, sys, time

LIST, ASIDE = ".inkeeper-files", "new-from-pack"
# The loader and the game bring these themselves, or nobody misses them.
FRESH = {"libraries", "versions", ".fabric", "logs", "crash-reports", ".console", ".server.pid", "inkeeper.json", ASIDE}

def files(folder):
    for place, inner, names in os.walk(folder):
        links = [name for name in inner if os.path.islink(os.path.join(place, name))]
        for path in (os.path.join(place, name) for name in names + links):
            if os.path.islink(path) or os.path.isfile(path):
                yield os.path.relpath(path, folder).replace(os.sep, "/")

def sum_of(path):
    if os.path.islink(path):
        return "link to " + os.readlink(path)
    found = hashlib.sha1()
    with open(path, "rb") as file:
        for part in iter(lambda: file.read(1 << 20), b""):
            found.update(part)
    return found.hexdigest()

def read(path):
    with open(path, encoding="utf-8", errors="surrogateescape", newline="") as file:
        return file.read()

# Without a pack nobody has noted what came with it: all the files there are those of the owner.
def brought(path):
    return json.loads(read(path)) if os.path.isfile(path) else {}

def write(path, text):
    with open(path, "w", encoding="utf-8", errors="surrogateescape", newline="") as file:
        file.write(text)

def remember(folder):
    ours = {LIST, "start.sh", "stop.sh"}
    write(os.path.join(folder, LIST), json.dumps({
        one: sum_of(os.path.join(folder, one)) for one in files(folder) if one not in ours}))

def names(old, new, listed):
    def say(word, names):
        for name in sorted(names):
            if "\n" not in name:
                print(word, name)
    def inside(folder, name):
        try:
            return os.listdir(os.path.join(folder, name))
        except OSError:
            return []
    say("was", [one[5:] for one in brought(listed) if one.startswith("mods/") and one.count("/") == 1])
    say("has", inside(old, "mods"))
    say("off", inside(old, "mods-removed"))
    say("new", inside(new, "mods"))

def merge(old, new, listed, leave, drop):
    before, now = brought(listed), brought(os.path.join(new, LIST))
    leave = set(leave.split("\n"))
    top = lambda one: one.split("/")[0]
    def stays(one):
        is_program = "/" not in one and one.endswith(".jar")
        return not (top(one) in FRESH or one.startswith(".inkeeper") or is_program or one in leave)

    for name in filter(None, drop.split("\n")):
        os.makedirs(os.path.join(new, "mods-removed"), exist_ok=True)
        os.replace(os.path.join(new, "mods", name), os.path.join(new, "mods-removed", name))
    # A world belongs to those who play in it, whatever the pack brings.
    worlds = {one for one in os.listdir(old) if os.path.isfile(os.path.join(old, one, "level.dat"))}
    for world in worlds:
        shutil.rmtree(os.path.join(new, world), ignore_errors=True)
    # What the owner has deleted does not come back.
    for one in before:
        there = os.path.join(new, one)
        if one in now and stays(one) and top(one) not in worlds and not os.path.lexists(os.path.join(old, one)):
            if os.path.lexists(there):
                os.remove(there)

    todo, both = [], set()
    for one in filter(stays, files(old)):
        if top(one) not in worlds and one != "start.sh":
            is_now = sum_of(os.path.join(old, one))
            if before.get(one) == is_now:
                continue
            if now.get(one) not in (None, before.get(one), is_now):
                both.add(one)
        todo.append(one)
    # The new loader is started in another way. All the rest of the script may be the work of the owner.
    start = os.path.join(new, "start.sh")
    if "start.sh" in todo:
        way = re.compile(r"@libraries/\S+|-jar \S+")
        theirs, ours = read(os.path.join(old, "start.sh")), read(start)
        if len(way.findall(theirs)) == len(way.findall(ours)) == 1:
            write(start, way.sub(lambda _: way.search(ours).group(), theirs))
            todo.remove("start.sh")
        else:
            both.add("start.sh")

    sizes = {one: os.lstat(os.path.join(old, one)).st_size for one in todo}
    if shutil.disk_usage(new).free < sum(sizes.values()) + (256 << 20):
        sys.exit("No space left on device")
    print("of", sum(sizes.values()), flush=True)
    done = told = 0
    for one in todo:
        here, there = os.path.join(old, one), os.path.join(new, one)
        os.makedirs(os.path.dirname(there), exist_ok=True)
        if one in both:
            aside = os.path.join(new, ASIDE, one)
            os.makedirs(os.path.dirname(aside), exist_ok=True)
            os.replace(there, aside)
        elif os.path.isdir(there) and not os.path.islink(there):
            shutil.rmtree(there)
        elif os.path.lexists(there):
            os.remove(there)
        shutil.copy2(here, there, follow_symlinks=False)
        done += sizes[one]
        if time.time() - told > 0.3:
            told = time.time()
            print("at", done, flush=True)
    for one in sorted(both):
        print("kept", one.replace("\n", " "))

{"remember": remember, "names": names, "merge": merge}[sys.argv[1]](*sys.argv[2:])
'
"#;

/// Functions of the scripts that stay, which are also used to look after a server from here.
/// Whether a program of the server listens on this port. Needs `has`.
pub(super) const LISTENS: &str = r#"
listens() {
  if has ss; then [ -n "$(ss -ltn "sport = :$1" 2>/dev/null | sed 1d)" ]
  else grep -qi ":$(printf %04X "$1") [0-9A-F]*:0000 0A " /proc/net/tcp /proc/net/tcp6 2>/dev/null; fi
}
"#;

pub(super) const RUNNING: &str = r#"
# Whether the game runs in this folder. The number alone could belong to another program by now.
running() {
  pid=$(cat .server.pid 2>/dev/null) && [ -n "$pid" ] &&
    [ "$(readlink "/proc/$pid/cwd" 2>/dev/null)" = "$(pwd -P)" ]
}
"#;

/// Copies of servers in `backups`.
pub(super) const COPIES: &str = r#"
base=$HOME/minecraft
# Which server a copy is of, on which day it was made and which one it is on that day.
name_of_copy() {
  of= day= number=1
  one=${1##*/}
  case $one in
  *-[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]) ;;
  *-[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]-[0-9]*)
    number=${one##*-} one=${one%-*} ;;
  *) return 1 ;;
  esac
  case $number in *[!0-9]*) return 1 ;; esac
  of=${one%-????-??-??}
  day=${one#"$of"-}
}
# All of a server, the oldest first: the day, the number and the path.
copies_of() {
  for copy in "$base/backups/$1"-*; do
    [ -f "$copy/inkeeper.json" ] && ! [ -L "$copy" ] && name_of_copy "$copy" && [ "$of" = "$1" ] &&
      echo "$day $number $copy"
  done | sort -k 1,1 -k 2,2n
}
# The next one of this day, also when earlier ones are gone, so that the order stays right.
place_for_copy() {
  mkdir -p "$base/backups" || exit 1
  today=$(date +%Y-%m-%d)
  last=$(copies_of "$1" | sed -n "s/^$today \([0-9]*\) .*/\1/p" | tail -n 1)
  next=$((${last:-0} + 1))
  while :; do
    place=$base/backups/$1-$today
    [ $next = 1 ] || place=$place-$next
    [ -e "$place" ] || return 0
    next=$((next + 1))
  done
}
note_time() { date '+%Y-%m-%d %H:%M' > "$1/.inkeeper-copied"; }
# It gets another name first, so that no half of one is ever left among the others.
delete_copy() {
  doomed=$base/.inkeeper-deleted-$$
  mv -- "$1" "$doomed" && rm -rf -- "$doomed"
}
# Deletes the oldest ones until no more than this many are left, or none for 0.
thin_out() {
  [ "$2" -gt 0 ] || return 0
  many=$(copies_of "$1" | wc -l)
  copies_of "$1" | cut -d' ' -f3- | while IFS= read -r copy && [ $many -gt "$2" ]; do
    delete_copy "$copy" || exit 1
    many=$((many - 1))
  done
}
is_copy() {
  one=${1##*/}
  [ -n "$one" ] && [ "$1" -ef "$base/backups/$one" ] && [ -f "$1/inkeeper.json" ] || {
    echo "There is no copy of Inkeeper in $1" >&2
    exit 1
  }
}
is_server() {
  one=${1##*/}
  [ -n "$one" ] && [ "$1" -ef "$base/$one" ] && [ -f "$1/inkeeper.json" ] || {
    echo "There is no server of Inkeeper in $1" >&2
    exit 1
  }
}
"#;

/// Tells about the copies of the server in a folder, or about those of all that are gone.
pub(super) const COPIES_LIST: &str = r#"
export LC_ALL=C
for copy in "$base"/backups/*; do
  [ -f "$copy/inkeeper.json" ] && ! [ -L "$copy" ] || continue
  name_of_copy "$copy"
  if [ -n "$1" ]; then [ "$of" = "${1##*/}" ] || continue
  elif [ -n "$of" ] && [ -f "$base/$of/inkeeper.json" ]; then continue; fi
  printf 'copy %s\t%s\t%s\t%s\t%s\t' "$(du -sk "$copy" 2>/dev/null | cut -f1)" "$day" "$number" \
    "$(head -n 1 "$copy/.inkeeper-copied" 2>/dev/null)" "$copy"
  tr -d '\n\r\t' < "$copy/inkeeper.json"
  echo
done
"#;

pub(super) const RESTORE: &str = r#"
is_server "$1"
is_copy "$2"
if (cd "$1" && running); then echo "It is still running." >&2; exit 1; fi
cat > "$2/.inkeeper.new" && [ -s "$2/.inkeeper.new" ] || exit 1
place_for_copy "${1##*/}"
# Between these two there is no server, so nothing may stop them.
trap '' HUP TERM
mv -- "$1" "$place" || exit 1
mv -- "$2" "$1" || { mv -- "$place" "$1"; exit 1; }
note_time "$place"
cd "$1" || exit 1
mv .inkeeper.new inkeeper.json
rm -f .inkeeper-copied .server.pid
{ grep -v '^server-port=' server.properties; echo "server-port=$3"; } > .properties &&
  mv .properties server.properties
"#;

pub(super) const DELETE_COPY: &str = r#"
is_copy "$1"
delete_copy "$1"
"#;

pub(super) const KEEP_COPIES: &str = r#"
is_server "$1"
cat > "$1/.inkeeper.new" && [ -s "$1/.inkeeper.new" ] && mv "$1/.inkeeper.new" "$1/inkeeper.json" || exit 1
thin_out "${1##*/}" "$2"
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

/// Deletes a server, after `RUNNING`. It gets another name first, so that no half of one is ever left
/// among the others.
pub(super) const DELETE: &str = r#"
base=$HOME/minecraft name=${1##*/}
[ -n "$name" ] && [ "$1" -ef "$base/$name" ] && [ -f "$1/inkeeper.json" ] || {
  echo "There is no server of Inkeeper in $1" >&2
  exit 1
}
cd "$1" || exit 1
if running; then sh ./stop.sh >&2 || exit 1; fi
doomed=$base/.inkeeper-deleted-$$
cd "$base" && mv -- "$name" "$doomed" && rm -rf -- "$doomed"
"#;

/// Runs a script in bash, whose `read` knows the arrow keys and what was typed before, or in `sh`.
pub(super) const IN_BASH: &str = r#"
own=sh
command -v bash >/dev/null 2>&1 && own=bash
exec "$own" -c "$1" "$own" "$2" "$3"
"#;

/// The console of a game in a terminal, after `RUNNING`. It lives beside the game, which keeps running
/// when it ends. The folder is looked for anew each time, because an update puts another in its place.
pub(super) const CONSOLE: &str = r#"
folder=$1 off=$2
cd "$folder" || exit 1
tail -n 500 -F "$folder/logs/console.log" 2>/dev/null </dev/null &
tail=$!
trap 'kill $tail 2>/dev/null' EXIT
if [ -n "$BASH_VERSION" ]; then
  # Names of files are no help here.
  bind 'set disable-completion on' 2>/dev/null
  ask() { IFS= read -e -r line && { [ -z "$line" ] || history -s -- "$line"; }; }
else
  trap 'exit 130' HUP INT TERM
  ask() { IFS= read -r line; }
fi
while ask; do
  [ -n "$line" ] || continue
  # Without the game nobody reads there, and writing would wait for ever.
  if cd "$folder" 2>/dev/null && running && [ -p .console ]; then
    printf '%s\n' "$line" > .console
  else
    printf '%s\n' "$off"
  fi
done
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
user=$(id -un)
has systemctl && echo "can-boot"
sed 's/^/opened /' "$HOME/.local/share/inkeeper/ports" 2>/dev/null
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
  systemctl is-enabled --quiet "$(unit_of "$(pwd)")" 2>/dev/null && echo "boots $(pwd)"
done
left=0
for copy in "$HOME"/minecraft/backups/*/inkeeper.json; do
  [ -f "$copy" ] || continue
  name_of_copy "${copy%/*}"
  [ -n "$of" ] && [ -f "$base/$of/inkeeper.json" ] || left=$((left + 1))
done
echo "left-copies $left"
echo "that is all"
"#;
