"""Scenarios of the window."""

import ctypes
import json
import os
import pathlib
import sys
import time
import zipfile

from harness import REPO, case, free_port


def open_settings(window, server="Inkeeper"):
    window.click(server)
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
    # Close, the five tabs, then the language.
    for _ in range(7):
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


def with_files(env, delay=0, picks="", backend="headless-software", system=False, **variables):
    """A window that is connected to a server whose files the scenario has prepared. With `system` the
    user has allowed system files before."""
    if system:
        env.home.mkdir(exist_ok=True)
        (env.home / "settings.json").write_text(json.dumps({"system_files": True}), encoding="utf-8")
    user_key, host_key, port = env.key("id_ed25519"), env.host_key(), free_port()
    server = env.server(port, host_key, user_key, delay)
    window = env.window(INKEEPER_PICKS=picks, SLINT_BACKEND=backend, **variables)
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
    window, _, _ = with_files(env, system=True)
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


def real_window(process):
    """Minimizes (6) or restores (9) the real window of a process, as the taskbar does."""
    user, handles = ctypes.windll.user32, []

    @ctypes.WINFUNCTYPE(ctypes.c_bool, ctypes.c_void_p, ctypes.c_void_p)
    def look(handle, _):
        owner = ctypes.c_ulong()
        user.GetWindowThreadProcessId(ctypes.c_void_p(handle), ctypes.byref(owner))
        if owner.value == process.pid and user.IsWindowVisible(ctypes.c_void_p(handle)):
            handles.append(handle)
        return True

    user.EnumWindows(look, None)
    return lambda how: user.ShowWindow(ctypes.c_void_p(handles[0]), how)


@case
def window_files_minimized(env):
    """The files are still there after the window was minimized, also when they were read again
    meanwhile. Needs a real window, because only that one can be minimized."""
    if os.name != "nt":
        return "only on Windows"
    for number in range(60):
        (env.files / f"folder-{number:02}").mkdir()
    window, _, _ = with_files(env, backend="winit-software")
    window.shows("folder-00", "ListItem")
    show = real_window(window.process)

    def size():
        return window.tool("get_window_properties", windowHandle=window.handle)["size"].get("width", 0)

    def rows():
        return len(window.find(matchElementAccessibleRole="ListItem"))

    width, before = size(), rows()
    for _ in range(2):
        show(6)
        window.wait(lambda: size() < 400)
        window.key("\uf708")
        time.sleep(0.3)
        show(9)
        window.wait(lambda: size() == width)
        window.wait(lambda: rows() == before)
    window.shows("folder-00", "ListItem")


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
    window, _, _ = with_files(env, system=True)
    here = env.path / "Downloads"
    download(window, "data.bin")
    window.shows("Downloaded")
    assert (here / "data.bin").read_bytes() == content
    window.click("Close")
    window.hides("Downloaded")
    window.key(window.MENU)
    window.shows("Download", "Button")
    # Below Edit.
    window.key(window.DOWN)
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
    window.click("Cancel")
    window.wait(lambda: (here / "small.txt").read_text() == "1")
    assert sorted(p.name for p in here.iterdir()) == ["big.bin", "small.txt"]


def menu(window, name, choice):
    window.click(name, "ListItem", button="Right")
    window.click(choice)


@case
def window_remove(env):
    """Deleting asks first, names what cannot go, and is not offered for folders the server needs."""
    (env.files / "old" / "deep").mkdir(parents=True)
    (env.files / "old" / "deep" / "a.txt").write_text("")
    (env.files / "kept.txt").write_text("")
    (env.files / "mixed").mkdir()
    (env.files / "mixed" / "locked.txt").write_text("")
    (env.files / "mixed" / "free.txt").write_text("")
    (env.files / "mixed" / "deep").mkdir()
    (env.files / "mixed" / "deep" / "locked too.txt").write_text("")
    window, _, _ = with_files(env, system=True)
    menu(window, "old", "Delete…")
    asks = window.inside("Delete this folder?")
    assert asks.value("Path") == "/home/ubuntu/old"
    asks.shows("Everything in it is deleted from 127.0.0.1. There is no recycle bin to get it back from.")
    asks.click("Cancel")
    window.hides("Delete this folder?", "Groupbox")
    assert (env.files / "old").exists()
    menu(window, "old", "Delete…")
    window.inside("Delete this folder?").click("Delete")
    window.hides("old", "ListItem")
    assert not (env.files / "old").exists()

    menu(window, "mixed", "Delete…")
    window.inside("Delete this folder?").click("Delete")
    window.shows("Not deleted")
    said = [f"No permission to delete /home/ubuntu/mixed/{name}. Left in total: 2. Everything else is deleted."
            for name in ("locked.txt", "deep/locked too.txt")]
    assert window.value("Message") in said
    window.click("Close")
    assert not (env.files / "mixed" / "free.txt").exists()

    # With the keyboard, as in every list of files.
    window.click("kept.txt", "ListItem")
    chosen(window, "kept.txt")
    window.key("\x7f")
    window.inside("Delete this file?").click("Delete")
    window.hides("kept.txt", "ListItem")
    window.click("/", "ListItem")
    for name in ("/", "home", "/home/ubuntu"):
        window.click(name, "ListItem", button="Right")
        window.shows("Open terminal here", "Button")
        assert not window.all("Delete…"), f"{name} can be deleted"
        window.key(window.ESCAPE)
        window.hides("Open terminal here", "Button")

    # The open file is closed with it, but not with a text that is not saved.
    for typed in (False, True):
        (env.files / "open").mkdir()
        (env.files / "open" / "notes.txt").write_text("a")
        window.click("Refresh (F5)")
        window.click("open", "ListItem")
        window.key(window.RIGHT)
        menu(window, "notes.txt", "Edit")
        window.shows("Content of notes.txt")
        if typed:
            window.type("Content of notes.txt", "b")
        menu(window, "open", "Delete…")
        window.inside("Delete this folder?").click("Delete")
        window.hides("open", "ListItem")
        if typed:
            window.shows("Not saved: the file on the server was changed or deleted after you opened it.")
            assert window.value("Content of notes.txt") == "b"
        else:
            window.hides("Content of notes.txt")


