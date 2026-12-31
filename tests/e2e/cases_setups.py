"""Scenarios of the services: Minecraft servers, with an internet that consists of this file."""

import hashlib
import http.server
import io
import json
import shutil
import socket
import tarfile
import threading
import time
import urllib.parse
import zipfile

from cases_window import PYTHON, SUDO_ANY, connected, enter, says, tool, with_files
from harness import case, free_port

KEY = "$2a$10$good.key/of-the-test"
# Plays the game and the installer of Forge.
JAVA = """#!/bin/sh
case "$*" in
*-version*) exit 0 ;;
*--installServer*)
  mkdir -p libraries
  printf '#!/bin/sh\\n# Forge\\njava @user_jvm_args.txt @libraries/%s/unix_args.txt "$@"\\n' "$(cat .installer.jar)" > run.sh
  printf '# -Xmx4G\\n-Xmx4G\\n' > user_jvm_args.txt
  exit 0 ;;
esac
echo "started with $*"
echo "[Server thread/INFO]: Done (1.2s)! For help, type help"
while IFS= read -r line; do
  echo "command $line"
  [ "$line" = stop ] && exit 0
  [ "$line" = "save-all flush" ] && echo "Saved the game"
done
"""


def zipped(**files):
    made = io.BytesIO()
    with zipfile.ZipFile(made, "w") as archive:
        for name, content in files.items():
            archive.writestr(name.replace("__", "/"), content)
    return made.getvalue()


def java():
    made = io.BytesIO()
    with tarfile.open(fileobj=made, mode="w:gz") as archive:
        info = tarfile.TarInfo("jdk-17-jre/bin/java")
        info.mode, info.size = 0o755, len(JAVA.encode())
        archive.addfile(info, io.BytesIO(JAVA.encode()))
    return made.getvalue()


class Web:
    """All pages of the internet that the app asks. `slow` holds back what the server downloads."""

    def __init__(self):
        self.pages, self.asked, self.slow = {}, [], 0
        web = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                self.rfile.read(int(self.headers.get("content-length", 0)))
                path = urllib.parse.unquote(self.path.lstrip("/"))
                key = self.headers.get("x-api-key")
                web.asked.append((path, key))
                content = web.pages.get(path.split("?")[0])
                if "curseforge.com" in path or "forgecdn.net" in path:
                    if key != KEY:
                        return self.send_error(403)
                elif key:
                    return self.send_error(400, "the key belongs to CurseForge only")
                if content is None:
                    return self.send_error(404)
                if not isinstance(content, bytes):
                    content = json.dumps(content).encode()
                self.send_response(200)
                self.send_header("content-length", str(len(content)))
                self.end_headers()
                if path.endswith((".jar", ".zip")):
                    self.wfile.write(content[:10])
                    time.sleep(web.slow)
                    content = content[10:]
                self.wfile.write(content)

            do_POST = do_GET

            def log_message(self, *_):
                pass

            def handle(self):
                try:
                    super().handle()
                except OSError:
                    pass

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.server.daemon_threads = True
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.address = f"http://127.0.0.1:{self.server.server_port}"

        package = java()
        self.pages["dl.test/java.tar.gz"] = package
        self.pages["api.adoptium.net/v3/assets/latest/17/hotspot"] = [{"binary": {"package": {
            "link": "https://dl.test/java.tar.gz", "size": len(package),
            "checksum": hashlib.sha256(package).hexdigest()}}}]
        jar = b"the game itself"
        self.pages["dl.test/server.jar"] = jar
        self.pages["launchermeta.mojang.com/mc/game/version_manifest_v2.json"] = {"versions": [
            {"id": "26.1-snapshot", "type": "snapshot", "url": "https://dl.test/none"},
            {"id": "1.20.1", "type": "release", "url": "https://dl.test/1.20.1.json"},
            {"id": "1.8.9", "type": "release", "url": "https://dl.test/none"}]}
        self.pages["dl.test/1.20.1.json"] = {"javaVersion": {"majorVersion": 17}, "downloads": {"server": {
            "url": "https://dl.test/server.jar", "size": len(jar), "sha1": hashlib.sha1(jar).hexdigest()}}}
        for version in ("47.4.13", "47.4.14"):
            forge = f"maven.minecraftforge.net/net/minecraftforge/forge/1.20.1-{version}/forge-1.20.1-{version}-installer.jar"
            self.pages[forge] = version.encode()
            self.pages[forge + ".sha1"] = hashlib.sha1(version.encode()).hexdigest().encode()

    def offer(self, project, number, name, content, needs=(), allowed=True):
        """A file of a project on CurseForge."""
        self.pages[f"edge.forgecdn.net/{number}/{name}"] = content
        file = {
            "id": number, "modId": project, "displayName": name, "fileName": name, "isAvailable": True,
            "downloadUrl": f"https://edge.forgecdn.net/{number}/{name}" if allowed else None,
            "fileLength": len(content), "fileDate": f"2026-01-01T{number:06}", "releaseType": 1, "gameVersions": ["1.20.1"],
            "hashes": [{"value": hashlib.sha1(content).hexdigest(), "algo": 1}],
            "dependencies": [{"modId": one, "relationType": 3} for one in needs]}
        page = f"api.curseforge.com/v1/mods/{project}/files"
        self.pages[f"{page}/{number}"] = {"data": file}
        self.pages.setdefault(page, {"data": []})["data"].insert(0, file)
        return file

    def finds(self, *projects):
        self.pages["api.curseforge.com/v1/mods/search"] = {"data": [
            {"id": number, "name": name, "summary": f"About {name}"} for number, name in projects]}


CURL = 'exec /c/Windows/System32/curl.exe "$@"'


def prepared(env, python=True, **options):
    """A connected window with that internet, and a server that can download and unpack."""
    web = Web()
    tool(env, "curl", CURL)
    if python:
        tool(env, "python3", PYTHON)
    window, _, _ = with_files(env, INKEEPER_WEB=web.address, **options)
    return web, window


def new_server(window, kind=None):
    """Opens the page for a new one and accepts the terms."""
    window.click("Services")
    window.click("Add service…")
    window.click("Minecraft")
    if kind:
        window.choose("What to set up", kind)
    window.click("I accept the terms of Minecraft: aka.ms/MinecraftEULA", "Checkbox")


def folder(env, name):
    return env.files / "minecraft" / name


def memory_of(env):
    """The memory that the server tells, in gigabytes."""
    tool(env, "awk", """case "$1" in *MemTotal*) echo 10240 ;; *) exec /usr/bin/awk "$@" ;; esac""")
    return "10"


