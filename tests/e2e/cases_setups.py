"""Scenarios of the addons: Minecraft servers, with an internet that consists of this file."""

import hashlib
import http.server
import io
import json
import tarfile
import threading
import time
import zipfile

from cases_window import PYTHON, SUDO_ANY, tool, with_files
from harness import case

KEY = "$2a$10$good.key/of-the-test"
# Plays the game and the installer of Forge.
JAVA = """#!/bin/sh
case "$*" in
*-version*) exit 0 ;;
*--installServer*)
  mkdir -p libraries
  printf '#!/bin/sh\\n# Forge\\njava @user_jvm_args.txt @libraries/unix_args.txt "$@"\\n' > run.sh
  printf '# -Xmx4G\\n-Xmx4G\\n' > user_jvm_args.txt
  exit 0 ;;
esac
echo "started with $*"
echo "[Server thread/INFO]: Done (1.2s)! For help, type help"
while IFS= read -r line; do
  echo "command $line"
  [ "$line" = stop ] && exit 0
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
                path = self.path.lstrip("/")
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
        forge = "maven.minecraftforge.net/net/minecraftforge/forge/1.20.1-47.4.13/forge-1.20.1-47.4.13-installer.jar"
        self.pages[forge] = b"installer of forge"
        self.pages[forge + ".sha1"] = hashlib.sha1(b"installer of forge").hexdigest().encode()

    def offer(self, project, number, name, content, needs=(), allowed=True):
        """A file of a project on CurseForge."""
        self.pages[f"edge.forgecdn.net/{number}/{name}"] = content
        file = {
            "id": number, "modId": project, "displayName": name, "fileName": name, "isAvailable": True,
            "downloadUrl": f"https://edge.forgecdn.net/{number}/{name}" if allowed else None,
            "fileLength": len(content), "fileDate": "2026-01-01", "releaseType": 1, "gameVersions": ["1.20.1"],
            "hashes": [{"value": hashlib.sha1(content).hexdigest(), "algo": 1}],
            "dependencies": [{"modId": one, "relationType": 3} for one in needs]}
        self.pages[f"api.curseforge.com/v1/mods/{project}/files"] = {"data": [file]}
        return file

    def finds(self, *projects):
        self.pages["api.curseforge.com/v1/mods/search"] = {"data": [
            {"id": number, "name": name, "summary": f"About {name}"} for number, name in projects]}


CURL = 'exec /c/Windows/System32/curl.exe "$@"'


def prepared(env, python=True):
    """A connected window with that internet, and a server that can download and unpack."""
    web = Web()
    tool(env, "curl", CURL)
    if python:
        tool(env, "python3", PYTHON)
    window, _, _ = with_files(env, INKEEPER_WEB=web.address)
    return web, window


def new_server(window, kind=None):
    """Opens the page for a new one and accepts the terms."""
    window.click("Addons")
    window.click("New Minecraft server…")
    if kind:
        window.choose("What to set up", kind)
    window.click("I accept the terms of Minecraft: aka.ms/MinecraftEULA", "Checkbox")


def folder(env, name):
    return env.files / "minecraft" / name


@case
def setups_minecraft(env):
    """A plain Minecraft is set up in the chosen version with its own Java, can be started and stopped
    from the window, and its scripts and settings are in its folder. Without accepting the terms
    nothing happens, and one that is cancelled leaves nothing. It needs no Python."""
    web, window = prepared(env, python=False)
    window.click("Addons")
    window.shows("Nothing is set up here yet")
    window.click("New Minecraft server…")
    window.choose("What to set up", "Vanilla (without mods)")
    window.wait(lambda: window.value("Version", "Combobox") == "1.20.1")
    window.click("Set up")
    assert window.all("New Minecraft server", "Groupbox") and not web.asked[1:], "it began without the terms"
    window.click("I accept the terms of Minecraft: aka.ms/MinecraftEULA", "Checkbox")
    window.type("Name", "My world")
    web.slow = 30
    window.click("Set up")
    window.wait(lambda: any(path.endswith("server.jar") for path, _ in web.asked), 20)
    window.click("Cancel")
    window.wait(lambda: not list((env.files / "minecraft").iterdir()), 20)

    web.slow = 0
    window.click("New Minecraft server…")
    window.choose("What to set up", "Vanilla (without mods)")
    window.wait(lambda: window.value("Version", "Combobox") == "1.20.1")
    window.click("I accept the terms of Minecraft: aka.ms/MinecraftEULA", "Checkbox")
    window.type("Name", "My world")
    window.click("Set up")
    window.wait(lambda: window.all("My world", "ListItem"), 30)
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
    window.wait(lambda: window.all("Big Pack", "ListItem"), 30)
    place = folder(env, "Big-Pack")
    window.wait(lambda: (place / "mods" / "jei-1.20.1.jar").read_bytes() == b"jei", 30)
    assert (place / "config" / "a b.toml").read_text() == "setting"
    assert "@user_jvm_args.txt @libraries/unix_args.txt nogui" in (place / "start.sh").read_text()
    assert "\n-Xmx" not in (place / "user_jvm_args.txt").read_text()

    web.offer(21, 210, "create-1.20.1.jar", b"create", needs=[11, 22])
    web.offer(22, 220, "flywheel-1.20.1.jar", b"flywheel")
    web.offer(31, 310, "shy-1.jar", b"shy", allowed=False)
    web.finds((21, "Create"), (31, "Shy"))
    window.click("Add mods…")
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
    for path in env.files.rglob("*"):
        assert not path.is_file() or KEY.encode() not in path.read_bytes(), path


def offer_greg(web):
    """The newest release of TerraFirmaGreg."""
    pack = zipped(**{"Pack__mods__gregtech.jar": "gt", "Pack__server.properties": "level-type=tfc\\:overworld\nserver-port=1\n"})
    web.pages["dl.test/x-serverpack.zip"] = pack
    web.pages["dl.test/x-docker.yml"] = b'  environment:\n    VERSION: "1.20.1"\n    FORGE_VERSION: "47.4.13"\n'
    release = {"tag_name": "0.13.21", "assets": [
        {"name": "x-serverpack.zip", "size": len(pack), "browser_download_url": "https://dl.test/x-serverpack.zip",
         "digest": "sha256:" + hashlib.sha256(pack).hexdigest()},
        {"name": "x-docker.yml", "size": 1, "browser_download_url": "https://dl.test/x-docker.yml"}]}
    web.pages["api.github.com/repos/TerraFirmaGreg-Team/Modpack-Modern/releases/latest"] = release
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
    window.wait(lambda: (folder(env, "TerraFirmaGreg") / "start.sh").exists(), 30)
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
    window.wait(lambda: window.all("TerraFirmaGreg", "ListItem"), 30)
    place = folder(env, "TerraFirmaGreg")
    assert (place / "mods" / "gregtech.jar").read_text() == "gt"
    settings = (place / "server.properties").read_text()
    assert "tfc" in settings and "server-port=25565" in settings and "server-port=1\n" not in settings
    assert all(key is None for _, key in web.asked)