def archive(window, name, choice):
    """Uses the submenu for archives."""
    window.click(name, "ListItem", button="Right")
    window.click("Archive")
    window.click(choice)


# The Python of Windows, which the shell of the server would not find by its name.
PYTHON = f'exec "{pathlib.Path(sys.executable).as_posix()}" -X utf8 "{(REPO / "crates/test-server/python3.py").as_posix()}" "$@"'


def python_for_windows(env):
    if os.name == "nt":
        tool(env, "python3", PYTHON)


def tool(env, name, script):
    """A program of the server that does what the scenario needs."""
    folder = env.path / "server" / "bin"
    folder.mkdir(parents=True, exist_ok=True)
    (folder / name).write_text(f"#!/bin/sh\n{script}\n", newline="\n")
    (folder / name).chmod(0o755)
    return folder / name


@case
def window_copy_path(env):
    """The menu of a file, of a folder and of the whole server copies the path, for several one on each
    line. It is pasted as it is, spaces included."""
    (env.files / "my site").mkdir()
    (env.files / "a.txt").write_text("")
    window, _, _ = with_files(env, system=True)
    pasted = content("a.txt")
    menu(window, "a.txt", "Edit")
    window.shows(pasted, "TextInput")

    def copied(name, choice="Copy path"):
        menu(window, name, choice)
        window.click(pasted, "TextInput")
        window.shortcut("a")
        window.shortcut("v")
        return window.value(pasted, "TextInput")

    assert copied("a.txt") == "/home/ubuntu/a.txt"
    assert copied("my site") == "/home/ubuntu/my site"
    assert copied("/") == "/"
    window.click("my site", "ListItem")
    window.key(window.SHIFT, "Press")
    window.key(window.DOWN)
    window.key(window.SHIFT, "Release")
    assert copied("a.txt", "Copy paths").splitlines() == ["/home/ubuntu/my site", "/home/ubuntu/a.txt"]


@case
def window_unpack(env):
    """An archive is unpacked into its folder, into a new one or anywhere else. Nothing is replaced,
    and a broken one leaves nothing but a message. Its content can be seen before."""
    with zipfile.ZipFile(env.files / "site.zip", "w") as made:
        made.writestr("site/index.html", "hello")
        made.writestr("read me.txt", "read")
    (env.files / "broken.zip").write_text("no archive")
    (env.files / "plain.txt").write_text("")
    python_for_windows(env)
    window, _, _ = with_files(env)
    archive(window, "site.zip", "Unpack here")
    window.shows("read me.txt", "ListItem")
    assert (env.files / "site" / "index.html").read_text() == "hello"
    archive(window, "site.zip", "Unpack to /site/")
    window.shows("site (2)", "ListItem")
    assert (env.files / "site (2)" / "site" / "index.html").read_text() == "hello"

    archive(window, "site.zip", "Unpack to…")
    asks = window.inside("Unpack site.zip")
    assert asks.value("Folder on the server", "TextInput") == "/home/ubuntu"
    asks.type("Folder on the server", "~/other/deep")
    window.key(window.RETURN)
    window.wait(lambda: (env.files / "other" / "deep" / "read me.txt").read_text() == "read")
    window.hides("Unpack site.zip", "Groupbox")

    # The submenu with the keyboard, down to its last row.
    window.click("site.zip", "ListItem")
    window.key(window.MENU)
    window.shows("Archive", "Button")
    for key in (window.DOWN, window.DOWN, window.RIGHT, window.UP, window.RETURN):
        window.key(key)
    content = window.inside("site.zip")
    content.shows("site/index.html", "ListItem")
    content.click("Close")
    window.hides("site/index.html", "ListItem")

    before = sorted(path.name for path in env.files.iterdir())
    archive(window, "broken.zip", "Unpack here")
    window.shows("Not unpacked")
    assert sorted(path.name for path in env.files.iterdir()) == before
    window.click("plain.txt", "ListItem", button="Right")
    window.shows("Edit", "Button")
    window.click("Archive")
    window.shows("Pack into .zip", "Button")
    assert not window.all("Unpack here")
    window.key(window.ESCAPE)
    window.key(window.ESCAPE)
    window.hides("Download", "Button")
    window.click("site.zip", "ListItem", button="Right")
    window.shows("Download", "Button")
    assert not window.all("Edit"), "an archive is offered as a text"