@case
def setups_minecraft(env):
    """A plain Minecraft is set up in the chosen version with its own Java, can be started and stopped
    from the window, and its scripts and settings are in its folder. Without accepting the terms
    nothing happens, and one that is cancelled leaves nothing. It needs no Python."""
    web, window = prepared(env, python=False)
    window.click("Services")
    window.shows("Nothing is set up here yet")
    window.click("Add service…")
    window.click("Minecraft")
    window.choose("What to set up", "Vanilla (without mods)")
    window.wait(lambda: window.value("Version", "Combobox") == "1.20.1")
    window.tool("click_element", elementHandle=window.all("Set up", "Button")[0]["handle"])
    assert window.all("New Minecraft server", "Groupbox") and not any("dl.test" in path for path, _ in web.asked), "it began without the terms"
    window.click("I accept the terms of Minecraft: aka.ms/MinecraftEULA", "Checkbox")
    window.type("Name", "My world")
    web.slow = 30
    window.click("Set up")
    window.wait(lambda: any(path.endswith("server.jar") for path, _ in web.asked), 20)
    window.click("Cancel")
    window.wait(lambda: not list((env.files / "minecraft").iterdir()), 20)

    web.slow = 0
    window.click("Add service…")
    window.click("Minecraft")
    window.choose("What to set up", "Vanilla (without mods)")
    window.wait(lambda: window.value("Version", "Combobox") == "1.20.1")
    window.click("I accept the terms of Minecraft: aka.ms/MinecraftEULA", "Checkbox")
    window.type("Name", "My world")
    window.click("Set up")
    window.wait(lambda: window.all("My world", "ListItem"), 60)
    window.shows("Ready to start")
    place = folder(env, "My-world")
    assert (place / "server.jar").read_bytes() == b"the game itself"
    assert (place / "eula.txt").read_text() == "eula=true\n"
    assert "server-port=25565" in (place / "server.properties").read_text()

    state = lambda: window.all("My world", "ListItem")[0]["accessibleDescription"]
    window.click("Start")
    window.wait(lambda: state() == "Running", 20)
    log = place / "logs" / "console.log"
    assert "-Xmx3072M -jar server.jar nogui" in log.read_text()
    window.click("Stop")
    window.wait(lambda: state() == "Off", 20)
    assert "command stop" in log.read_text()


@case
def setups_console(env):
    """The console of a running server is a terminal with what it says, and takes commands for it. It is
    opened only once, and closing it neither asks nor stops the server. When the server is off, a command
    is answered with that, and after a new start the same console goes on."""
    web, window = prepared(env)
    offer_greg(web)
    new_server(window)
    window.click("Set up")
    window.wait(lambda: window.all("TerraFirmaGreg", "ListItem"), 60)
    assert not window.all("Console"), "there is no console of a server that is off"
    state = lambda: window.all("TerraFirmaGreg", "ListItem")[0]["accessibleDescription"]
    window.click("Start")
    window.wait(lambda: state() == "Running", 20)
    window.shows("Services on 127.0.0.1", "Groupbox")
    for _ in range(2):
        window.click("Console")
        window.hides("Services on 127.0.0.1", "Groupbox")
        window.shows("TerraFirmaGreg", "Tab")
        says(window, "Done (1.2s)!")
        window.click("Services")
    window.click("Console")
    assert len(window.all("TerraFirmaGreg", "Tab")) == 1
    enter(window, "op Steve's friend")
    says(window, "command op Steve's friend")

    window.click("Services")
    window.click("Stop")
    window.wait(lambda: state() == "Off", 20)
    window.click("Close")
    enter(window, "list")
    says(window, "It is not running, so nothing was sent.")
    window.click("Services")
    window.click("Start")
    window.wait(lambda: state() == "Running", 20)
    window.click("Console")
    enter(window, "say again")
    says(window, "command say again")
    window.click("Close TerraFirmaGreg")
    window.hides("TerraFirmaGreg", "Tab")
    window.click("Services")
    window.wait(lambda: state() == "Running")
    window.click("Stop")
    window.wait(lambda: state() == "Off", 20)


@case
def setups_options(env):
    """Memory, players and other settings of a server can be changed, wrong numbers cannot be saved, and
    whatever else is in its files stays. A running server can be started again with them. A mod is added
    from a file, again with the same name to replace it. Deleting asks, stops the server and leaves
    nothing of it, but keeps the others."""
    jar = env.path / "my mod.jar"
    jar.write_text("one")
    memory = memory_of(env)
    web, window = prepared(env, picks=str(jar))
    offer_greg(web)
    new_server(window)
    window.click("Set up")
    window.wait(lambda: window.all("TerraFirmaGreg", "ListItem"), 60)
    window.click("Add service…")
    window.click("Minecraft")
    window.click("I accept the terms of Minecraft: aka.ms/MinecraftEULA", "Checkbox")
    window.type("Name", "Zoo")
    window.click("Set up")
    window.wait(lambda: window.all("Zoo", "ListItem"), 60)
    place, other = folder(env, "TerraFirmaGreg"), folder(env, "Zoo")
    assert other.exists()
    state = lambda: window.all("TerraFirmaGreg", "ListItem")[0]["accessibleDescription"]
    window.click("Start")
    window.wait(lambda: state() == "Running", 20)
    window.click("Options")
    assert window.value("Most players at once", "TextInput") == "20"
    window.type("Most players at once", "0")
    window.wait(lambda: not window.all("Save", "Button")[0].get("accessibleEnabled"))
    window.type("Most players at once", "7")
    # The port of another service, that of a program and one for administrators only.
    tool(env, "ss", 'echo State; case "$*" in *:25571) echo LISTEN ;; esac')
    window.type("Port", "80")
    window.shows("1024 to 65535")
    for taken in ("25566", "25571"):
        window.type("Port", taken)
        window.wait(lambda: not window.all("Save", "Button")[0].get("accessibleEnabled"))
        window.click("Save and restart")
        window.shows("Already in use")
    assert json.loads((place / "inkeeper.json").read_text())["port"] == 25565
    window.type("Port", "25570")
    window.type("Text in the list of servers", "Zażółć")
    much = "This server has {} GB of memory, and the system needs some of it as well. If Minecraft takes more than is left, it becomes very slow or is ended."
    much = much.format(memory)
    window.type("Memory (GB)", "0,5")
    window.shows("At least 1")
    window.wait(lambda: not window.all("Save and restart", "Button")[0].get("accessibleEnabled"))
    # More than there is only gets a warning.
    window.type("Memory (GB)", "5000")
    window.shows(much)
    window.wait(lambda: window.all("Save and restart", "Button")[0].get("accessibleEnabled"))
    window.type("Memory (GB)", "2,5")
    window.hides(much)
    window.choose("Difficulty", "Hard")
    window.click("Only players on the whitelist may join", "Checkbox")
    window.click("Save and restart")
    log = place / "logs" / "console.log"
    window.wait(lambda: "-Xmx2560M" in log.read_text(), 20)
    window.wait(lambda: state() == "Running", 20)
    settings = (place / "server.properties").read_text()
    for line in ("max-players=7", "motd=Za\\u017c\\u00f3\\u0142\\u0107", "difficulty=hard", "white-list=true",
                 "level-type=tfc\\:overworld", "server-port=25570"):
        assert line + "\n" in settings, settings
    assert json.loads((place / "inkeeper.json").read_text())["port"] == 25570
    window.wait(lambda: window.value("Address for players", "TextInput").endswith(":25570"))
    assert "view-distance" not in settings
    window.click("Options")
    window.wait(lambda: window.value("Most players at once", "TextInput") == "7")
    assert window.value("Memory (GB)", "TextInput") == "2.5"
    window.click("Back")

    window.click("Mods…")
    window.click("Add mod…")
    window.shows("my mod.jar", "ListItem")
    jar.write_text("two")
    window.click("Add mod…")
    window.wait(lambda: (place / "mods" / "my mod.jar").read_text() == "two")
    window.click("Back")

    window.click("Console")
    window.shows("TerraFirmaGreg", "Tab")
    window.click("Services")
    window.click("Options")
    window.click("Danger zone", "Tab")
    window.click("Delete service…")
    window.click("Cancel")
    window.click("Delete service…")
    window.click("Delete for good")
    window.wait(lambda: not window.all("TerraFirmaGreg", "ListItem"), 20)
    window.shows("Zoo", "ListItem")
    window.hides("TerraFirmaGreg", "Tab")
    assert [path.name for path in place.parent.iterdir()] == ["Zoo"]


