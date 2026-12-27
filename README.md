# Inkeeper

Minimalistic app for controlling your servers via SSH. Native Rust with [Slint](https://slint.dev), no browser inside.

**Status:** early. The app connects to your servers, keeps the connection and switches between them. Files, editor, terminal and MCP follow.

- **Your keys stay where they are.** Inkeeper stores only the path of a private key, and never its passphrase.
- **It knows your servers.** The first connection shows the fingerprint of the server. If another one answers later, Inkeeper stops and warns you.
- **It reconnects by itself**, at the start and after the network was gone.

Settings and servers are in `%USERPROFILE%\.inkeeper`.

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
| `crates/inkeeper` | The window: interface (`ui/*.slint`), logic (`src/shell.rs`), translations (`lang`) |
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