@case
def window_install(env):
    """A program that the server lacks is installed after a question, with the password that sudo asks
    for, and then the archive is unpacked. The password is written nowhere."""
    unrar = env.path / "server" / "bin" / "unrar"
    # The computer of the test may have a real one.
    missing = tool(env, "unrar", "echo unrar >&2; exit 90")
    script = f'''printf '#!/bin/sh\\nfor last; do :; done; echo hi > "$last/from rar.txt"\\n' > "{unrar.as_posix()}"'''
    tool(env, "apt-get", script)
    tool(env, "id", "echo 1000")
    tool(env, "sudo", SUDO_ANY)
    (env.files / "old.rar").write_text("")
    window, _, _ = with_files(env)
    archive(window, "old.rar", "Unpack here")
    window.inside("Install unrar on the server?").click("Cancel")
    window.hides("Install unrar on the server?", "Groupbox")
    assert "exit 90" in missing.read_text()
    archive(window, "old.rar", "Unpack here")
    window.inside("Install unrar on the server?").click("Install")
    window.type("Password on the server", "wrong")
    window.key(window.RETURN)
    window.shows("Wrong password.")
    window.type("Password on the server", "sesame")
    window.key(window.RETURN)
    window.shows("from rar.txt", "ListItem")
    assert (env.files / "from rar.txt").read_text() == "hi\n"
    for path in env.home.rglob("*"):
        assert not path.is_file() or b"sesame" not in path.read_bytes(), path


@case
def window_several(env):
    """Several files are chosen with the mouse or the keyboard. Then the menu packs, downloads and
    deletes all of them."""
    for name in ("a.txt", "b.txt", "c.txt", "d.txt"):
        (env.files / name).write_text(name)
    python_for_windows(env)
    window, _, _ = with_files(env)
    window.click("a.txt", "ListItem")
    window.click("c.txt", "ListItem", modifiers={"control": True})
    window.shows("Selected: 2")
    archive(window, "c.txt", "Pack into .zip")
    window.shows("ubuntu.zip", "ListItem")
    with zipfile.ZipFile(env.files / "ubuntu.zip") as packed:
        assert sorted(packed.namelist()) == ["a.txt", "c.txt"]
    archive(window, "a.txt", "Pack into .tar.gz")
    window.shows("ubuntu.tar.gz", "ListItem")
    download(window, "a.txt")
    here = env.path / "Downloads"
    window.wait(lambda: sorted(path.name for path in here.iterdir()) == ["a.txt", "c.txt"])

    # From b to d, then one without the others.
    window.click("b.txt", "ListItem")
    window.key(window.SHIFT, "Press")
    window.key(window.DOWN)
    window.key(window.DOWN)
    window.key(window.SHIFT, "Release")
    window.shows("Selected: 3")
    window.click("c.txt", "ListItem", modifiers={"control": True})
    window.shows("Selected: 2")
    window.key("\x7f")
    window.inside("Delete all selected files (2)?").click("Delete")
    window.hides("d.txt", "ListItem")
    left = ["a.txt", "c.txt", "ubuntu.tar.gz", "ubuntu.zip"]
    window.wait(lambda: sorted(path.name for path in env.files.iterdir()) == left)


@case
def window_arrange(env):
    """Files and folders are made and renamed. What exists stays, and an open text goes along."""
    (env.files / "docs").mkdir()
    (env.files / "docs" / "note.txt").write_text("note")
    window, _, _ = with_files(env)
    menu(window, "docs", "New file…")
    asks = window.inside("New file")
    asks.click("Create")
    window.shows("Something has to be here.")
    asks.type("Name", "a/b")
    asks.click("Create")
    window.shows("A name cannot contain / and cannot be . or ..")
    asks.type("Name", "new.txt")
    window.key(window.RETURN)
    chosen(window, "new.txt")
    assert (env.files / "docs" / "new.txt").read_bytes() == b""
    menu(window, "docs", "New folder…")
    window.inside("New folder").type("Name", "inner")
    window.key(window.RETURN)
    chosen(window, "inner")
    assert (env.files / "docs" / "inner").is_dir()

    menu(window, "note.txt", "Edit")
    window.shows(content("note.txt"), "TextInput")
    window.key("x")
    menu(window, "note.txt", "Rename…")
    asks = window.inside("Rename note.txt")
    assert asks.value("Name", "TextInput") == "note.txt"
    asks.type("Name", "new.txt")
    window.key(window.RETURN)
    window.shows("Nothing was changed")
    assert (env.files / "docs" / "note.txt").read_text() == "note"
    window.click("docs", "ListItem", button="Right")
    window.click("Rename…")
    window.inside("Rename docs").type("Name", "papers")
    window.key(window.RETURN)
    window.shows("papers", "ListItem")
    window.click(content("note.txt"), "TextInput")
    window.shortcut("s")
    window.wait(lambda: "x" in (env.files / "papers" / "note.txt").read_text())


