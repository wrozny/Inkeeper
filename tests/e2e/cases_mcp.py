"""Scenarios of the MCP server, together with the window that gives the permissions."""

import json
import pathlib
import shutil
import subprocess
import time

from cases_window import content, menu, open_settings, with_files
from harness import GUI, MCP, case


class Agent:
    """An agent that talks to the MCP server."""

    def __init__(self, env, *command):
        variables = {**env.variables, "INKEEPER_HOME": str(env.home)}
        self.process = env.spawn(
            command or [str(MCP)], env=variables, stdin=subprocess.PIPE, stdout=subprocess.PIPE, encoding="utf-8"
        )
        self._last = 0
        client = {"name": "test-agent", "version": "1"}
        self.about = self.ask("initialize", protocolVersion="2025-06-18", clientInfo=client)

    def send(self, message):
        self.process.stdin.write(json.dumps({"jsonrpc": "2.0", **message}) + "\n")
        self.process.stdin.flush()

    def ask(self, method, **params):
        self._last += 1
        self.send({"id": self._last, "method": method, "params": params})
        reply = json.loads(self.process.stdout.readline())
        assert reply["id"] == self._last
        return reply["result"]

    def call(self, tool, **arguments):
        """The text of the answer. It starts with an exclamation mark when the call has failed."""
        result = self.ask("tools/call", name=tool, arguments=arguments)
        return ("!" if result["isError"] else "") + result["content"][0]["text"]


def allow(window, choice):
    settings = open_settings(window, "127.0.0.1")
    settings.click("Agents (MCP)", "Tab")
    settings.choose("Agents on 127.0.0.1", choice)
    return settings


@case
def mcp_permissions(env):
    """Without permission an agent gets nowhere, with "only read" it changes nothing, and taking a
    permission away works at once. The settings show who is connected and where."""
    (env.files / "note.txt").write_text("secret")
    window, _, _ = with_files(env)
    agent = Agent(env)
    assert agent.about["protocolVersion"] == "2025-06-18"
    assert "1 more that you may not use" in agent.call("list_servers")
    assert agent.call("read_file", server="127.0.0.1", path="note.txt").startswith("!You may not use")

    settings = allow(window, "Only read")
    settings.shows("test-agent", "ListItem")
    window.wait(lambda: "you may only read" in agent.call("list_servers"))
    assert agent.call("read_file", server="127.0.0.1", path="note.txt") == "secret"
    assert "note.txt (6 bytes)" in agent.call("list_files", server="127.0.0.1")
    window.wait(lambda: settings.all("test-agent", "ListItem")[0]["accessibleDescription"] == "127.0.0.1")
    for tool in agent.ask("tools/list")["tools"]:
        if tool["name"] not in ("list_servers", "list_files", "read_file", "download"):
            answer = agent.call(tool["name"], server="127.0.0.1", path="note.txt", text="", command="touch x")
            assert answer.startswith("!On 127.0.0.1 you may only read"), f"{tool['name']}: {answer}"
    assert sorted(p.name for p in env.files.iterdir()) == ["note.txt"]

    # Also what is going on ends with the permission.
    settings.choose("Agents on 127.0.0.1", "Everything")
    window.wait(lambda: "do everything" in agent.call("list_servers"))
    started = time.time()
    agent.send({"id": "long", "method": "tools/call", "params": {
        "name": "run_command", "arguments": {"server": "127.0.0.1", "command": "sleep 15"}}})
    settings.choose("Agents on 127.0.0.1", "Nothing")
    answer = json.loads(agent.process.stdout.readline())["result"]
    assert answer["isError"] and "taken the permission away" in answer["content"][0]["text"], answer
    assert time.time() - started < 10
    window.wait(lambda: agent.call("read_file", server="127.0.0.1", path="note.txt").startswith("!You may"))
    agent.process.stdin.close()
    assert agent.process.wait(5) == 0
    settings.hides("test-agent", "ListItem")