@case
def setups_versions(env):
    """A pack is set up in the version that was chosen, a beta is not suggested, and later it can go to
    another version and back. A mod is added in the chosen version, and another version of it is taken
    out then."""
    web, window = prepared(env)
    offer_greg(web, "0.12.0", **{"mods__gregtech-1.jar": "gt 1"})
    offer_greg(web, "0.13.0", **{"mods__gregtech-2.jar": "gt 2"})
    offer_greg(web, "0.14.0-beta", **{"mods__gregtech-3.jar": "gt 3"})
    web.pages["api.github.com/repos/TerraFirmaGreg-Team/Modpack-Modern/releases"][0]["prerelease"] = True
    new_server(window)
    version = lambda: window.value("Version", "Combobox")
    window.wait(lambda: version() == "0.13.0")
    window.choose("Version", "0.14.0-beta")
    window.shows("Its makers call this version unfinished.")
    window.choose("Version", "0.12.0")
    window.click("Set up")
    window.wait(lambda: window.all("TerraFirmaGreg", "ListItem"), 60)
    place = folder(env, "TerraFirmaGreg")
    mods = lambda: sorted(path.name for path in (place / "mods").iterdir())
    pack = lambda: json.loads((place / "inkeeper.json").read_text())["pack"]
    assert mods() == ["gregtech-1.jar"] and pack() == "TerraFirmaGreg 0.12.0"

    for name in ("0.14.0-beta", "0.12.0"):
        window.click("Options")
        window.click("Version", "Tab")
        window.wait(lambda: version() == "0.13.0")
        window.choose("Version", name)
        window.click("Go back to this version" if name == "0.12.0" else "Update")
        window.wait(lambda: pack() == f"TerraFirmaGreg {name}", 40)
        window.wait(lambda: not window.all("Cancel"), 20)
        if name != "0.12.0":
            time.sleep(2)
            assert not window.all("Update…"), "a finished but older version is offered as an update"
    assert mods() == ["gregtech-1.jar"]
    window.click("Options")
    window.click("Version", "Tab")
    window.wait(lambda: version() == "0.13.0")
    window.choose("Version", "0.12.0")
    window.wait(lambda: not window.all("Update", "Button")[0].get("accessibleEnabled"))
    window.click("Back")

    web.pages["api.curseforge.com/v1/games/432"] = {"data": {}}
    for number in (1, 2, 3):
        web.offer(21, 210 + number, f"create-{number}.jar", b"create %d" % number)
    web.finds((21, "Create"))
    window.click("Mods…")
    window.click("Find on CurseForge…")
    window.click("Enter the key…")
    window.type("API key", KEY)
    window.key(window.RETURN)
    window.shows("Remove key", "Button")
    window.click("Close")
    window.click("Services")
    window.click("Mods…")
    window.click("Find on CurseForge…")
    window.click("Create", "ListItem")
    window.wait(lambda: version() == "create-3.jar")
    window.choose("Version", "create-1.jar")
    window.click("Add mod")
    window.wait(lambda: mods() == ["create-1.jar", "gregtech-1.jar"], 20)
    window.wait(lambda: window.all("Mods added"))
    window.click("Create", "ListItem")
    window.wait(lambda: version() == "create-3.jar")
    window.choose("Version", "create-2.jar")
    window.click("Add mod")
    window.wait(lambda: mods() == ["create-2.jar", "gregtech-1.jar"], 20)
    assert [path.name for path in (place / "mods-removed").iterdir()] == ["create-1.jar"]