@case
def window_copy(env):
    """Copied files are pasted within the server, beside what is there. Files of Windows are uploaded, and
    without anything to paste nothing is offered."""
    (env.files / "docs" / "inner").mkdir(parents=True)
    (env.files / "note.txt").write_text("note")
    from_windows = env.path / "from windows.txt"
    from_windows.write_text("windows")
    clipboard = env.path / "clipboard"
    clipboard.write_text("")
    window, _, _ = with_files(env, INKEEPER_CLIPBOARD=str(clipboard))
    docs = env.files / "docs"
    window.click("docs", "ListItem", button="Right")
    window.shows("Copy path")
    window.hides("Paste")
    window.click("New file…")
    window.key(window.ESCAPE)

    menu(window, "note.txt", "Copy")
    menu(window, "docs", "Paste")
    chosen(window, "note.txt")
    window.wait(lambda: (docs / "note.txt").read_text() == "note")
    menu(window, "docs", "Paste")
    chosen(window, "note (2).txt")
    assert (docs / "note (2).txt").read_text() == "note"

    # With the keyboard. A folder that was copied and is still chosen gets its copy beside itself.
    window.click("docs", "ListItem")
    chosen(window, "docs")
    window.shortcut("c")
    window.shortcut("v")
    chosen(window, "docs (2)")
    assert sorted(path.name for path in (env.files / "docs (2)").iterdir()) == ["inner", "note (2).txt", "note.txt"]
    window.click("docs", "ListItem")
    menu(window, "inner", "Paste")
    window.shows("Nothing was changed")
    window.click("Close")

    # What was copied last counts.
    clipboard.write_text(str(from_windows), encoding="utf-8")
    menu(window, "inner", "Paste")
    window.wait(lambda: (docs / "inner" / "from windows.txt").read_text() == "windows")
    clipboard.write_text("")
    window.shows("from windows.txt", "ListItem")

    # What is gone by now is named.
    menu(window, "from windows.txt", "Copy")
    (docs / "inner" / "from windows.txt").unlink()
    menu(window, "docs", "Paste")
    window.wait(lambda: "/home/ubuntu/docs/inner/from windows.txt" in window.value("Message"))


@case
def window_move(env):
    """Files dragged onto a folder are moved after a question, which can be given up for good. The
    settings bring it back. Nothing is replaced, and a folder never goes into itself."""
    (env.files / "box" / "inner").mkdir(parents=True)
    for name in ("a.txt", "b.txt", "c.txt"):
        (env.files / name).write_text(name)
    (env.files / "box" / "c.txt").write_text("other")
    window, _, _ = with_files(env)
    window.drag("a.txt", "box")
    asks = window.inside("Move a.txt?")
    assert asks.value("Path") == "/home/ubuntu/box"
    asks.click("Cancel")
    window.hides("Move a.txt?", "Groupbox")
    assert (env.files / "a.txt").exists()

    window.drag("a.txt", "box")
    asks = window.inside("Move a.txt?")
    asks.click("Do not ask again", "Checkbox")
    asks.click("Move")
    window.wait(lambda: (env.files / "box" / "a.txt").read_text() == "a.txt")
    window.click("a.txt", "ListItem") if window.all("a.txt", "ListItem") else None
    window.drag("b.txt", "box")
    window.wait(lambda: (env.files / "box" / "b.txt").read_text() == "b.txt")
    assert not window.all("Move b.txt?")
    assert json.loads((env.home / "settings.json").read_text())["drop_without_asking"] is True
    window.drag("c.txt", "box")
    window.shows("Nothing was changed")
    assert (env.files / "box" / "c.txt").read_text() == "other"

    settings = open_settings(window, "127.0.0.1")
    settings.click("Files", "Tab")
    settings.click("Ask before dragged files are copied or moved", "Checkbox")
    settings.click("Close")
    window.hides("Settings", "Groupbox")
    window.drag("c.txt", "box")
    window.inside("Move c.txt?").click("Cancel")
    window.hides("Move c.txt?", "Groupbox")
    window.drag("box", "c.txt")
    time.sleep(0.3)
    assert not window.all("Move box?"), "a folder is moved to where it is"


