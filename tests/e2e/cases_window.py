"""Scenarios of the window."""

import json
import time

from harness import case, free_port


def open_settings(window):
    window.click("Inkeeper")
    window.click("Settings…")
    return window.inside("Settings")


@case
def window_title_bar(env):
    """The app draws its own title bar. A double click on its empty part and its button maximize and
    restore the window, and the close button ends the app."""
    window = env.window()
    window.shows("Minimize", "Button")
    window.tool("click_element", elementHandle=window.grip(), action="DoubleClick")
    window.shows("Restore", "Button")
    window.click("Restore")
    window.shows("Maximize", "Button")
    window.click("Close window")
    assert window.process.wait(5) == 0


@case
def window_settings_last(env):
    """Theme and language change at once and are the same after a restart."""
    window = env.window()
    settings = open_settings(window)
    settings.choose("Theme", "Dark")
    window.wait(window.dark)
    settings.choose("Theme", "Light")
    window.wait(lambda: not window.dark())
    settings.choose("Theme", "Dark")
    settings.choose("Language", "Polski")
    window.shows("Ustawienia", "Groupbox")
    window.shows("Minimalizuj", "Button")
    window.process.kill()

    window = env.window()
    window.shows("Minimalizuj", "Button")
    assert window.dark()


@case
def window_language_of_windows(env):
    """Without a choice the language of Windows decides, and English stands in for unknown ones."""
    env.window("pl-PL").shows("Zamknij okno", "Button")
    env.window("fr-FR").shows("Close window", "Button")


@case
def window_settings_by_keyboard(env):
    """Settings open, change and close with the keyboard alone."""
    window = env.window()
    # The cursor starts in the first field. The buttons of the window and the menu are before it.
    window.key(window.SHIFT, "Press")
    for _ in range(4):
        window.key(window.TAB)
    window.key(window.SHIFT, "Release")
    window.key(window.RETURN)
    window.shows("Settings…", "Button")
    window.key(window.DOWN)
    window.key(window.RETURN)
    window.shows("Settings", "Groupbox")
    # Close, the two tabs, then the language.
    for _ in range(4):
        window.key(window.TAB)
    window.key(window.RETURN)
    window.shows("Polski", "Button")
    window.key(window.ESCAPE)
    window.hides("Polski", "Button")
    window.shows("Settings", "Groupbox")
    window.key(window.ESCAPE)
    window.hides("Settings", "Groupbox")


@case
def window_broken_settings(env):
    """A settings file that cannot be read does not stop the app. It is kept, and the user is told."""
    env.home.mkdir()
    (env.home / "settings.json").write_text("{ broken", encoding="utf-8")
    window = env.window()
    window.shows("Settings could not be read")
    kept = list(env.home.glob("settings.unreadable-*.json"))
    assert len(kept) == 1 and kept[0].read_text(encoding="utf-8") == "{ broken"
    window.click("Close")
    window.hides("Settings could not be read")


@case
def window_settings_from_newer_version(env):
    """What a newer Inkeeper has written survives a change made here."""
    env.home.mkdir()
    file = env.home / "settings.json"
    file.write_text(json.dumps({"theme": "sepia", "language": "xx", "future": [1, 2]}), encoding="utf-8")
    window = env.window()
    settings = open_settings(window)
    settings.choose("Theme", "Light")
    window.wait(lambda: json.loads(file.read_text(encoding="utf-8"))["theme"] == "light")
    stored = json.loads(file.read_text(encoding="utf-8"))
    assert stored["future"] == [1, 2] and stored["language"] == "xx", stored


def stop(server):
    server.kill()
    server.wait()


def fill(window, port, **fields):
    """Fills the form of a server that runs on this computer."""
    window.type("Address of the server", "127.0.0.1")
    window.type("Port", str(port))
    for label, text in fields.items():
        window.type(label, text)


def connected(window, name="127.0.0.1"):
    """The title bar shows the server and no state beside it, which means connected."""
    window.wait(lambda: window.all(name, "Button")[0].get("accessibleDescription") == "Connected", 15)


def first_server(env, name="Home"):
    """A window that is connected to its first server. Returns window, server, port and keys."""
    user_key, host_key, port = env.key("id_ed25519"), env.host_key(), free_port()
    server = env.server(port, host_key, user_key)
    window = env.window()
    fill(window, port, **{"Name in Inkeeper": name})
    window.click("Connect")
    window.click("Trust and connect")
    connected(window, name)
    return window, server, port, user_key, host_key


