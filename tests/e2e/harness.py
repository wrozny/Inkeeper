"""Shared pieces of the window tests: case registry, isolated homes and a driver for the window."""

import base64
import copy
import http.client
import json
import os
import pathlib
import random
import socket
import subprocess
import tempfile
import threading
import time
import zlib

EXE = ".exe" if os.name == "nt" else ""
REPO = pathlib.Path(__file__).resolve().parents[2]
GUI = pathlib.Path(os.environ.get("INKEEPER_GUI", REPO / "target" / "debug" / f"inkeeper{EXE}"))
SERVER = pathlib.Path(os.environ.get("INKEEPER_TEST_SERVER", REPO / "target" / "debug" / f"test-server{EXE}"))
MCP = pathlib.Path(os.environ.get("INKEEPER_MCP", REPO / "target" / "debug" / f"inkeeper-mcp{EXE}"))
CASES = {}


def case(function):
    """Registers a scenario. Its docstring states requirement, steps and expected result."""
    assert function.__doc__, f"{function.__name__} needs a docstring"
    CASES[function.__name__] = function
    return function


class Env:
    """Private home folder of one scenario, removed when it ends."""

    def __init__(self):
        self._dir = tempfile.TemporaryDirectory(prefix="inkeeper-e2e-")
        self.path = pathlib.Path(self._dir.name).resolve()
        self.home = self.path / "home"
        self._children = []

    @property
    def variables(self):
        """The environment of this process, but with the private home folder."""
        return {**os.environ, "USERPROFILE": str(self.path), "HOME": str(self.path)}

    def spawn(self, command, **options):
        child = subprocess.Popen(command, **options)
        self._children.append(child)
        return child

    def window(self, windows_language="en", **variables):
        return Window(self, INKEEPER_LANG=windows_language, **variables)

    def key(self, name, kind="ed25519", passphrase=""):
        """Makes a private key in the SSH folder of this scenario."""
        path = self.path / ".ssh" / name
        path.parent.mkdir(exist_ok=True)
        subprocess.run(["ssh-keygen", "-q", "-t", kind, "-N", passphrase, "-f", path], check=True)
        return path

    @property
    def files(self):
        """The home folder on the server. What special names mean is in test-server/src/files.rs."""
        folder = self.path / "server" / "home" / "ubuntu"
        folder.mkdir(parents=True, exist_ok=True)
        return folder

    def server(self, port, host_key, user_key, delay=0):
        """Starts an SSH server on this computer that knows only the user ubuntu with this key.

        `delay` are milliseconds before each part of a list of files, for a slow line.
        """
        self.files
        command = [str(SERVER), str(port), str(host_key), f"{user_key}.pub", str(self.path / "server"), str(delay)]
        server = self.spawn(command, stdout=subprocess.PIPE, text=True)
        assert server.stdout.readline().strip() == "ready"
        return server

    def host_key(self, name="host"):
        """A key for a server, out of the folder in which the app looks for keys."""
        path = self.path / name
        subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", path], check=True)
        return path

    def close(self):
        for child in self._children:
            if child.poll() is None:
                child.kill()
            child.wait()
            for pipe in (child.stdin, child.stdout):
                if pipe:
                    pipe.close()
        # What the server has started may still be on its way out, and Windows keeps its folder until then.
        for attempt in range(20):
            try:
                return self._dir.cleanup()
            except OSError:
                if attempt == 19:
                    raise
                time.sleep(0.2)


def free_port():
    """A free port below the ephemeral range, where a client could connect to itself."""
    while True:
        port = random.randrange(20000, 45000)
        with socket.socket() as probe:
            try:
                probe.bind(("127.0.0.1", port))
                return port
            except OSError:
                continue


class ToolError(Exception):
    """The test server answered with isError."""