@case
def window_upload(env):
    """Files and folders of this computer go into the folder whose menu was used. Names that are taken
    are asked about, and a folder without permission says so."""
    here = env.path / "mine"
    (here / "site" / "deep").mkdir(parents=True)
    (here / "site" / "deep" / "a.txt").write_text("a")
    (here / "b.txt").write_text("b")
    (env.files / "inbox").mkdir()
    (env.files / "locked").mkdir()
    window, _, _ = with_files(env, picks=os.pathsep.join([str(here / "site"), str(here / "b.txt")]))
    inbox = env.files / "inbox"
    menu(window, "inbox", "Upload files…")
    window.wait(lambda: (inbox / "site" / "deep" / "a.txt").read_text() == "a")
    window.wait(lambda: (inbox / "b.txt").read_text() == "b")
    window.hides("Uploading b.txt")
    menu(window, "inbox", "Upload files…")
    asks = window.inside("Upload all of these (2)?")
    assert asks.value("Already there", "TextInput") == "site\nb.txt"
    assert not asks.all("Skip", "Button") and not asks.all("Do not ask again", "Checkbox")
    asks.click("Keep both")
    window.wait(lambda: (inbox / "b (2).txt").read_text() == "b")
    window.hides("Uploading b.txt")
    assert sorted(path.name for path in inbox.iterdir()) == ["b (2).txt", "b.txt", "site", "site (2)"]

    (inbox / "site" / "mine.txt").write_text("mine")
    (here / "site" / "deep" / "a.txt").write_text("newer a")
    (here / "b.txt").write_text("newer b")
    menu(window, "inbox", "Upload files…")
    window.inside("Upload all of these (2)?").click("Cancel")
    window.hides("Upload all of these (2)?", "Groupbox")
    menu(window, "inbox", "Upload files…")
    window.inside("Upload all of these (2)?").click("Replace")
    window.wait(lambda: (inbox / "b.txt").read_text() == "newer b")
    assert (inbox / "site" / "deep" / "a.txt").read_text() == "newer a"
    assert (inbox / "site" / "mine.txt").read_text() == "mine"
    window.hides("Uploading b.txt")
    assert sorted(path.name for path in inbox.iterdir()) == ["b (2).txt", "b.txt", "site", "site (2)"]

    # Two failures share a message, and both are tried again.
    menu(window, "locked", "Upload files…")
    for _ in range(2):
        window.wait(lambda: window.value("Message") == "No permission to write to /home/ubuntu/locked\nsite\nb.txt")
        window.click("Try again")


@case
def window_drag_in(env):
    """Files dragged from Windows go to where they are let go. A closed folder opens when they rest on
    it, and the list moves at its ends. Those with a name that is taken can be left out."""
    here, drag = env.path / "mine", env.path / "drag"
    here.mkdir()
    for name in ("a.txt", "b.txt"):
        (here / name).write_text(f"new {name}")
    deep = env.files / "box" / "deep"
    deep.mkdir(parents=True)
    (deep / "a.txt").write_text("old")
    for number in range(60):
        (env.files / f"file {number:02}").write_text("")
    window, _, _ = with_files(env, INKEEPER_DRAG=str(drag))

    def over(x, y, end=""):
        draft = drag.with_suffix(".new")
        draft.write_text("\n".join([f"{x} {y}{end}", str(here / "a.txt"), str(here / "b.txt")]))
        window.wait(lambda: draft.replace(drag))

    def place(name):
        row = window.wait(lambda: window.all(name, "ListItem")[0])
        at, size = row["absolutePosition"], row["size"]
        return at.get("x", 0) + size["width"] / 2, at.get("y", 0) + size["height"] / 2

    over(*place("box"))
    window.shows("deep", "ListItem")
    over(*place("deep"))
    window.shows("a.txt", "ListItem")
    over(*place("deep"), " drop")
    asks = window.inside("Upload all of these (2)?")
    assert asks.value("Path") == "/home/ubuntu/box/deep"
    assert asks.value("Already there", "TextInput") == "a.txt"
    asks.click("Skip")
    window.wait(lambda: (deep / "b.txt").read_text() == "new b.txt")
    assert (deep / "a.txt").read_text() == "old"

    x, _ = place("box")
    assert not window.all("file 59", "ListItem")
    # The last row that is in sight, and then the first.
    over(x, 770)
    window.shows("file 59", "ListItem")
    over(x, 90)
    over(*window.wait(lambda: place("box")), " drop")
    asks = window.inside("Upload all of these (2)?")
    assert asks.value("Path") == "/home/ubuntu/box"
    asks.click("Upload")
    window.wait(lambda: (env.files / "box" / "b.txt").exists())


def content(name):
    return f"Content of {name}"