@case
def setups_curseforge(env):
    """The key for CurseForge is only saved when it is right, and never readable. With it a modpack is
    set up with its mods and settings, and later a mod is added with the one it needs. A mod that only
    a browser may download is named, and nothing is added then."""
    web, window = prepared(env)
    api = "api.curseforge.com/v1"
    web.pages[f"{api}/games/432"] = {"data": {}}
    manifest = {"minecraft": {"version": "1.20.1", "modLoaders": [{"id": "forge-47.4.13", "primary": True}]},
                "files": [{"projectID": 11, "fileID": 110}]}
    pack = zipped(**{"manifest.json": json.dumps(manifest), "overrides__config__a b.toml": "setting"})
    web.offer(5, 50, "Big Pack.zip", pack)
    web.pages["edge.forgecdn.net/50/Big%20Pack.zip"] = pack
    listed = web.offer(11, 110, "jei-1.20.1.jar", b"jei")
    web.pages[f"{api}/mods/files"] = {"data": [listed]}
    web.pages[f"{api}/mods"] = {"data": [{"id": 11, "name": "JEI", "classId": 6}, {"id": 31, "name": "Shy", "classId": 6}]}
    web.finds((5, "Big Pack"))

    new_server(window, "Modpack from CurseForge")
    window.click("Enter the key…")
    window.type("API key", "wrong")
    window.click("Save key")
    window.shows("CurseForge does not accept this key.")
    window.type("API key", KEY)
    window.key(window.RETURN)
    window.shows("Remove key", "Button")
    for path in env.home.rglob("*"):
        assert not path.is_file() or KEY.encode() not in path.read_bytes(), path
    window.click("Close")

    new_server(window, "Modpack from CurseForge")
    window.click("Big Pack", "ListItem")
    window.click("Set up")
    window.wait(lambda: window.all("Big Pack", "ListItem"), 60)
    place = folder(env, "Big-Pack")
    window.wait(lambda: (place / "mods" / "jei-1.20.1.jar").read_bytes() == b"jei", 60)
    assert (place / "config" / "a b.toml").read_text() == "setting"
    assert "@user_jvm_args.txt @libraries/47.4.13/unix_args.txt nogui" in (place / "start.sh").read_text()
    assert "\n-Xmx" not in (place / "user_jvm_args.txt").read_text()

    web.offer(21, 210, "create-1.20.1.jar", b"create", needs=[11, 22])
    web.offer(22, 220, "flywheel-1.20.1.jar", b"flywheel")
    web.offer(31, 310, "shy-1.jar", b"shy", allowed=False)
    web.finds((21, "Create"), (31, "Shy"))
    window.click("Mods…")
    window.shows("jei-1.20.1.jar", "ListItem")
    window.click("Find on CurseForge…")
    window.click("Create", "ListItem")
    window.click("Add mod")
    window.wait(lambda: (place / "mods" / "flywheel-1.20.1.jar").read_bytes() == b"flywheel", 20)
    window.shows("Mods added")
    window.click("Shy", "ListItem")
    window.click("Add mod")
    window.shows("Not installed")
    names = sorted(path.name for path in (place / "mods").iterdir())
    assert names == ["create-1.20.1.jar", "flywheel-1.20.1.jar", "jei-1.20.1.jar"]
    assert json.loads((place / "inkeeper.json").read_text())["mods"] == [11, 21, 22]

    # One is removed and comes back, first from beside the others and then from CurseForge.
    window.click("Back")
    window.type("Search installed mods", "CREATE")
    window.hides("jei-1.20.1.jar", "ListItem")
    window.click("Remove")
    window.wait(lambda: (place / "mods-removed" / "create-1.20.1.jar").exists())
    window.click("Put back")
    window.wait(lambda: (place / "mods" / "create-1.20.1.jar").exists())
    window.click("Remove")
    window.wait(lambda: not (place / "mods" / "create-1.20.1.jar").exists())
    window.click("Find on CurseForge…")
    window.click("Create", "ListItem")
    window.click("Add mod")
    window.wait(lambda: (place / "mods" / "create-1.20.1.jar").exists(), 20)
    window.wait(lambda: not list((place / "mods-removed").iterdir()))

    # A newer version of the pack brings its mods, and those that were added stay.
    listed = web.offer(11, 111, "jei-1.21.jar", b"jei 2")
    web.pages[f"{api}/mods/files"] = {"data": [listed]}
    web.offer(5, 51, "Big Pack 2.zip", pack)
    there = web.pages.pop("edge.forgecdn.net/51/Big Pack 2.zip")
    window.click("Back")
    window.click("Back")
    window.process.kill()
    window = env.window(INKEEPER_WEB=web.address)
    connected(window)
    window.click("Services")
    window.click("Update…")
    window.wait(lambda: window.value("Version", "Combobox") == "Big Pack 2.zip")
    window.click("Update")
    window.wait(lambda: window.all("Not updated, all is as before"), 60)
    web.pages["edge.forgecdn.net/51/Big Pack 2.zip"] = there
    window.click("Try again")
    window.wait(lambda: window.all("Updated"), 60)
    assert (place / "mods" / "jei-1.21.jar").exists()
    names = sorted(path.name for path in (place / "mods").iterdir())
    assert names == ["create-1.20.1.jar", "flywheel-1.20.1.jar", "jei-1.21.jar"]
    assert json.loads((place / "inkeeper.json").read_text())["mods"] == [11, 21, 22]
    for path in env.files.rglob("*"):
        assert not path.is_file() or KEY.encode() not in path.read_bytes(), path


def offer_greg(web, version="0.13.21", forge="47.4.13", **files):
    """The newest release of TerraFirmaGreg."""
    files = files or {"mods__gregtech.jar": "gt"}
    files["server.properties"] = "level-type=tfc\\:overworld\nserver-port=1\n"
    pack = zipped(**{f"Pack__{name}": content for name, content in files.items()})
    here = f"dl.test/{version}"
    web.pages[f"{here}-serverpack.zip"] = pack
    web.pages[f"{here}-docker.yml"] = f'  environment:\n    VERSION: "1.20.1"\n    FORGE_VERSION: "{forge}"\n'.encode()
    release = {"tag_name": version, "assets": [
        {"name": "x-serverpack.zip", "size": len(pack), "browser_download_url": f"https://{here}-serverpack.zip",
         "digest": "sha256:" + hashlib.sha256(pack).hexdigest()},
        {"name": "x-docker.yml", "size": 1, "browser_download_url": f"https://{here}-docker.yml"}]}
    releases = "api.github.com/repos/TerraFirmaGreg-Team/Modpack-Modern/releases"
    web.pages.setdefault(releases, []).insert(0, release)
    web.pages[f"{releases}/latest"] = web.pages[f"{releases}/tags/{version}"] = release
    return release["assets"][0]


@case
def setups_python(env):
    """A modpack needs Python on the server. When it is missing, the user is asked whether to install
    it, and for the password of sudo. After a no nothing is changed, after a yes the work goes on by
    itself."""
    web, window = prepared(env, python=False)
    offer_greg(web)
    tool(env, "id", "echo 1000")
    tool(env, "sudo", SUDO_ANY)
    ready = tool(env, "python3", PYTHON)
    ready = ready.rename(env.path / "python3")
    script = f'''for last; do :; done; [ "$last" = python3 ] && cp "{ready.as_posix()}" "{(env.path / "server" / "bin").as_posix()}/"'''
    tool(env, "apt-get", script)
    new_server(window)
    window.click("Set up")
    window.inside("Install Python on the server?").click("Cancel")
    window.hides("Install Python on the server?", "Groupbox")
    assert not (env.files / "minecraft").exists() and not (env.path / "server" / "bin" / "python3").exists()
    new_server(window)
    window.click("Set up")
    window.inside("Install Python on the server?").click("Install")
    window.type("Password on the server", "sesame")
    window.key(window.RETURN)
    window.wait(lambda: (folder(env, "TerraFirmaGreg") / "start.sh").exists(), 60)
    window.shows("Ready to start")