class Window:
    """The app without a display, driven through the test server built into Slint.

    Elements are found by accessible name, so every scenario also checks accessibility.
    """

    RETURN, ESCAPE, CONTROL, SHIFT = "\n", "\x1b", "\x11", "\x10"
    TAB, UP, DOWN, LEFT, RIGHT, MENU = "\t", "\uf700", "\uf701", "\uf702", "\uf703", "\uf735"
    BACKSPACE = "\b"
    HOME, END = "\uf729", "\uf72b"

    def __init__(self, env, program=GUI, **variables):
        self._port = free_port()
        self._connections = threading.local()
        extra = {
            "INKEEPER_HOME": str(env.home),
            # Windows would name the real one.
            "INKEEPER_DOWNLOADS": str(env.path / "Downloads"),
            "SLINT_MCP_PORT": str(self._port),
            "SLINT_BACKEND": "headless-software",
            **variables,
        }
        self.process = env.spawn([str(program)], env={**env.variables, **extra}, stderr=subprocess.DEVNULL)
        self.handle = self.wait(lambda: self.tool("list_windows")["windowHandles"][0], 20)
        self.root = self.tool("get_window_properties", windowHandle=self.handle)["rootElementHandle"]
        # Until the first picture is drawn, a click would miss everything.
        self.wait(lambda: self.tool("get_element_properties", elementHandle=self.grip())["size"]["width"] > 100)

    def grip(self):
        """The empty part of the title bar. It has no name, because it is not a control."""
        return self.find(matchElementId="TitleBar::grip")[0]

    def _connect(self):
        """Opens a connection to the test server that is known to work.

        On Windows the server now and then never notices what comes over a new connection. One that
        has answered keeps answering, so each thread stays with its own, and a read goes first:
        unlike an action it can be repeated.
        """
        for attempt in range(5):
            server = http.client.HTTPConnection("127.0.0.1", self._port, timeout=1)
            try:
                self._ask(server, "list_windows", {})
                server.sock.settimeout(10)
                return server
            except OSError as error:
                server.close()
                if attempt == 4 or not isinstance(error, TimeoutError):
                    raise

    @staticmethod
    def _ask(server, name, arguments):
        body = {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": arguments}}
        server.request("POST", "/mcp", json.dumps(body), {"Content-Type": "application/json"})
        return json.loads(server.getresponse().read())["result"]

    def tool(self, name, **arguments):
        mine = self._connections
        if not getattr(mine, "server", None):
            mine.server = self._connect()
        try:
            result = self._ask(mine.server, name, arguments)
        except OSError:
            mine.server.close()
            mine.server = None
            raise
        if result.get("isError"):
            raise ToolError(result["content"][0]["text"])
        for part in result["content"]:
            if part["type"] == "image":
                return base64.b64decode(part["data"])
        return json.loads(result["content"][0]["text"])

    def wait(self, probe, seconds=20):
        """Returns the first truthy result of `probe`. The time is for a busy computer."""
        deadline = time.time() + seconds
        while True:
            try:
                if result := probe():
                    return result
                problem = "never became true"
            except (OSError, LookupError, ToolError) as error:
                problem = repr(error)
            if time.time() > deadline:
                raise AssertionError(f"timed out: {problem}")
            time.sleep(0.05)

    def find(self, **criterion):
        """Handles of all elements that meet one criterion of the test server."""
        found = self.tool("query_element_descendants", elementHandle=self.root, queryStack=[criterion], findAll=True)
        handles = found.get("elementHandles", [])
        return list({tuple(sorted(h.items())): h for h in handles}.values())

    def all(self, label, role=None):
        """Properties of all elements with this accessible name."""
        handles = self.find(matchElementAccessibleLabel=label)
        elements = [{**self.tool("get_element_properties", elementHandle=h), "handle": h} for h in handles]
        return [e for e in elements if role in (None, e.get("accessibleRole"))]

    def inside(self, dialog):
        """The same window, but only what is in an open dialog."""
        view = copy.copy(self)
        view.root = self.wait(lambda: self.all(dialog, "Groupbox")[0])["handle"]
        return view

    def shows(self, label, role=None):
        self.wait(lambda: self.all(label, role))

    def hides(self, label, role=None):
        self.wait(lambda: not self.all(label, role))

    def value(self, label, role=None):
        return self.wait(lambda: self.all(label, role)[0]).get("accessibleValue", "")

    def click(self, label, role="Button", **how):
        """Clicks an element, with `button="Right"` for its menu."""
        # A click on one that is still switched off would be lost.
        ready = lambda: [one for one in self.all(label, role) if role != "Button" or one.get("accessibleEnabled")][0]
        element = self.wait(ready)
        self.tool("click_element", elementHandle=element["handle"], **how)

    def drag(self, label, onto):
        """Drags a file of the tree onto another one."""
        element = self.wait(lambda: self.all(label, "ListItem")[0])
        target = self.wait(lambda: self.all(onto, "ListItem")[0])
        place, size = target["absolutePosition"], target["size"]
        middle = {"x": place.get("x", 0) + size["width"] / 2, "y": place.get("y", 0) + size["height"] / 2}
        self.tool("drag_element", elementHandle=element["handle"], target=middle)

    def choose(self, label, option):
        """Picks an option of a drop-down list."""
        self.click(label, "Combobox")
        self.click(option)

    def dark(self):
        """Whether the window is drawn dark, told by the first pixel, which is the edge line."""
        image = self.tool("take_screenshot", windowHandle=self.handle)
        at, data = 8, b""
        while at < len(image):
            size = int.from_bytes(image[at:at + 4], "big")
            if image[at + 4:at + 8] == b"IDAT":
                data += image[at + 8:at + 8 + size]
            at += size + 12
        # The first byte is the filter of the row, which leaves its first pixel as it is.
        return max(zlib.decompress(data)[1:4]) < 128

    def key(self, text, kind="PressAndRelease"):
        self.tool("dispatch_key_event", windowHandle=self.handle, text=text, eventType=kind)

    def shortcut(self, key):
        self.key(self.CONTROL, "Press")
        self.key(key)
        self.key(self.CONTROL, "Release")

    def type(self, label, text):
        """Clicks into a field and replaces its text."""
        self.click(label, "TextInput")
        self.shortcut("a")
        for character in text:
            self.key(character)

    def screenshot(self, path):
        pathlib.Path(path).write_bytes(self.tool("take_screenshot", windowHandle=self.handle))