@case
def window_first_start(env):
    """The first start asks for a server. The only key of the computer is filled in already, the key
    of the server has to be confirmed once, and only the path of the private key is stored. The next
    start connects without a single click."""
    window, server, port, user_key, host_key = first_server(env)
    window.process.kill()
    stored = (env.home / "servers.json").read_text(encoding="utf-8")
    assert json.loads(stored)["servers"][0]["key"] == str(user_key)
    secret = user_key.read_text().splitlines()[2]
    assert all(secret not in file.read_text(encoding="utf-8") for file in env.home.iterdir())

    connected(env.window(), "Home")


@case
def window_form_mistakes(env):
    """The form names the first field that is wrong and connects only when everything is there."""
    window = env.window()
    window.click("Connect")
    window.shows("Enter the IP address or name.", "Text")
    window.type("Address of the server", "10.0.0.1")
    window.type("Port", "70000")
    window.click("Connect")
    window.shows("1 to 65535", "Text")
    window.type("Port", "22")
    window.type("User", " ")
    window.click("Connect")
    window.shows("Enter the user on the server.", "Text")
    window.type("User", "ubuntu")
    window.click("Connect")
    window.shows("Enter the path of the key file.", "Text")
    window.type("Private key file", "C:\\missing")
    window.key(window.RETURN)
    window.shows("There is no such file.", "Text")
    window.type("Private key file", str(env.path))
    window.key(window.RETURN)
    window.shows("This is a folder. Choose the key file inside it.", "Text")
    # The dialog itself belongs to Windows, so here it only has to be offered.
    window.shows("Choose a file…", "Button")
    assert not (env.home / "servers.json").exists()


@case
def window_connection_returns(env):
    """A lost connection comes back by itself, and disconnecting is respected."""
    window, server, port, user_key, host_key = first_server(env)
    stop(server)
    window.shows("Connection lost", "Groupbox")
    env.server(port, host_key, user_key)
    connected(window, "Home")

    window.click("Home")
    window.click("Disconnect")
    window.shows("Not connected", "Groupbox")
    window.click("Connect")
    connected(window, "Home")


@case
def window_wrong_port(env):
    """Without an SSH server on the port the app says so, keeps trying, and the details can be
    corrected right there."""
    user_key, host_key, port = env.key("id_ed25519"), env.host_key(), free_port()
    env.server(port, host_key, user_key)
    window = env.window()
    wrong = free_port()
    fill(window, wrong)
    window.click("Connect")
    window.shows(f"No SSH server on port {wrong}", "Groupbox")
    window.click("Edit…")
    dialog = window.inside("Edit server")
    assert dialog.value("Address of the server", "TextInput") == "127.0.0.1"
    dialog.type("Port", str(port))
    dialog.click("Save")
    window.click("Trust and connect")
    connected(window)


@case
def window_rejected(env):
    """A key the server does not know is reported, and the app does not try it again and again."""
    env.key("id_ed25519")
    port = free_port()
    env.server(port, env.host_key(), env.host_key("other-user"))
    window = env.window()
    fill(window, port)
    window.click("Connect")
    window.click("Trust and connect")
    window.shows("The server rejected the login", "Groupbox")
    assert not window.all("Stop", "Button")


@case
def window_passphrase(env):
    """An encrypted key asks for its passphrase once per session. It survives a lost connection, but
    is not written to the disk."""
    user_key, host_key, port = env.key("id_rsa", "rsa", "open sesame"), env.host_key(), free_port()
    server = env.server(port, host_key, user_key)
    window = env.window()
    fill(window, port)
    window.click("Connect")
    # First the server proves who it is, then the user does.
    window.click("Trust and connect")
    window.shows("The key is protected by a passphrase", "Groupbox")
    for character in "wrong" + window.RETURN:
        window.key(character)
    window.shows("Wrong passphrase", "Groupbox")
    window.type("Passphrase of the key", "open sesame")
    window.key(window.RETURN)
    connected(window)
    stop(server)
    window.shows("Connection lost", "Groupbox")
    env.server(port, host_key, user_key)
    connected(window)
    assert all("sesame" not in file.read_text(encoding="utf-8") for file in env.home.iterdir())


@case
def window_impostor(env):
    """A server with another key than before is not connected to until the user says so."""
    window, server, port, user_key, host_key = first_server(env)
    stop(server)
    window.shows("Connection lost", "Groupbox")
    env.server(port, env.host_key("other-host"), user_key)
    window.shows("The server has another key than before", "Groupbox")
    assert window.value("Fingerprint").startswith("SHA256:")
    window.click("Trust the new key")
    connected(window, "Home")


