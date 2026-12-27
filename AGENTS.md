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
- **Everything inside the main window.** Dialogs, settings and every other window of the app are modal cards inside the main window, above its dimmed content. Never open a second system window.
- **Translatable from the start (i18n).** Every text the user sees goes through `@tr`, with translations in `lang/<code>/LC_MESSAGES/inkeeper.po`. No text is written directly into a component or into Rust code. Changing the language takes effect at once, without a restart.
- **Light and dark theme.** Every screen works in both and is checked in both. Colours and sizes belong in `ui/theme.slint`, with a value for each theme. Components use their names, never values of their own.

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

## Checks

```powershell
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo run
```