@case
def setups_terrafirmagreg(env):
    """The newest server pack of TerraFirmaGreg is set up without any key, with the Forge that it asks
    for. When its download is broken, nothing stays."""
    web, window = prepared(env)
    pack = offer_greg(web)
    right, pack["digest"] = pack["digest"], "sha256:" + "0" * 64
    new_server(window)
    window.click("Set up")
    window.wait(lambda: window.all("Not installed"), 20)
    assert not list((env.files / "minecraft").iterdir())
    pack["digest"] = right
    window.click("Close")
    window.hides("Nothing is set up here yet")
    new_server(window)
    window.click("Set up")
    window.wait(lambda: window.all("TerraFirmaGreg", "ListItem"), 60)
    place = folder(env, "TerraFirmaGreg")
    assert (place / "mods" / "gregtech.jar").read_text() == "gt"
    settings = (place / "server.properties").read_text()
    assert "tfc" in settings and "server-port=25565" in settings and "server-port=1\n" not in settings
    assert all(key is None for _, key in web.asked)


def update_greg(env, forget_list):
    """Sets one up, changes much in it, lets it run and updates it. Returns its folder, that of the
    backup and the window."""
    web, window = prepared(env)
    offer_greg(web, **{"mods__gregtech-1.jar": "gt", "mods__map-1.jar": "map", "mods__old-1.jar": "old",
                       "config__mine.toml": "1", "config__both.toml": "1", "config__pack.toml": "1", "config__gone.toml": "1"})
    new_server(window)
    window.click("Set up")
    window.wait(lambda: window.all("TerraFirmaGreg", "ListItem"), 60)
    place = folder(env, "TerraFirmaGreg")
    for name in ("mine", "both"):
        (place / "config" / f"{name}.toml").write_text("changed")
    (place / "config" / "gone.toml").unlink()
    (place / "world").mkdir()
    (place / "world" / "level.dat").write_text("the world")
    (place / "mods" / "mine-1.jar").write_text("mine")
    start = (place / "start.sh").read_text().replace("MEMORY=", "MEMORY=1")
    (place / "start.sh").write_text(start, newline="\n")
    if forget_list:
        (place / ".inkeeper-files").unlink()
    window.click("Mods…")
    window.type("Search installed mods", "map")
    window.click("Remove")
    window.wait(lambda: (place / "mods-removed" / "map-1.jar").exists())
    window.click("Back")
    window.click("Start")
    state = lambda: window.all("TerraFirmaGreg", "ListItem")[0]["accessibleDescription"]
    window.wait(lambda: state() == "Running", 20)
    assert not window.all("Update…"), "there is nothing newer"
    window.process.kill()

    offer_greg(web, "0.14.0", "47.4.14", **{
        "mods__gregtech-2.jar": "gt 2", "mods__map-2.jar": "map 2", "config__mine.toml": "1",
        "config__both.toml": "2", "config__pack.toml": "2", "config__gone.toml": "2", "config__new.toml": "2"})
    window = env.window(INKEEPER_WEB=web.address)
    connected(window)
    window.click("Services")
    window.click("Update…")
    window.wait(lambda: window.value("Version", "Combobox") == "0.14.0")
    window.click("Update")
    window.wait(lambda: (place / "mods" / "gregtech-2.jar").exists(), 40)
    window.shows("Updated")
    window.wait(lambda: state() == "Running", 20)
    [backup] = (env.files / "minecraft" / "backups").iterdir()
    return place, backup, window


def check_update(place, backup, window):
    config = {path.stem: path.read_text() for path in (place / "config").iterdir()}
    assert config == {"mine": "changed", "both": "changed", "pack": "2", "new": "2"}, config
    window.shows("Your changes were kept")
    assert (place / "new-from-pack" / "config" / "both.toml").read_text() == "2"
    assert [path.name for path in (place / "new-from-pack").iterdir()] == ["config"]
    assert (place / "world" / "level.dat").read_text() == "the world"
    mods = {path.name: path.read_text() for path in (place / "mods").iterdir()}
    assert mods == {"gregtech-2.jar": "gt 2", "mine-1.jar": "mine"}, mods
    assert [path.name for path in (place / "mods-removed").iterdir()] == ["map-2.jar"]
    start = (place / "start.sh").read_text()
    assert "MEMORY=1" in start and "@libraries/47.4.14/unix_args.txt nogui" in start and "47.4.13" not in start
    assert "server-port=25565" in (place / "server.properties").read_text()
    assert "@libraries/47.4.14/" in (place / "logs" / "console.log").read_text()
    assert json.loads((place / "inkeeper.json").read_text())["pack"] == "TerraFirmaGreg 0.14.0"
    # The backup is complete.
    assert (backup / "mods" / "old-1.jar").exists() and (backup / "world" / "level.dat").exists()
    assert "command stop" in (backup / "logs" / "console.log").read_text()
    left = sorted(path.name for path in place.parent.iterdir())
    assert left == ["TerraFirmaGreg", "backups"], left
    window.click("Stop")
    window.wait(lambda: window.all("TerraFirmaGreg", "ListItem")[0]["accessibleDescription"] == "Off", 20)


@case
def setups_update(env):
    """A newer version of the pack takes the place of its mods and settings. The world, mods that were
    added, changed and deleted files stay as they are, a removed mod stays away, and the version before
    is kept. A server that has run stops for it and runs again."""
    check_update(*update_greg(env, False))


@case
def setups_update_old(env):
    """The same for a server that was set up before Inkeeper noted what a pack has brought."""
    check_update(*update_greg(env, True))


