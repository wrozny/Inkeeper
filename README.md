# Inkeeper

Minimalistic app for controlling your servers via SSH. Native Rust with [Slint](https://slint.dev), no browser inside.

**Status:** early, but complete: files, a text editor, terminals and access for coding agents.

- **Your keys stay where they are.** Inkeeper stores only the path of a private key, and never its passphrase.
- **It knows your servers.** The first connection shows the fingerprint of the server. If another one answers later, Inkeeper stops and warns you.
- **It reconnects by itself**, at the start and after the network was gone.
- **Files like on your own computer.** Browse, create, rename, move and delete, several at once. Pack and unpack archives, and look into them. Drag files between Windows and the server; a folder travels as a zip.
- **An editor and terminals in the same window.** The editor opens files of any size at once, notices when somebody else has changed the file, and saves system files through `sudo` once you allow it in the settings.
- **A Minecraft server in a few clicks.** Under *Services*: TerraFirmaGreg, a modpack from CurseForge, Vanilla, Paper, Fabric, Forge or NeoForge, with the right Java and scripts to start and stop it. The version of the pack and of every mod can be chosen, so that it is the same as that of the players. Mods can be added later, and its console opens in a terminal. CurseForge needs your own API key, which stays encrypted on this computer.
- **Websites with HTTPS.** Show a folder of files, or an app that runs on a port of the server. Inkeeper installs [Caddy](https://caddyserver.com), which gets the certificate for your domain by itself.
- **Services that others can reach.** Inkeeper checks from your computer whether the port of a service answers, opens it in the firewall of the server once you agree, and lets a service start with the machine if you want that. For the firewall of a provider, such as Oracle Cloud, it tells you what to enter there.
- **Agents only where you allow it.** Per server you choose between nothing, chosen folders, only reading and everything. In a folder, such as that of one Minecraft server, they read, change only settings files, or change everything.

Settings and servers are in `%USERPROFILE%\.inkeeper`.

## Install

You need [Rust](https://rustup.rs) with the MSVC build tools, on Windows 10 or later. This command builds Inkeeper, copies it to `%LOCALAPPDATA%\Programs\Inkeeper` and adds it to the start menu, without the rights of an administrator:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\install.ps1
```

Run it again to update, also while Inkeeper is open. Your servers and settings stay.

To give Inkeeper to somebody else, `scripts\build.ps1` creates `dist\inkeeper-<version>-setup.exe`. This also needs [NSIS](https://nsis.sourceforge.io) (`winget install NSIS.NSIS`).

## Connect an agent

In the settings under *Agents (MCP)* choose what agents may do on each server. To let them into single folders, right-click a folder and choose *Access for agents*, or use the options of a service. Then copy the instruction and give it to your agent. For Claude Code it contains this command:

```powershell
claude mcp add --scope user inkeeper -- "$env:LOCALAPPDATA\Programs\Inkeeper\inkeeper-mcp.exe"
```

Agents work also while the window is closed. Two things stay with you: a server has to be connected once in the window, where you confirm its key, and a key with a passphrase has to be in the SSH agent of Windows (`ssh-add`).

| Permission | Tools |
| --- | --- |
| Always | `list_servers` |
| Only read | `list_files`, `read_file`, `download` |
| Everything | also `edit_file`, `write_file`, `upload`, `delete`, `run_command` |

## Run

You need [Rust](https://rustup.rs) with the MSVC build tools, on Windows 10 or later.

```powershell
cargo run -p inkeeper
```

The first build takes several minutes. `cargo build --release` creates `target\release\inkeeper.exe`.

## Where things are

| Place | Content |
| --- | --- |
| `crates/inkeeper-core` | Connections, servers, host keys and settings, without any interface |
| `crates/inkeeper` | The window: interface (`ui/*.slint`), logic (`src/shell`), translations (`lang`) |
| `crates/inkeeper-mcp` | The MCP server for agents |
| `crates/test-server` | A small SSH server for the tests |
| `tests/e2e` | Scenarios that drive the real window |

Coding agents start with [`AGENTS.md`](AGENTS.md).

## Test

```powershell
powershell -ExecutionPolicy Bypass -File scripts\check.ps1
```

This needs Python 3 and the OpenSSH client, which is part of Windows. `-Part Lint`, `-Part Core` and `-Part Window` run one part.

## License

Inkeeper is released under the [MIT license](LICENSE).

[![Made with Slint](https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-light.svg)](https://slint.dev)

The interface uses [Slint](https://slint.dev) under its royalty-free license.