@case
def mcp_instruction(env):
    """The copied instruction has a command for Claude Code and an entry for other clients, and both
    start the real program. Without that program the settings say so."""
    (env.files / "note.txt").write_text("")
    programs = env.path / "In keeper"
    programs.mkdir()
    window, _, _ = with_files(env, program=shutil.copy(GUI, programs))
    settings = open_settings(window, "127.0.0.1")
    settings.click("Agents (MCP)", "Tab")
    missing = "The program inkeeper-mcp is missing in the folder of Inkeeper, so no agent can connect. Install Inkeeper again."
    settings.shows(missing)
    assert not settings.all("Copy instruction", "Button")
    there = pathlib.Path(shutil.copy(MCP, programs))
    settings.hides(missing)
    settings.click("Copy instruction")
    settings.shows("Copied", "Button")
    window.key(window.ESCAPE)
    menu(window, "note.txt", "Edit")
    window.click(content("note.txt"), "TextInput")
    window.shortcut("v")
    text = window.value(content("note.txt"), "TextInput")
    command = next(line for line in text.splitlines() if line.startswith("claude mcp add"))
    assert command.split(" -- ")[1] == f'"{there}"', command
    entry = json.loads(text[text.index("{"):text.rindex("}") + 1])["mcpServers"]["inkeeper"]
    agent = Agent(env, entry["command"], *entry["args"])
    assert "1 more that you may not use" in agent.call("list_servers")


@case
def mcp_work(env):
    """With full permission an agent edits, writes, copies, deletes and runs commands, also while the
    window is closed. Mistakes come back as messages it can act on."""
    (env.files / "site.conf").write_bytes(b"port 80\r\nname a\r\nname b\r\n")
    window, server, serve = with_files(env)
    allow(window, "Everything")
    window.key(window.ESCAPE)
    window.click("Close window")
    assert window.process.wait(5) == 0

    agent = Agent(env)

    def call(tool, **arguments):
        return agent.call(tool, server="127.0.0.1", **arguments)

    assert call("edit_file", path="site.conf", old="port 80", new="port 81").startswith("Replaced 1")
    assert "2 times" in call("edit_file", path="site.conf", old="name", new="host")
    assert "not in the file" in call("edit_file", path="site.conf", old="nothing", new="")
    assert (env.files / "site.conf").read_bytes() == b"port 81\r\nname a\r\nname b\r\n"
    assert call("read_file", path="~/site.conf", first_line=2, lines=1) == (
        "[Lines 2 to 2 of 3, go on with first_line 3]\nname a\n"
    )
    assert call("write_file", path="new.txt", text="żółw\n").startswith("Wrote")
    assert (env.files / "new.txt").read_text(encoding="utf-8") == "żółw\n"
    assert "exists already" in call("write_file", path="new.txt", text="")

    answer = call("run_command", command="cat new.txt; echo 'it''s' >&2; exit 3")
    assert "Exit status 3" in answer and "żółw" in answer and "its" in answer, answer
    assert call("run_command", command="sleep 9", seconds=1).startswith("!Still running after 1 s")

    here = env.path / "agent"
    here.mkdir()
    assert "Copied" in call("download", path="new.txt", to=str(here))
    (here / "new.txt").rename(here / "back.txt")
    assert "/home/ubuntu/back.txt" in call("upload", **{"from": str(here / "back.txt")}, folder="~")
    assert call("delete", path="back.txt") == "Deleted /home/ubuntu/back.txt"
    assert not (env.files / "back.txt").exists()
    assert "so it stays" in call("delete", path="/home/ubuntu")
    assert call("delete", path="back.txt").startswith("!Not found")

    # A cancelled call gets no answer, and the next one works.
    agent.send({"id": "x", "method": "tools/call", "params": {
        "name": "run_command", "arguments": {"server": "127.0.0.1", "command": "sleep 5"}}})
    agent.send({"method": "notifications/cancelled", "params": {"requestId": "x"}})
    assert agent.ask("ping") == {}

    # A connection that is lost comes back by itself.
    server.kill()
    server.wait()
    serve()
    window.wait(lambda: "site.conf" in call("list_files"))


@case
def mcp_impostor(env):
    """An agent never talks to a server that shows another key than the one the user has trusted."""
    window, server, _ = with_files(env)
    allow(window, "Everything")
    window.process.kill()
    server.kill()
    server.wait()
    port = json.loads((env.home / "servers.json").read_text())["servers"][0]["port"]
    env.server(port, env.host_key("other"), env.path / ".ssh" / "id_ed25519")
    answer = Agent(env).call("list_files", server="127.0.0.1")
    assert answer.startswith("!The server has another key than before"), answer