@case
def setups_update_plain(env):
    """A server without a modpack gets a newer Paper for the same game. The world, plugins and all files
    stay, and the one before is kept. The plain game has nothing newer."""
    web, window = prepared(env)
    paper = "fill.papermc.io/v3/projects/paper"

    def offer_paper(build):
        jar = b"paper %d" % build
        web.pages[f"dl.test/paper-{build}.jar"] = jar
        web.pages[f"{paper}/versions/1.20.1/builds/latest"] = {"id": build, "downloads": {"server:default": {
            "url": f"https://dl.test/paper-{build}.jar", "size": len(jar),
            "checksums": {"sha256": hashlib.sha256(jar).hexdigest()}}}}

    web.pages[paper] = {"versions": {"1.20": ["1.20.1"]}}
    offer_paper(99)
    for name, kind in (("Mine", "Paper (for plugins)"), ("Plain", "Vanilla (without mods)")):
        if name == "Mine":
            new_server(window, kind)
        else:
            window.click("Add service…")
            window.click("Minecraft")
            window.choose("What to set up", kind)
            window.click("I accept the terms of Minecraft: aka.ms/MinecraftEULA", "Checkbox")
        window.wait(lambda: window.value("Version", "Combobox") == "1.20.1")
        window.type("Name", name)
        window.click("Set up")
        window.wait(lambda: window.all(name, "ListItem"), 60)
    place = folder(env, "Mine")
    for path in ("world/level.dat", "plugins/Essentials.jar", "plugins/Essentials/config.yml", "paper-global.yml"):
        (place / path).parent.mkdir(parents=True, exist_ok=True)
        (place / path).write_text(path)
    start = (place / "start.sh").read_text().replace("MEMORY=", "MEMORY=1")
    (place / "start.sh").write_text(start, newline="\n")
    state = lambda: window.all("Mine", "ListItem")[0]["accessibleDescription"]
    window.click("Start")
    window.wait(lambda: state() == "Running", 20)
    assert not window.all("Update…"), "there is nothing newer"
    window.process.kill()

    offer_paper(100)
    window = env.window(INKEEPER_WEB=web.address)
    connected(window)
    window.click("Services")
    window.wait(lambda: window.all("Update…"))
    assert len(window.all("Update…", "Button")) == 1
    window.click("Update…")
    window.wait(lambda: window.value("Version", "Combobox") == "Paper 100")
    window.click("Update")
    window.shows("Updated")
    window.wait(lambda: state() == "Running", 20)
    window.wait(lambda: not window.all("Update…"))
    assert not window.all("Your changes were kept")
    assert (place / "server.jar").read_bytes() == b"paper 100"
    assert json.loads((place / "inkeeper.json").read_text())["loader"] == "100"
    assert (place / "start.sh").read_text() == start
    for path in ("world/level.dat", "plugins/Essentials.jar", "plugins/Essentials/config.yml", "paper-global.yml"):
        assert (place / path).read_text() == path
    [backup] = (env.files / "minecraft" / "backups").iterdir()
    assert (backup / "server.jar").read_bytes() == b"paper 99" and (backup / "world" / "level.dat").exists()


@case
def setups_update_cancelled(env):
    """An update that fails or is cancelled leaves the server as it was."""
    web, window = prepared(env)
    offer_greg(web)
    new_server(window)
    window.click("Set up")
    window.wait(lambda: window.all("TerraFirmaGreg", "ListItem"), 60)
    window.process.kill()
    place = folder(env, "TerraFirmaGreg")
    before = {path: path.read_bytes() for path in place.rglob("*") if path.is_file()}
    pack = offer_greg(web, "0.14.0")
    right, pack["digest"] = pack["digest"], "sha256:" + "0" * 64
    window = env.window(INKEEPER_WEB=web.address)
    connected(window)
    window.click("Services")
    window.click("Update…")
    window.click("Update")
    window.shows("Not updated, all is as before")
    pack["digest"], web.slow = right, 30
    window.click("Try again")
    window.wait(lambda: sum(path.endswith("0.14.0-serverpack.zip") for path, _ in web.asked) == 2, 20)
    window.click("Cancel")
    window.wait(lambda: [path.name for path in place.parent.iterdir()] == ["TerraFirmaGreg"], 20)
    assert before == {path: path.read_bytes() for path in place.rglob("*") if path.is_file()}


@case
def setups_backups(env):
    """A copy of a running server is made without stopping it, and can take its place, which becomes a copy
    itself. The port stays. No more copies are kept than the user wants, and those of a server that is gone
    can still be deleted."""
    web, window = prepared(env)
    new_server(window, "Vanilla (without mods)")
    window.wait(lambda: window.value("Version", "Combobox") == "1.20.1")
    window.type("Name", "World")
    window.click("Set up")
    window.wait(lambda: window.all("World", "ListItem"), 60)
    place, backups = folder(env, "World"), env.files / "minecraft" / "backups"
    (place / "world").mkdir()
    (place / "world" / "level.dat").write_text("first")
    state = lambda: window.all("World", "ListItem")[0]["accessibleDescription"]
    log = lambda: (place / "logs" / "console.log").read_text()
    window.click("Start")
    window.wait(lambda: state() == "Running", 20)

    window.click("Options")
    window.click("Copies", "Tab")
    window.shows("There are no copies yet. Each change of the version leaves one behind.")
    window.click("Make a copy now")
    window.shows("Copy made")
    window.wait(lambda: "command save-on" in log())
    assert log().index("command save-off") < log().index("command save-all flush") < log().index("command save-on")
    [copy] = backups.iterdir()
    assert (copy / "world" / "level.dat").read_text() == "first"
    assert not (copy / ".server.pid").exists() and not (copy / ".console").exists()

    # One that is cancelled leaves nothing behind, and the world is saved again.
    copies = tool(env, "cp", "exec sleep 60")
    window.click("Make a copy now")
    window.wait(lambda: log().count("command save-all flush") == 2)
    window.wait(lambda: list(place.parent.glob(".inkeeper-*")))
    window.click("Cancel")
    window.wait(lambda: log().count("command save-on") == 2)
    window.wait(lambda: not list(place.parent.glob(".inkeeper-*")))
    assert list(backups.iterdir()) == [copy]
    copies.unlink()

    # Meanwhile the world and the port have changed.
    (place / "world" / "level.dat").write_text("second")
    for name, old, new in (("inkeeper.json", '"port":25565', '"port":25600'), ("server.properties", "port=25565", "port=25600")):
        (place / name).write_text((place / name).read_text().replace(old, new))
    window.click("Back")
    # The window looks again every few seconds.
    window.wait(lambda: window.value("Address for players").endswith(":25600"))
    window.click("Options")
    window.click("Copies", "Tab")
    window.click("Restore…")
    window.click("Restore copy")
    window.shows("Copy restored")
    assert (place / "world" / "level.dat").read_text() == "first"
    assert json.loads((place / "inkeeper.json").read_text())["port"] == 25600
    assert "server-port=25600" in (place / "server.properties").read_text()
    [other] = backups.iterdir()
    assert (other / "world" / "level.dat").read_text() == "second"
    assert not (place / ".inkeeper-copied").exists()
    window.click("Back")
    window.wait(lambda: state() == "Running", 20)

    # Copies of earlier days. Of another server with a similar name nothing goes.
    for name in ("World-2026-01-02", "World-2026-01-01-10", "World-2026-01-01-9", "World-2-2026-01-01"):
        shutil.copytree(other, backups / name)
        (backups / name / ".inkeeper-copied").unlink()
    window.click("Options")
    window.click("Copies", "Tab")
    window.shows("2026-01-02", "ListItem")
    lines = [line for line in window.find(matchElementId="BackupLine::line")]
    assert len(lines) == 4, len(lines)
    window.type("Copies to keep", "0")
    window.wait(lambda: not window.all("Save", "Button")[0].get("accessibleEnabled"))
    window.type("Copies to keep", "3")
    window.click("Save and delete the oldest: 1")
    window.wait(lambda: not (backups / "World-2026-01-01-9").exists())
    window.wait(lambda: json.loads((place / "inkeeper.json").read_text()).get("copies") == 3)
    window.click("Make a copy now")
    window.wait(lambda: not (backups / "World-2026-01-01-10").exists(), 30)
    assert (backups / "World-2026-01-02").exists() and (backups / "World-2-2026-01-01").exists()
    window.wait(lambda: len(window.find(matchElementId="BackupLine::line")) == 3)
    window.wait(lambda: not window.all("Cancel"))
    newest = window.all("Delete copy…", "Button")[0]
    window.tool("click_element", elementHandle=newest["handle"])
    window.click("Delete for good")
    window.wait(lambda: len(list(backups.iterdir())) == 3)

    window.click("Danger zone", "Tab")
    window.click("Delete service…")
    window.click("Delete for good")
    window.shows("Nothing is set up here yet")
    assert len(list(backups.iterdir())) == 3
    window.click("Copies of deleted servers…")
    window.shows("Copies of deleted servers", "Groupbox")
    window.wait(lambda: len(window.find(matchElementId="BackupLine::line")) == 3)
    assert not window.all("Restore…")
    for left in (2, 1, 0):
        window.wait(lambda: window.all("Delete copy…", "Button"))
        window.tool("click_element", elementHandle=window.all("Delete copy…", "Button")[0]["handle"])
        window.click("Delete for good")
        window.wait(lambda: len(list(backups.iterdir())) == left)
    window.shows("There are no copies any more")


