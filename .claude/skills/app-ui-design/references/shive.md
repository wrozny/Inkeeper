# Shive: the worked example, and how to work on it

Shive is a small task board for one person and their agents: Windows desktop, Rust with Slint, no web view. The person sets the direction and checks results, agents do the tasks.

This is a snapshot of `main` at commit `7040528` (December 2026). In the repository the living documents win: `AGENTS.md` (goals, delivery, tests), `DESIGN.md` (rules of behaviour), `docs/ui.md` (the interface as it is), `openspec/specs/desktop-app/spec.md` (contract). Read `DESIGN.md` and `docs/ui.md` before any change of the interface.

## How the layout follows from its purpose

![The large view of a task](images/large-view-light.png)
![Start screen](images/start-light.png)

The window frame, the menus and the settings, all drawn by Shive itself, are shown in [own-parts.md](own-parts.md).

| Region | Answers | Contains |
| --- | --- | --- |
| Top bar, 52 px | Where am I, what do I see | Logo, project menu, areas with the number of open tasks, search, window buttons |
| Board, stretches | What is going on | *To do*, *In progress*, *To review*, *Done*; *New task* above the first |
| Panel, 380 px | What is this about | The selected task, or the project when nothing is selected |
| Lower right corner | What ends my work here, what just happened | *Hand over to agent*, toasts above it |
| Start screen | What do I do first | *Open project…*, *Copy agent command*, recent projects, settings |

Order in the panel of a task: area, number, large view, delete, close – title – *Accept* and *Send back* – priority and marks – questions – outcome, worktree, files – description – notes. When an agent asks something, its notes move above the questions, because the proposal has to be read first, and *Accept* and *Send back* disappear, because the answer is the decision.

The order of the goals of Shive decides between two good solutions: the owner steers and verifies; handing over context; few tokens; little memory; simple before powerful; pleasant to look at.

## Where things are

All in `crates/shive/ui`:

| File | Content |
| --- | --- |
| `theme.slint` | `Theme`: every colour, size and duration. `Focus`: ends edits |
| `controls.slint` | `Pressable` (base of everything clickable), `TextButton` (`main`, `danger`), `IconButton`, `Check`, `InfoButton`, `Field`, `Prose`, `Label`, `Muted`, `Heading`, `Section`, `Icon`, `Dot` |
| `select.slint` | `Select`: one of several options |
| `menu.slint` | `Menu`, `MenuItem`, `AreaItem`, `MenuHeading`, `MenuSeparator` |
| `dialog.slint` | `Dialog` (title and content), `DialogBase` (own head), `ConfirmDialog` |
| `toasts.slint` | Title, text and button of every message |
| `task.slint` | The parts of a task, shared by `panel.slint` and `task-dialog.slint` |
| `board.slint`, `notes.slint` | Columns, cards and notes, each with its dragging |
| `topbar.slint`, `start.slint`, `settings.slint`, `projects.slint`, `archive.slint` | The screens and dialogs of these names |
| `state.slint` | Boundary to Rust: `State` flows in, `Actions` flow out |
| `app.slint` | The window, puts all of it together |

In `crates/shive/src`, `board.rs` holds the shown state and `worker.rs` does all storage work on its own thread.

## Recipes

- **A new control for a task:** write the part in `task.slint`, then place it in `panel.slint` *and* `task-dialog.slint`.
- **A new setting:** first the reason why Shive cannot decide by itself. Then a `Setting` row with a `Select` or `Check` in `settings.slint`. It applies at once.
- **A new row in a menu:** `MenuItem` with the next `index`, and raise `rows`, otherwise the arrow keys do not reach it. Rarely used rows go below a `MenuSeparator`.
- **A new dialog:** build it on `Dialog`. If a menu opens it, add a value to `DialogKind`: the menu has to be gone before the dialog opens, because it gives the focus back when it closes.
- **A new message:** a value in `ToastKind`, then its title, text and button in `toasts.slint`. Every error is a toast, never a text beside the element.
- **A new mark on a card:** an icon in `CardBody` with `accessible-role: image` and an `accessible-label`. Only if the column does not already say it.
- **A new colour or size:** in `theme.slint`, for both themes. Literals elsewhere fail the lint.
- **Any text:** through `@tr`, with an entry in every `lang/<code>/LC_MESSAGES/shive.po`. A missing one fails the lint as well.
- **Aligning borderless controls:** `padding-left: -8px` on the row, so that the dot or box stands on the left edge of the texts. `Field` does this by itself with `plain`.
- **Lists:** 14 px on the right for the scroll bar, so that nothing changes its width.

## Before the pull request

1. A new, removed or changed feature and every bug fix needs a proposal in `openspec/changes/` before the code. Corrections of texts and refactoring do not.
2. Update `docs/ui.md` in the same pull request, and `DESIGN.md` if a rule changes. Deviating from a rule is a decision of the owner.
3. Look at the window: `Window.screenshot(path)` in `tests/e2e/harness.py`, in light and dark.
4. Prove the behaviour with a scenario in `tests/e2e/cases_window.py`: `python tests\e2e\run.py <name>`. There are no unit tests.
5. `powershell -ExecutionPolicy Bypass -File scripts\check.ps1` once before the pull request, `-Part Lint` in between.

Tests never touch the real board of the owner; every scenario has its own `SHIVE_HOME`.