@case
def window_editor(env):
    """A text is opened, changed, searched and saved with its line ends. A change of somebody else is
    not overwritten without a question, and nothing that was typed is lost without one."""
    note, other = env.files / "note.txt", env.files / "other.txt"
    note.write_bytes(b"one\r\ntwo\r\n")
    other.write_text("other")
    (env.files / "picture.png").write_bytes(b"\x89PNG\0\0")
    window, server, serve = with_files(env)
    menu(window, "note.txt", "Edit")
    assert window.value(content("note.txt"), "TextInput") == "one\ntwo\n"
    window.key("x")
    window.shows("Not saved")
    window.shortcut("s")
    window.wait(lambda: note.read_bytes() == b"xone\r\ntwo\r\n")
    window.hides("Not saved")

    window.key("u")
    window.shows("Not saved")
    window.key(window.TAB)
    assert window.value(content("note.txt"), "TextInput") == "xu\tone\ntwo\n"
    window.shortcut("z")
    assert window.value(content("note.txt"), "TextInput") == "one\ntwo\n"
    window.shortcut("y")
    window.key(window.BACKSPACE)
    window.key(window.BACKSPACE)
    assert window.value(content("note.txt"), "TextInput") == "xone\ntwo\n"
    window.hides("Not saved")

    window.shortcut("f")
    window.type("Find in this file", "TWO")
    window.key(window.RETURN)
    window.key(window.ESCAPE)
    window.key("2")
    assert window.value(content("note.txt"), "TextInput") == "xone\n2\n"
    window.key(window.TAB)
    assert window.value(content("note.txt"), "TextInput") == "xone\n2\t\n"

    note.write_bytes(b"somebody else was here")
    window.shortcut("s")
    window.click("Save anyway")
    window.wait(lambda: note.read_bytes() == b"xone\r\n2\t\r\n")
    window.hides("Save anyway")

    # Opening another one asks, and so does closing the window.
    window.key("y")
    menu(window, "other.txt", "Edit")
    window.inside("Save the changes?").click("Cancel")
    window.shows(content("note.txt"), "TextInput")
    window.click("Close window")
    window.inside("Save the changes?").click("Cancel")
    menu(window, "other.txt", "Edit")
    window.inside("Save the changes?").click("Save")
    window.shows(content("other.txt"), "TextInput")
    assert note.read_bytes() == b"xone\r\n2\ty\r\n"

    # Escape leaves the question, and a later save does not close the file.
    window.key("o")
    window.click("Close file")
    window.shows("Save the changes?", "Groupbox")
    window.key(window.ESCAPE)
    window.hides("Save the changes?", "Groupbox")
    window.key(window.BACKSPACE)
    window.key("O")
    window.shortcut("s")
    window.wait(lambda: other.read_text() == "Oother")
    window.hides("Saving…")
    window.shows(content("other.txt"), "TextInput")
    window.key(window.BACKSPACE)
    window.shortcut("s")
    window.wait(lambda: other.read_text() == "other")

    # A lost connection keeps the text.
    window.click(content("other.txt"), "TextInput")
    window.shortcut("a")
    window.key("z")
    stop(server)
    window.shows("Connection lost", "Groupbox")
    serve()
    connected(window)
    assert window.value(content("other.txt"), "TextInput") == "z"
    window.click("Close file")
    window.inside("Save the changes?").click("Do not save")
    window.hides(content("other.txt"), "TextInput")
    assert other.read_text() == "other"
    menu(window, "picture.png", "Edit")
    window.shows("Not opened")
    window.click("Download")
    window.wait(lambda: (env.path / "Downloads" / "picture.png").read_bytes() == b"\x89PNG\0\0")
    window.click("Close window")
    assert window.process.wait(5) == 0


@case
def window_editor_slow(env):
    """What is typed and saved during a save is saved after it, also when the user leaves the file."""
    note = env.files / "note.txt"
    note.write_text("a")
    (env.files / "other.txt").write_text("other")
    window, _, _ = with_files(env, delay=400)
    menu(window, "note.txt", "Edit")
    window.wait(lambda: window.all(content("note.txt"), "TextInput"), 20)
    window.key("b")
    window.shortcut("s")
    window.shows("Saving…")
    window.key("c")
    window.shortcut("s")
    window.wait(lambda: note.read_text() == "bca", 20)
    window.wait(lambda: not window.all("Not saved") and not window.all("Saving…"), 20)

    window.key("d")
    window.shortcut("s")
    window.shows("Saving…")
    window.key("e")
    window.click("Close file")
    window.inside("Save the changes?").click("Save")
    window.wait(lambda: note.read_text() == "bcdea", 20)
    window.wait(lambda: not window.all(content("note.txt"), "TextInput"), 20)

    # Escape leaves the question, also when the save ends after it.
    menu(window, "note.txt", "Edit")
    window.wait(lambda: window.all(content("note.txt"), "TextInput"), 20)
    window.key("g")
    window.shortcut("s")
    window.shows("Saving…")
    window.click("Close file")
    window.shows("Save the changes?", "Groupbox")
    window.key(window.ESCAPE)
    window.hides("Save the changes?", "Groupbox")
    assert window.all("Saving…"), "too late to tell"
    window.wait(lambda: not window.all("Saving…"), 20)
    window.shows(content("note.txt"), "TextInput")
    window.key(window.BACKSPACE)

    # A save that ends while the question is open answers it.
    window.key("f")
    window.shortcut("s")
    window.shows("Saving…")
    window.click("Close file")
    window.shows("Save the changes?", "Groupbox")
    window.wait(lambda: not window.all("Save the changes?", "Groupbox"), 20)
    window.hides(content("note.txt"), "TextInput")
    assert note.read_text() == "fbcdea"


@case
def window_editor_large(env):
    """A file of any size opens at once and is read further where the user goes. Saving sends the changes
    and leaves the rest as it was, even what is no text. A file that became another one is noticed."""
    log = env.files / "big.log"
    lines = [b"line %d of a large file, which has many of them" % number for number in range(1_000_000)]
    lines[500_000] = b"no text: \xbf\xff"
    text = b"\n".join(lines)
    log.write_bytes(text)
    window, _, _ = with_files(env)
    menu(window, "big.log", "Edit")
    window.wait(lambda: "line 7 of" in window.value(content("big.log"), "TextInput"), 5)
    window.shortcut(window.END)
    window.wait(lambda: "line 999999 of" in window.value(content("big.log"), "TextInput"), 60)
    window.key("!")
    window.shortcut(window.HOME)
    window.key("?")
    window.shortcut("s")
    window.wait(lambda: log.stat().st_size == len(text) + 2, 30)
    window.hides("Saving…")
    window.hides("Not saved")
    assert log.read_bytes() == b"?" + text + b"!"

    # What is searched may have been given back long ago.
    window.shortcut("f")
    window.type("Find in this file", "line 700123 of")
    window.key(window.RETURN)
    window.wait(lambda: "line 700123 of" in window.value(content("big.log"), "TextInput"), 60)
    window.key(window.ESCAPE)
    window.key("X")
    window.shortcut("z")
    window.hides("Not saved")

    window.click("Close file")
    menu(window, "big.log", "Edit")
    window.shows(content("big.log"), "TextInput")
    log.write_bytes(b"a new one")
    window.shortcut(window.END)
    window.shows("The rest cannot be read: the file on the server was changed after you opened it.", "Groupbox")
    window.click("Open again")
    window.wait(lambda: window.value(content("big.log"), "TextInput") == "a new one")