@case
def window_many_servers(env):
    """Servers are added, renamed, switched and removed from the title bar. The list and the choice
    are the same after a restart, and the key file is never touched."""
    window, server, port, user_key, host_key = first_server(env)
    second = free_port()
    env.server(second, host_key, user_key)
    window.click("Home")
    window.click("Add server…")
    dialog = window.inside("Add server")
    fill(dialog, second, **{"Name in Inkeeper": "Work"})
    dialog.click("Connect")
    window.click("Trust and connect")
    connected(window, "Work")

    window.click("Work")
    window.click("Edit server…")
    dialog = window.inside("Edit server")
    dialog.type("Name in Inkeeper", "Office")
    dialog.click("Save")
    connected(window, "Office")

    window.click("Office")
    window.click("Home")
    connected(window, "Home")
    window.click("Home")
    window.click("Office")
    connected(window, "Office")
    window.process.kill()

    window = env.window()
    connected(window, "Office")
    window.click("Office")
    window.click("Remove server…")
    window.inside("Remove this server?").click("Remove")
    window.shows("Not connected", "Groupbox")
    window.shows("Home", "Button")
    window.click("Home")
    window.click("Remove server…")
    window.inside("Remove this server?").click("Remove")
    window.shows("Address of the server", "TextInput")
    assert user_key.exists()


@case
def window_unreadable_servers(env):
    """A damaged list of servers is kept and reported, and the app asks for a server."""
    env.home.mkdir()
    (env.home / "servers.json").write_text("not json", encoding="utf-8")
    window = env.window()
    window.shows("The list of servers could not be read")
    window.shows("Address of the server", "TextInput")
    assert len(list(env.home.glob("servers.unreadable-*.json"))) == 1


def with_files(env, delay=0):
    """A window that is connected to a server whose files the scenario has prepared."""
    user_key, host_key, port = env.key("id_ed25519"), env.host_key(), free_port()
    server = env.server(port, host_key, user_key, delay)
    window = env.window()
    fill(window, port)
    window.click("Connect")
    window.click("Trust and connect")
    connected(window)
    return window, server, lambda: env.server(port, host_key, user_key, delay)


def chosen(window, name):
    """The middle shows the file that is chosen."""
    window.shows(name, "Groupbox")


@case
def window_files(env):
    """The tree starts in the home folder, opens folders with mouse and keyboard, reaches the whole
    server and says why a folder shows nothing."""
    (env.files / "docs" / "deep").mkdir(parents=True)
    (env.files / "docs" / "deep" / "note.txt").write_text("12345")
    (env.files / "empty").mkdir()
    (env.files / "locked").mkdir()
    (env.files / "zażółć.txt").write_text("")
    (env.files / "%BF.txt").write_text("")
    (env.files / "loop.@link").write_text("/home/ubuntu")
    (env.path / "server" / "etc").mkdir()
    window, _, _ = with_files(env)
    window.shows("zażółć.txt", "ListItem")
    window.shows("\ufffd.txt", "ListItem")
    window.click("empty", "ListItem")
    window.shows("Empty", "ListItem")
    window.click("locked", "ListItem")
    window.shows("No permission to open this folder", "ListItem")
    chosen(window, "locked")

    window.click("docs", "ListItem")
    window.shows("deep", "ListItem")
    for name in ("docs", "deep"):
        window.key(window.RIGHT)
        window.wait(lambda: window.all("deep", "ListItem"))
    window.key(window.RIGHT)
    window.shows("note.txt", "ListItem")
    window.key(window.RIGHT)
    chosen(window, "note.txt")
    assert window.all("note.txt", "ListItem")[0]["accessibleDescription"] == "5 B"
    # Left goes to the folder, then closes it.
    window.key(window.LEFT)
    chosen(window, "deep")
    window.key(window.LEFT)
    window.hides("note.txt", "ListItem")

    # A link that leads to its own folder opens like any other, one step at a time.
    window.key("l")
    window.key("o")
    window.key("o")
    chosen(window, "loop")
    window.key(window.RETURN)
    window.wait(lambda: len(window.all("loop", "ListItem")) == 2)
    window.click("/", "ListItem")
    window.shows("etc", "ListItem")


@case
def window_files_refresh(env):
    """A refresh shows what is new, and keeps open folders and the choice. So does a connection
    that is lost and comes back; until then the tree stays."""
    (env.files / "docs").mkdir()
    (env.files / "docs" / "a.txt").write_text("")
    window, server, serve = with_files(env)
    window.click("docs", "ListItem")
    window.click("a.txt", "ListItem")
    chosen(window, "a.txt")
    (env.files / "aaa").mkdir()
    (env.files / "docs" / "b.txt").write_text("")
    window.key("\uf708")
    window.shows("aaa", "ListItem")
    window.shows("b.txt", "ListItem")
    chosen(window, "a.txt")

    stop(server)
    window.shows("Connection lost", "Groupbox")
    window.shows("a.txt", "ListItem")
    (env.files / "docs" / "c.txt").write_text("")
    serve()
    connected(window)
    window.shows("c.txt", "ListItem")
    chosen(window, "a.txt")


