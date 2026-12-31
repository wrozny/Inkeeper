# Working on Inkeeper

Inkeeper is a minimalistic desktop app for controlling servers via SSH, written in Rust with Slint. No Electron and no web view.

## Tasks are on Shive

[Shive](https://github.com/wrozny/Shive) is the task board shared by the owner and all agents. Its MCP server is called `shive`.

- Start every session with `brief`. It replaces reading old tasks and most of the code.
- Claim a task with `start_task` before the work and hand it over with `finish_task`. Only the owner accepts tasks.
- Work that belongs to no task yet, or that turns up on the way, goes on the board with `add_tasks`.
- Notes and answers of the owner are binding. If the direction is open, propose a solution with `ask_owner`.
- If the server is missing, check `claude mcp get shive`. Register it once for all projects, then start a new conversation:

  ```powershell
  claude mcp add --scope user shive -- "$env:LOCALAPPDATA\Programs\Shive\shive-mcp.exe"
  ```

## Interface

Use the skill `app-ui-design` in `.claude/skills` for every change of the interface.

These rules are set by the owner:

- **Custom title bar.** The app draws its own title bar and window buttons. The frame of the system is not used. Moving, resizing, maximizing and double-clicking the bar have to work as in any other Windows app.
- **Custom menus.** Every context menu and drop-down menu is drawn by the app, never by the system.
- **Everything inside the main window.** Dialogs, settings and every other window of the app are modal cards inside the main window, above its dimmed content. Never open a second system window. The only exception is the file dialog of Windows, for choosing files of this computer.
- **Translatable from the start (i18n).** Every text the user sees goes through `@tr`, with translations in `lang/<code>/LC_MESSAGES/inkeeper.po`. No text is written directly into a component or into Rust code. Changing the language takes effect at once, without a restart.
- **Light and dark theme.** Every screen works in both and is checked in both. Colours and sizes belong in `crates/inkeeper/ui/theme.slint`, with a value for each theme. Components use their names, never values of their own.

### Take it from Shive

[Shive](https://github.com/wrozny/Shive) has the same owner, the same stack (Rust and Slint) and already solves all of this. Look there first. Using its code as a model, and copying parts of it, is recommended. Take only what the task needs, and adapt names, texts and icons to Inkeeper.

| For | Look in `crates/shive` of Shive |
| --- | --- |
| Window without system frame, resizing, maximizing | `ui/app.slint`, minimizing in `src/main.rs` |
| Title bar and window buttons | `ui/topbar.slint` |
| Menus and context menus, with keyboard | `ui/menu.slint`, drop-down list in `ui/select.slint` |
| Modal dialogs and confirmations | `ui/dialog.slint`, used for example in `ui/settings.slint` |
| Buttons, fields and other controls | `ui/controls.slint`, messages in `ui/toasts.slint` |
| Light and dark theme, choice of the theme | `ui/theme.slint`, `ui/settings.slint` |
| Languages and translations | `src/language.rs`, `build.rs`, `lang/pl/LC_MESSAGES/shive.po` |
| Lint for colours outside the theme and missing translations | `scripts/check.ps1` in the root of Shive |

The reasons behind these parts are in `DESIGN.md` and `docs/ui.md` of Shive.

## Map

| Place | Content |
| --- | --- |
| `crates/inkeeper-core` | Everything without an interface, because the MCP server will use it too: `connection.rs`, `files.rs` (SFTP), `transfer.rs` (copying), `upload.rs`, `remove.rs`, `extract.rs` (archives on the server), `pack.rs` (making archives, folders that travel as a zip), `arrange.rs` (new, rename, move, copy), `admin.rs` (a script through sudo), `tools.rs` (installing a missing program), `setups/` (services. `website.rs`: sites with Caddy; `machine.rs`: start with the machine, open ports, reachability; Minecraft: `versions.rs` and `curseforge.rs` know what there is, `script.rs` runs on the server, `minecraft.rs` brings them together, `update.rs` puts a newer pack or a newer server in the place of the old one, `backups.rs` makes, restores and deletes copies, `options.rs` changes its memory and properties), `web.rs` (questions to the internet), `secrets.rs` (the key for CurseForge), `edit.rs` (opening and saving, also through sudo, in parts for files of any size), `command.rs`, `terminal.rs`, `host_keys.rs`, `servers.rs` (also what agents may do), `agents.rs` (which agents are there), `grants.rs` (folders in which agents may work), `settings.rs` |
| `crates/inkeeper-mcp` | The MCP server. `tools.rs` has every tool with the permission it needs, `servers.rs` checks it and keeps the connections |
| `crates/inkeeper/ui` | The interface. `state.slint` is the boundary to Rust: `State` flows in, `Actions` flow out |
| `crates/inkeeper/src` | `shell/` decides what the window shows (`editor.rs`, `terminals.rs`, `jobs.rs` for the queue of long work, `drops.rs` for what is dragged and its question, `arrange.rs` for names, moves and missing programs, `clipboard.rs` for copied files, `leaving.rs` for what still runs when the user leaves, `setups.rs` for the services, `backups.rs` for their copies, `machine.rs` for what they need from an administrator and for websites, `access.rs` for what agents may do), `link.rs` runs the connection in the background, `tree.rs` is the model of the file tree, `drag_in.rs` and `drag_out.rs` drag files from and to Windows, `explorer.rs` finds the folder below the pointer, `screen.rs` is the emulation of the terminal, `document.rs` the text of the editor in pieces (read when somebody looks, given back, undo, what has to be saved), `view.rs` its cursor, selection and what is in sight |
| `scripts/install.ps1` | Builds and installs on this computer. `scripts/build.ps1` and `scripts/installer.nsi` make an installer for others |
| `crates/test-server`, `tests/e2e` | A local SSH server with files (names with a special meaning: `crates/test-server/src/files.rs`) and scenarios that drive the real window. `INKEEPER_WEB` puts a server of the test in the place of the internet, in debug builds only |

## Safety

- Of a private key only the path is stored. Neither the key nor its passphrase is ever written to the disk, a log or a message.
- The API key for CurseForge is kept encrypted for the Windows user. It goes only to CurseForge, and on a server only through the input of a program, never into its arguments or a file.
- The terms of Minecraft are accepted by the user alone, anew for each server.
- What runs as administrator is asked for first, and the password for sudo is never stored. Deleting a service takes back its unit of systemd and the ports that Inkeeper has opened for it.
- The key of a server is checked on every connection. Nothing may skip that check.
- Every tool for agents needs a permission, asked anew on every call. Agents never save through sudo and never get to know a passphrase. With access to chosen folders every path goes through `Reach::check` first, which follows links before it compares, and there are no commands.
- Tests use the local test server and their own `INKEEPER_HOME`. Never touch the real `%USERPROFILE%\.inkeeper` or a real server of the owner in a test.

## Checks

```powershell
powershell -ExecutionPolicy Bypass -File scripts\check.ps1               # everything
powershell -ExecutionPolicy Bypass -File scripts\check.ps1 -Part Window  # Lint, Core or Window only
python tests\e2e\run.py window_passphrase                               # selected scenarios
cargo run -p inkeeper                                                   # the app itself
```