# Plays sudo with the password "sesame". The folder /etc of the scenario takes the place of the real one.
SUDO_ETC = """if [ "$1" = -n ]; then echo "sudo: a password is required" >&2; exit 1; fi
IFS= read -r password
if [ "$password" != sesame ]; then echo "sudo: 1 incorrect password attempt" >&2; exit 1; fi
while [ "$1" != sh ]; do shift; done
script=$(printf '%s' "$3" | sed 's#/etc/#@ROOT@/etc/#g')
shift 3
exec sh -c "$script" "$@"
"""
SYSTEMCTL = """cd "@ROOT@/units" || exit 1
do=$1
shift
for unit; do :; done
echo "$do $unit" >> log
case $do in
enable) touch "enabled-$unit" ;;
disable) rm -f "enabled-$unit" "active-$unit" ;;
start | restart) touch "active-$unit" ;;
is-enabled) [ -f "enabled-$unit" ] ;;
is-active) [ -f "active-$unit" ] ;;
esac
"""
IPTABLES = """rules=@ROOT@/rules
shift
do=$1
shift 2
case $do in
-S) cat "$rules" ;;
-C) grep -Fxq -- "-A INPUT $*" "$rules" ;;
-I) shift; { grep '^-P' "$rules"; echo "-A INPUT $*"; grep -v '^-P' "$rules"; } > "$rules.new"; mv "$rules.new" "$rules" ;;
-D) grep -Fxq -- "-A INPUT $*" "$rules" || exit 1
  grep -Fxv -- "-A INPUT $*" "$rules" > "$rules.new"; mv "$rules.new" "$rules" ;;
esac
"""
RULES = """*nat
:PREROUTING ACCEPT [0:0]
COMMIT
*filter
:INPUT ACCEPT [0:0]
-A INPUT -p tcp -m state --state NEW -m tcp --dport 22 -j ACCEPT
-A INPUT -j REJECT --reject-with icmp-host-prohibited
COMMIT
"""


def machine(env):
    """What an administrator changes: units of systemd and the rules of a firewall that blocks."""
    root = env.path / "server"
    for folder in ("etc/systemd/system", "etc/iptables", "units"):
        (root / folder).mkdir(parents=True, exist_ok=True)
    for name, script in (("sudo", SUDO_ETC), ("systemctl", SYSTEMCTL), ("iptables", IPTABLES), ("iptables-restore", "cat > /dev/null")):
        tool(env, name, script.replace("@ROOT@", root.as_posix()))
    (root / "rules").write_text("-P INPUT ACCEPT\n" + "".join(
        line + "\n" for line in RULES.splitlines() if line.startswith("-A")), newline="\n")
    (root / "etc/iptables/rules.v4").write_text(RULES, newline="\n")
    return root


@case
def setups_machine(env):
    """A server starts with the machine once that is switched on, and its port is opened in the
    firewall, now and after a restart. Both ask for the password of the server. The window tells
    whether others get through. Deleting the server takes both back."""
    root = machine(env)
    web, window = prepared(env, python=False)
    new_server(window, "Vanilla (without mods)")
    window.wait(lambda: window.value("Version", "Combobox") == "1.20.1")
    window.type("Name", "Zoo")
    window.click("Set up")
    window.wait(lambda: window.all("Zoo", "ListItem"), 60)
    # A port of its own, so that scenarios do not get in the way of each other.
    port, place = free_port(), folder(env, "Zoo")
    about = json.loads((place / "inkeeper.json").read_text())
    (place / "inkeeper.json").write_text(json.dumps({**about, "port": port}))
    window.click("Start")
    window.shows("not reachable from outside", "Text")

    window.click("Options")
    window.click("Start and port", "Tab")
    window.click("Start together with the machine", "Checkbox")
    window.type("Password on the server", "wrong")
    window.click("Continue")
    window.shows("Wrong password.")
    window.type("Password on the server", "sesame")
    window.key(window.RETURN)
    checked = lambda: window.all("Start together with the machine", "Checkbox")[0].get("accessibleChecked")
    window.wait(checked, 20)
    unit, = (root / "etc/systemd/system").iterdir()
    text = unit.read_text()
    assert unit.name.startswith("inkeeper-") and unit.name.endswith("-Zoo.service"), unit
    assert "ExecStart=/bin/sh ./start.sh" in text and "/minecraft/Zoo\n" in text, text
    log = (root / "units/log").read_text()
    assert f"enable {unit.name}" in log and f"start {unit.name}" in log, log

    window.click("Open port…")
    window.click("Cancel")
    window.click("Open port…")
    window.click("Open port")
    window.type("Password on the server", "sesame")
    window.key(window.RETURN)
    rule = f"-A INPUT -p tcp -m tcp --dport {port} -m comment --comment Inkeeper -j ACCEPT\n"
    window.wait(lambda: rule in (root / "rules").read_text(), 20)
    kept = (root / "etc/iptables/rules.v4")
    window.wait(lambda: kept.read_text() == RULES.replace("-A INPUT", rule + "-A INPUT", 1), 20)
    assert window.value("Port to open", "TextInput") == str(port)
    window.wait(lambda: window.all("Open port…", "Button"), 20)
    with socket.create_server(("127.0.0.1", port)):
        window.click("Check again")
        window.shows(f"Others get through to it (port {port}).")

    # With another port the firewall gets a new rule, and the old one goes.
    window.click("General", "Tab")
    window.type("Port", str(new := free_port()))
    window.click("Save and restart")
    window.wait(lambda: json.loads((place / "inkeeper.json").read_text())["port"] == new, 20)
    window.shows("not reachable from outside", "Text")
    window.click("Options")
    window.click("Start and port", "Tab")
    window.click("Open port…")
    window.shows(f"It also closes what no service uses any more (port {port}).")
    window.click("Open port")
    window.type("Password on the server", "sesame")
    window.key(window.RETURN)
    rule = rule.replace(str(port), str(new))
    window.wait(lambda: kept.read_text() == RULES.replace("-A INPUT", rule + "-A INPUT", 1), 20)
    window.wait(lambda: window.all("Open port…", "Button"), 20)

    window.click("Danger zone", "Tab")
    window.click("Delete service…")
    window.click("Delete for good")
    window.type("Password on the server", "sesame")
    assert place.exists(), "it was deleted before the machine was cleaned up"
    window.key(window.RETURN)
    window.wait(lambda: not window.all("Zoo", "ListItem") and window.all("Add service…"), 60)
    assert not place.exists() and not list((root / "etc/systemd/system").iterdir())
    assert kept.read_text() == RULES and rule not in (root / "rules").read_text()