SUDO = """#!/bin/sh
# Plays sudo: the password is "sesame", and it may write to what the user may only read.
if [ "$1" = -n ]; then echo "sudo: a password is required" >&2; exit 1; fi
IFS= read -r password
if [ "$password" != sesame ]; then echo "sudo: 1 incorrect password attempt" >&2; exit 1; fi
while [ "$1" != sh ]; do shift; done
chmod u+w "$6"
"$@"
"""


# Plays sudo for any command: the password is "sesame".
SUDO_ANY = """if [ "$1" = -n ]; then echo "sudo: a password is required" >&2; exit 1; fi
IFS= read -r password
if [ "$password" != sesame ]; then echo "sudo: 1 incorrect password attempt" >&2; exit 1; fi
while [ "$1" != sh ]; do shift; done
exec "$@"
"""


@case
def window_editor_admin(env):
    """A file of the system is saved through sudo, which asks for the password once it is needed. The
    password is written nowhere."""
    if os.name != "nt" and os.getuid() == 0:
        return "left out: root may write to everything"
    config, tools = env.files / "nginx.conf", env.path / "server" / "bin"
    config.write_text("old")
    config.chmod(0o444)
    tools.mkdir()
    (tools / "sudo").write_text(SUDO, newline="\n")
    (tools / "sudo").chmod(0o755)
    window, _, _ = with_files(env)
    window.shows("nginx.conf", "ListItem")
    assert not window.all("/", "ListItem"), "the system is hidden until it is allowed"
    menu(window, "nginx.conf", "Edit")
    window.shows(content("nginx.conf"), "TextInput")
    window.key("x")
    window.shortcut("s")
    window.shows("Not saved: your user may not write to this file. Settings > Danger zone allows saving as administrator.", "Groupbox")
    assert not window.all("Save as administrator")

    allow = "Show system files and allow changing them"
    settings = open_settings(window, "127.0.0.1")
    settings.click("Danger zone", "Tab")
    settings.click(allow, "Checkbox")
    window.key(window.ESCAPE)
    window.shows("/", "ListItem")
    window.click("Save as administrator")
    window.type("Password on the server", "wrong")
    window.key(window.RETURN)
    window.shows("Not saved: wrong password.", "Groupbox")
    window.type("Password on the server", "sesame")
    window.key(window.RETURN)
    window.wait(lambda: config.read_text() == "xold")
    window.hides("Not saved")
    for path in env.home.rglob("*"):
        assert not path.is_file() or b"sesame" not in path.read_bytes(), path

    settings = open_settings(window, "127.0.0.1")
    settings.click("Danger zone", "Tab")
    settings.click(allow, "Checkbox")
    window.key(window.ESCAPE)
    window.hides("/", "ListItem")
    window.shows("nginx.conf", "ListItem")


def says(window, text):
    """The terminal shows a line with this text."""
    window.wait(lambda: any(
        text in window.tool("get_element_properties", elementHandle=line).get("accessibleLabel", "")
        for line in window.find(matchElementId="Screen::row")
    ))


def enter(window, text):
    for character in text + window.RETURN:
        window.key(character)


