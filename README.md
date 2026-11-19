# Mancer

Mancer is a chief of staff for one developer. This tree is the first slice: a closed daemon, Harn's turn loop, Lua rules, and a GPL desktop client.

The client links `mancer-protocol` only. It does not link the daemon.

## Licenses

| Path | License |
| --- | --- |
| `crates/mancer-protocol` | MIT (`LICENSE-PROTOCOL`) |
| `crates/mancer-ui` | GPL-3.0-only (`LICENSE-CLIENT`) |
| `crates/mancer-acp`, `crates/mancer-stub-agent`, `crates/mancer-lua`, `crates/mancer-daemon`, `crates/mancer-mcp`, `crates/mancer-schedule`, `crates/mancer-services` | Proprietary (`LICENSE-DAEMON`) |

## Requirements

- Rust 1.94 (`rust-toolchain.toml` pins the channel)
- Linux with a Unix socket
- A display, when you open the window

`third_party/xattr` is a patched `xattr` 0.2.3. Current `libc` has no `ENOATTR` on Linux. The patch uses `ENODATA` there.

## Start the daemon and the window

From this directory, run `just`.

`just` builds the daemon, starts `mancerd`, waits for the socket, then opens the window. The window exit stops the daemon. The daemon log is `mancerd.log` in the socket directory.

`MANCER_CONFIG` selects the config directory. The default is `examples/config`.
`MANCER_SOCKET` selects the socket path.

## Start the daemon

1. From this directory, run:

```bash
cargo run -p mancer-daemon -- --config examples/config
```

2. The process listens on `$XDG_RUNTIME_DIR/mancer/mancerd.sock`.
   When `XDG_RUNTIME_DIR` is empty, the socket is `~/.mancer/mancerd.sock`.
3. The directory mode is `0700`.

An empty agent list runs Harn's turn loop inside `mancerd`. Porque stores the memory for that session. Harn's own config selects the model.

`agents.lua` lists named agents. Each row is one program and its arguments. The sample rows are `harn` with `harn acp`, Claude Code with `claude-agent-acp`, and Cursor with `agent acp`. Settings can add those agents and Codex (`codex-acp`). A missing Claude or Codex adapter is installed with npm. Cursor uses the Cursor CLI. Run `agent login` before the first Cursor prompt. The page does not store API keys.

`--agent` replaces that list for one process. Settings shows the list and refuses a save until you start `mancerd` without `--agent`.

The stub agent is the program for the socket tests:

```bash
cargo build -p mancer-stub-agent
export PATH="$PWD/target/debug:$PATH"
```

## Start the window

1. Start the daemon.
2. Run `cargo run -p mancer-ui`.

`MANCER_SOCKET` selects a socket path. The default path is the daemon socket.

The window shows the transcript, a composer, and Allow / Deny when a permission is waiting.

## Checks

```bash
cargo fmt
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

## Docs

- `docs/design.md` is the product brief.
- `docs/protocol.md` is the local socket protocol.