CADDY = """case $1 in
reload) if grep -q refuse.test "@SITES@"/*.caddy 2>/dev/null; then echo "no such thing" >&2; exit 1; fi ;;
esac
"""


@case
def setups_website(env):
    """A website is made of files or passes visitors on to an application. The first one brings Caddy
    and asks for the password, the others do not. A second one without a domain, a wrong domain and
    what Caddy refuses are turned down. Deleting keeps the files unless they are to go as well."""
    root = machine(env)
    web = Web()
    tool(env, "curl", CURL)
    tool(env, "ss", f'echo State; [ -f "{root.as_posix()}/busy" ] && echo LISTEN; true')
    (root / "busy").write_text("")
    package = io.BytesIO()
    with tarfile.open(fileobj=package, mode="w:gz") as archive:
        script = ("#!/bin/sh\n" + CADDY.replace("@SITES@", (env.files / "websites/.caddy/sites").as_posix())).encode()
        info = tarfile.TarInfo("caddy")
        info.mode, info.size = 0o755, len(script)
        archive.addfile(info, io.BytesIO(script))
    package = package.getvalue()
    web.pages["dl.test/caddy.tar.gz"] = package
    web.pages["api.github.com/repos/caddyserver/caddy/releases/latest"] = {"assets": [
        {"name": f"caddy_2.10.0_linux_{one}.tar.gz", "browser_download_url": "https://dl.test/caddy.tar.gz",
         "digest": "sha256:" + hashlib.sha256(package).hexdigest()} for one in ("amd64", "arm64")]}
    window, _, _ = with_files(env, INKEEPER_WEB=web.address)
    sites = env.files / "websites"

    def add(name, domain="", port=""):
        window.click("Add service…")
        window.click("Website")
        window.type("Name", name)
        if port:
            window.choose("What it shows", "An application on this server")
            window.type("Its port", port)
        if domain:
            window.type("Domain (optional)", domain)
        window.click("Add website")

    window.click("Services")
    add("My <page>")
    window.shows("Another program, such as nginx or Apache, already serves websites on this server. Nothing was installed.")
    assert not sites.exists()
    (root / "busy").unlink()
    window.click("Add website")
    window.type("Password on the server", "sesame")
    window.key(window.RETURN)
    window.wait(lambda: window.all("My <page>", "ListItem"), 60)
    place = sites / "My--page"
    assert "<h1>My &lt;page></h1>" in (place / "public/index.html").read_text()
    config = (sites / ".caddy/sites/My--page.caddy").read_text()
    assert config.startswith(":80 {\n") and '/websites/My--page/public"' in config, config
    unit, = (root / "etc/systemd/system").iterdir()
    assert "CAP_NET_BIND_SERVICE" in unit.read_text()

    add("Second")
    window.shows("Another website has this address already. Without a domain there can be only one.")
    window.type("Domain (optional)", "no domain")
    window.click("Add website")
    window.shows("Check the domain, such as example.com, and the port: a number other than 80 and 443.")
    window.type("Domain (optional)", "refuse.test")
    window.click("Add website")
    window.shows("That did not work. no such thing")
    assert sorted(one.name for one in sites.iterdir()) == [".caddy", "My--page"]
    window.click("Back")
    window.click("Back")
    add("App", "app.test", "3000")
    window.wait(lambda: window.all("App", "ListItem"), 20)
    app = sites / ".caddy/sites/App.caddy"
    assert app.read_text() == "app.test {\n\treverse_proxy localhost:3000\n}\n"

    row = lambda: next(one for one in window.all("App", "ListItem"))
    assert row()["accessibleDescription"] == "Running"
    window.tool("click_element", elementHandle=next(
        one for one in window.all("Stop", "Button") if one["accessibleDescription"] == "App")["handle"])
    window.wait(lambda: row()["accessibleDescription"] == "Off", 20)
    assert not app.exists()

    def options(name):
        window.tool("click_element", elementHandle=next(
            one for one in window.all("Options", "Button") if one["accessibleDescription"] == name)["handle"])

    # One that is off stays off while its domain changes.
    options("App")
    assert window.value("Its port", "TextInput") == "3000"
    window.type("Domain (optional)", "https://Other.test/")
    window.click("Save")
    window.wait(lambda: json.loads((sites / "App/inkeeper.json").read_text())["domain"] == "other.test", 20)
    assert not app.exists()

    window.wait(lambda: window.all("Options", "Button"))
    options("App")
    window.click("Danger zone", "Tab")
    window.click("Delete service…")
    window.click("Delete for good")
    window.wait(lambda: not window.all("App", "ListItem") and window.all("My <page>", "ListItem"), 20)
    assert (sites / "App").exists() and not (sites / "App/inkeeper.json").exists()

    window.click("Options")
    window.click("Danger zone", "Tab")
    window.click("Also delete its files", "Checkbox")
    window.click("Delete service…")
    window.click("Delete for good")
    window.type("Password on the server", "sesame")
    window.key(window.RETURN)
    window.shows("Nothing is set up here yet")
    assert not place.exists() and not unit.exists()