@case
def window_files_many(env):
    """Ten thousand files over a slow line: the window answers while they load, draws only the rows
    in sight and jumps from end to end at once."""
    (env.files / "many.@many").write_text("10000")
    (env.files / "small").mkdir()
    window, _, _ = with_files(env, delay=20)
    window.click("many", "ListItem")
    window.shows("Loading…", "ListItem")
    began = time.time()
    window.click("small", "ListItem")
    window.shows("Empty", "ListItem")
    assert time.time() - began < 1.5, "the window waited for the list"
    window.wait(lambda: window.all("file-00000.txt", "ListItem"), 20)
    drawn = window.find(matchElementAccessibleRole="ListItem")
    assert len(drawn) < 60, f"{len(drawn)} rows are drawn"

    slowest = 0
    for key, name in [("\uf72b", None), (window.UP, None), ("\uf729", None)] * 3 + [("f", "file-00000.txt")]:
        began = time.time()
        window.key(key)
        window.find(matchElementId="TitleBar::grip")
        slowest = max(slowest, time.time() - began)
        if name:
            chosen(window, name)
    window.key("\uf72d")
    window.key("\uf72d")
    window.shows("file-00040.txt", "ListItem")
    assert slowest < 0.4, f"a key took {slowest:.2f} s"
    return f"slowest key {slowest * 1000:.0f} ms"


def download(window, name):
    window.click(name, "ListItem", button="Right")
    window.click("Download")


@case
def window_download(env):
    """The menu of a file downloads it, that of a folder everything in it. Nothing is replaced, and
    a file that may not be read says so. The keyboard opens the menu as well."""
    content = bytes(range(256)) * 9000
    (env.files / "data.bin").write_bytes(content)
    (env.files / "locked.txt").write_text("")
    (env.files / "site" / "deep").mkdir(parents=True)
    (env.files / "site" / "deep" / "data.bin").write_bytes(content)
    (env.files / "site" / "locked").write_text("")
    window, _, _ = with_files(env)
    here = env.path / "Downloads"
    download(window, "data.bin")
    window.shows("Downloaded")
    assert (here / "data.bin").read_bytes() == content
    window.click("Close")
    window.hides("Downloaded")
    window.key(window.MENU)
    window.shows("Download", "Button")
    window.key(window.DOWN)
    window.key(window.RETURN)
    window.wait(lambda: (here / "data (2).bin").read_bytes() == content)

    download(window, "site")
    window.wait(lambda: (here / "site" / "deep" / "data.bin").read_bytes() == content)
    window.wait(lambda: any("Left out: 1." in t.get("accessibleDescription", "") for t in window.all("Downloaded")))
    download(window, "locked.txt")
    window.shows("Not downloaded")
    assert sorted(p.name for p in here.iterdir()) == ["data (2).bin", "data.bin", "site"]
    # The whole server is not offered.
    window.click("/", "ListItem", button="Right")
    time.sleep(0.3)
    window.hides("Download", "Button")


@case
def window_download_interrupted(env):
    """A download goes on by itself after a lost connection, can be cancelled, and never leaves half
    a file. The next one in the queue starts then."""
    content = bytes(range(251)) * 20000
    (env.files / "big.bin").write_bytes(content)
    (env.files / "small.txt").write_text("1")
    window, server, serve = with_files(env, delay=15)
    here = env.path / "Downloads"
    download(window, "big.bin")
    window.shows("Downloading big.bin")
    window.wait(lambda: any(here.iterdir()))
    stop(server)
    window.shows("Connection lost", "Groupbox")
    window.wait(lambda: window.all("Downloading big.bin")[0]["accessibleValue"] == "Waiting for the connection")
    window.wait(lambda: not any(here.iterdir()))
    serve()
    connected(window)
    window.wait(lambda: (here / "big.bin").read_bytes() == content, 20)
    window.hides("Downloading big.bin")

    download(window, "big.bin")
    download(window, "small.txt")
    window.click("Cancel download")
    window.wait(lambda: (here / "small.txt").read_text() == "1")
    assert sorted(p.name for p in here.iterdir()) == ["big.bin", "small.txt"]
