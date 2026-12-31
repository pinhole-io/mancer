# Mancer

Mancer is a chief of staff for one developer. This tree is the first slice: a closed daemon, Harn's turn loop, Lua rules, and a GPL desktop client.

The client links `mancer-protocol`, MIT `skald`, and MIT `superglue`. It does not link the daemon.

Writing: [A GPL editor and a closed daemon cannot share a crate](https://blog.nyoung.dev/posts/a-gpl-editor-and-a-closed-daemon-cannot-share-a-crate/)

## Licenses

| Path | License |
| --- | --- |
| `crates/mancer-protocol` | MIT (`LICENSE-PROTOCOL`) |
| `crates/mancer-ui` | GPL-3.0-only (`LICENSE-CLIENT`) |
| `crates/mancer-acp`, `crates/mancer-stub-agent`, `crates/mancer-lua`, `crates/mancer-daemon`, `crates/mancer-mcp`, `crates/mancer-schedule`, `crates/mancer-services` | Proprietary (`LICENSE-DAEMON`) |

## Requirements

- Rust 1.100.1 (`rust-toolchain.toml` pins the channel)
- Sibling `../skald` and `../superglue` checkouts
- `libasound2-dev` on Linux for microphone capture
- `sccache` on `PATH`
- `mold` on Linux
- Linux with a Unix socket
- A display, when you open the window

`third_party/xattr` is a patched `xattr` 0.2.3. Current `libc` has no `ENOATTR` on Linux. The patch uses `ENODATA` there.

## Install

From this directory, run `just install`.

`just install` builds the release binaries and copies them to `~/.local/bin`.
The copies are `harn`, `mancerd`, `mancer-mcp`, and `mancer`.
It enables the user service `mancerd.service`.
Login starts `mancerd` in the background.
It also installs the desktop file `Mancer`.
The icon is `packaging/assets/mancer.png`. The installed icon name is `mancer`.
Login opens that window.
The autostart file is `~/.config/autostart/mancer.desktop`.
Remove that file to keep the daemon and skip the window.

`mancer` also starts a tray icon. Waybar shows that icon.
Right-click the icon to see threads that are working.
Left-click the icon to open the window.
A second start raises that window.
It does not open another window.
Login starts the icon from `~/.config/autostart/mancer-tray.desktop`.
`mancer --tray` starts the icon without the window.
The window posts a desktop notification when a thread needs you, finishes, or fails, and that thread is not focused.
An `ask_user` question waits on a card until you answer or cancel.
A select question shows one row for each choice.
A finished `ask_user` card shows the question, each option, and the selected answer.
The tray posts the same notices after the window closes.

A first launch with no model key opens setup before the desk.
The steps are the key, appearance, agents, features, and voice.
The daemon stores the key in `~/.mancer/credentials`.
The file mode is `0600`. An environment variable wins over the file.
Finish or skip opens the desk and does not show setup again.
Settings has a Setup row that opens the flow again.

The service sets `MANCER_CONFIG` to `~/.mancer/config`.
The service working directory is the home directory.
The service does not start `kevind`.

## Start the daemon and the window

From this directory, run `just`.

When the socket already accepts a connection, `just` opens the window.
It does not stop that daemon.

When the socket is down, `just` builds the daemon, starts `mancerd`, waits for the socket, then opens the window.
The window exit stops that daemon.
The daemon log is `mancerd.log` in the socket directory.

`MANCER_CONFIG` selects the config directory. `just` uses `~/.mancer/config` when that variable is unset.
`just daemon` uses `examples/config` when that variable is unset.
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
2. Run `mancer`, or `cargo run -p mancer-ui --bin mancer`.

`MANCER_SOCKET` selects a socket path. The default path is the daemon socket.

The window shows the transcript, a composer, a microphone button for voice input, and Allow / Deny when a permission is waiting.

Click the microphone button to record on the configured input device (or system default, chosen under Settings -> Voice or in setup) and click again to stop. The window transcribes the in-memory WAV clip through `superglue` (using `SUPERGLUE_GATEWAY_URL` and `SUPERGLUE_GATEWAY_KEY`, `OPENAI_API_KEY`, `GROQ_API_KEY`, `XAI_API_KEY`, or `~/.mancer/credentials`) and inserts the text into the composer without sending.

## Chief ideas and background runs

The Chief exposes ideas tools through `harn`'s shared `ideas` adapters:

| Tool | Parameters | Purpose |
| --- | --- | --- |
| `ideas_start` | `topic` (optional string), `background` (optional boolean) | Start an ideas run; omit `topic` with `background = true` to select a saved or proposed topic |
| `ideas_read` | `run_id` (optional UUID), `limit` (optional 1–50, default 10) | Inspect one run, including idea rows (`id`, claim, mechanism, status, sources, `parent_idea_id`) and expansion summaries, or list recent runs |
| `ideas_expand` | `idea_id` (required UUID), `generate_followups` (optional boolean, default `false`) | Expand research on one stored idea and save the cited report; optionally start a follow-on ideas run |
| `ideas_followups` | `idea_id` (required UUID) | Start a background ideas run that generates refinements and next mechanisms from any stored idea |
| `ideas_outcome` | `idea_id` (required UUID), `outcome` (`confirmed`, `dismissed`, `tested_ok`, `tested_failed`), `note` (optional string) | Record outcome feedback on one idea |
| `ideas_topics_list` | none | List saved idea topics ordered oldest `updated_at` first |
| `ideas_topics_save` | `topic` (required string, 1–300 chars), `active` (optional boolean, default `true`) | Save an active topic or archive an existing one |

- Saved topics persist in Porque as active goals with `goal_type = "idea_topic"`.
- `ideas_start` with `background = true` picks the longest-waiting saved topic, or proposes one from recent and contested memories when none are saved.
- `examples/config/automations/weekly-ideas.lua` schedules a weekly Chief run (`0 9 * * 1`) and starts paused by default until you resume it.
- Scheduled background runs stop unless `config.lua` has an explicit `schedule` allow rule for `chief.ideas.start`:

```lua
mancer.permissions.for_source("schedule", {
  rules = {
    { kind = "execute", command = "^chief%.ideas%.start$", decide = "allow" },
  },
})
```

## Checks

```bash
cargo fmt
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
bash scripts/check-max-lines.sh
```

## Docs

- `docs/design.md` is the product brief.
- `docs/protocol.md` is the local socket protocol.