@case
def window_terminal_daily(env):
    """Pasted lines do not run without a question, a terminal with a program is not closed without one,
    and the height of the panel is still there after a restart."""
    (env.files / "two.sh").write_text("echo fir''st\necho sec''ond\n")
    window, _, _ = with_files(env)
    menu(window, "two.sh", "Edit")
    window.click(content("two.sh"), "TextInput")
    window.shortcut("a")
    window.shortcut("c")
    window.shortcut("`")
    says(window, "welcome")
    window.shortcut("v")
    asks = window.inside("Run 2 lines?")
    assert asks.value("Run 2 lines?", "TextInput") == "echo fir''st\necho sec''ond"
    asks.click("Cancel")
    window.hides("Run 2 lines?", "Groupbox")
    # The terminal has the keys again.
    window.shortcut("v")
    window.inside("Run 2 lines?").click("Paste and run")
    says(window, "second")

    window.click("New terminal")
    window.shows("Terminal 2", "Tab")
    tool(env, "ps", """case "$*" in
*ppid*) printf 'pts/0 10 10\\n? 15 -1\\npts/1 20 25\\n' ;;
*25) echo nano ;;
esac""")
    window.click("Close Terminal 1")
    window.hides("Terminal 2", "Tab")
    window.click("New terminal")
    window.shows("Terminal 2", "Tab")
    window.click("Close Terminal 2")
    asks = window.inside("Close this terminal?")
    asks.shows("“nano” is still running in it and will be ended.")
    asks.click("Cancel")
    window.hides("Close this terminal?", "Groupbox")
    window.shows("Terminal 2", "Tab")
    window.click("Close Terminal 2")
    window.inside("Close this terminal?").click("Close terminal")
    window.hides("Terminal 2", "Tab")

    before = window.value("Terminal", "TextInput")
    ledge = window.find(matchElementId="App::ledge")[0]
    window.tool("drag_element", elementHandle=ledge, target={"x": 700, "y": 300})
    after = window.wait(lambda: window.value("Terminal", "TextInput") != before and window.value("Terminal", "TextInput"))
    assert int(after.split("x")[1]) > int(before.split("x")[1]) + 5
    window.wait(lambda: json.loads((env.home / "settings.json").read_text())["terminal_height"] > 400)
    tool(env, "ps", "echo pts/0 10 10")
    window.click("Close window")
    assert window.process.wait(5) == 0
    window = env.window()
    connected(window)
    window.shortcut("`")
    window.wait(lambda: window.value("Terminal", "TextInput") == after)


FRONT = """case "$*" in
*ppid*) printf 'pts/0 10 25\\n' ;;
*25) echo nano ;;
esac"""


@case
def window_leaving(env):
    """Whoever leaves a server or closes the window is asked once if that ends a program or work, also if
    the server does not answer in time. Without anything that runs nobody is asked."""
    (env.files / "a.tar").write_text("")
    window, _, _ = with_files(env)
    tool(env, "tar", "exec sleep 60")
    window.shortcut("`")
    says(window, "welcome")
    tool(env, "ps", FRONT)
    archive(window, "a.tar", "Unpack here")
    window.shows("Unpacking a.tar")
    window.click("Close window")
    asks = window.inside("Close Inkeeper?")
    asks.shows("“nano” in a terminal")
    asks.shows("Unpacking a.tar")
    asks.click("Stay")
    window.hides("Close Inkeeper?", "Groupbox")
    window.shows("Terminal 1", "Tab")
    window.shows("Unpacking a.tar")

    window.click("127.0.0.1")
    window.click("Disconnect")
    asks = window.inside("Leave this server?")
    asks.shows("“nano” in a terminal")
    asks.click("Close anyway")
    window.hides("Unpacking a.tar")
    window.hides("Terminal 1", "Tab")

    # Only shells that wait, so nobody is asked.
    tool(env, "ps", "echo pts/0 10 10")
    window.click("Connect")
    connected(window)
    window.click("New terminal")
    says(window, "welcome")
    window.click("127.0.0.1")
    window.click("Disconnect")
    window.shows("Connect", "Button")

    # A server that takes too long. A text goes first, and is still there for whoever stays.
    tool(env, "ps", "exec sleep 5")
    (env.files / "note.txt").write_text("note")
    window.click("Connect")
    connected(window)
    window.click("New terminal")
    says(window, "welcome")
    menu(window, "note.txt", "Edit")
    window.click(content("note.txt"), "TextInput")
    window.key("x")
    window.click("Close window")
    window.inside("Save the changes?").click("Do not save")
    asks = window.inside("Close Inkeeper?")
    asks.shows("The server does not tell whether programs are running in the terminals. They would be stopped.")
    asks.click("Stay")
    window.hides("Close Inkeeper?", "Groupbox")
    assert "x" in window.value(content("note.txt"), "TextInput")
    window.click("Close window")
    window.inside("Save the changes?").click("Do not save")
    window.inside("Close Inkeeper?").click("Close anyway")
    assert window.process.wait(5) == 0


@case
def window_terminal(env):
    """A terminal starts in the folder whose menu was used, has the size of the window, and there may
    be several. What it has shown stays after the connection is lost."""
    (env.files / "docs").mkdir()
    window, server, serve = with_files(env)
    menu(window, "docs", "Open terminal here")
    window.shows("Terminal", "TextInput")
    enter(window, "pwd")
    says(window, "/home/ubuntu/docs")
    enter(window, "echo $((6*7))")
    says(window, "42")

    window.click("New terminal")
    window.shows("Terminal 2", "Tab")
    says(window, "welcome " + window.value("Terminal", "TextInput"))
    enter(window, "echo second")
    says(window, "second")
    enter(window, "trap 'echo > ended' EXIT")
    window.click("Terminal 1", "Tab")
    says(window, "42")
    window.click("Close Terminal 2")
    window.hides("Terminal 2", "Tab")
    # Nothing of it goes on at the server.
    window.wait(lambda: (env.files / "ended").exists())

    window.shortcut("`")
    window.hides("Terminal", "TextInput")
    window.shortcut("`")
    says(window, "42")

    stop(server)
    window.shows("Connection lost", "Groupbox")
    window.shows("Ended with the connection")
    says(window, "42")
    serve()
    connected(window)
    window.click("New terminal")
    enter(window, "exit")
    window.hides("Terminal 2", "Tab")
