# Inkeeper

Minimalistic app for controlling your servers via SSH. Native Rust with [Slint](https://slint.dev), no browser inside.

**Status:** a skeleton. The app opens an empty window; there are no SSH features yet.

## Run

You need [Rust](https://rustup.rs), on Windows with the MSVC build tools.

```powershell
cargo run
```

`cargo build --release` creates `target\release\inkeeper.exe`.

## Where things are

| Place | Content |
| --- | --- |
| `src/main.rs` | Start of the app |
| `ui/app.slint` | The window |
| `ui/theme.slint` | Colours and sizes, for the light and the dark theme |
| `build.rs` | Compiles the interface |
| `.claude/skills` | Skills for coding agents |

Coding agents start with [`AGENTS.md`](AGENTS.md).

## License

Inkeeper is released under the [MIT license](LICENSE).

[![Made with Slint](https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-light.svg)](https://slint.dev)

The interface uses [Slint](https://slint.dev) under its royalty-free license.
