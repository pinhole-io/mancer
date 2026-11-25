# Local protocol

The desktop client and `mancerd` speak newline-delimited JSON-RPC 2.0 on a Unix socket.

There is no TCP listener. Remote and web transports are still open.

## Socket

- Path: `$XDG_RUNTIME_DIR/mancer/mancerd.sock`
- Fallback: `~/.mancer/mancerd.sock`
- Directory mode: `0700`
- Socket mode: `0700`

## Frames

- One JSON object per line.
- A line ends with `\n`. A trailing `\r` is allowed.
- A frame larger than 1 MiB is rejected.
- A bad frame returns a JSON-RPC error when the frame has an id.
- A bad frame with no id becomes a `session/event` error.
- The open session stays as it was.

## Methods

### `session/start`

Params: `{}`

Result:

```json
{ "session_id": "..." }
```

A second start returns error `-32001`. The first session stays open.

### `session/prompt`

Params:

```json
{ "session_id": "...", "text": "..." }
```

Result: `{}`

The result arrives when the turn ends. Events arrive before that result.

### `session/decide`

Params:

```json
{ "session_id": "...", "request_id": "...", "decision": "allow" }
```

`decision` is `allow` or `deny`.

Result: `{}`

One permission is open at a time. A decide with no open permission returns error `-32003`.

### `session/threads`

Params:

```json
{ "session_id": "..." }
```

Result:

```json
{ "threads": [ { "id": "...", "agent": "harn", "preview": "New thread", "updated_at": "..." } ] }
```

`preview` is the first prompt. An empty conversation uses `New thread`. `updated_at` is UTC, `YYYY-MM-DDTHH:MM:SS.mmmZ`. `agent` is the agent that owns the thread. The list merges every running agent. Two agents can use the same thread id.

### `session/open`

Params:

```json
{ "session_id": "...", "agent": "harn", "thread_id": "..." }
```

Omit `thread_id` to create a thread. Omit `agent` to use the only running agent. When several agents are running, the omitted agent is the first running agent.

Result:

```json
{
  "id": "...",
  "agent": "harn",
  "preview": "New thread",
  "updated_at": "...",
  "model": "...",
  "thinking": "none",
  "levels": ["none", "low", "medium", "high"],
  "models": ["..."],
  "folder": "/home/user/work",
  "lines": [ { "role": "user", "text": "..." } ]
}
```

`role` is `user`, `assistant`, `thinking`, or `tool`. `thinking` is the model reasoning. `tool` is one tool call, result, or block. `models` lists the models the agent offers. `folder` is the thread directory. The lines are the visible transcript, newest last. A long transcript keeps the newest lines. Older lines stay in Harn.

A thread switch is rejected while a turn or a permission is open. The error is `-32004`.

### `session/delete`

Params:

```json
{ "session_id": "...", "agent": "harn", "thread_id": "..." }
```

Omit `agent` with the same rule as `session/open`.

Result:

```json
{ "opened": null }
```

`opened` is the next thread when the deleted thread was on screen. It uses the same fields as `session/open`. A delete is rejected while a turn or a permission is open.

### `session/models`

Params:

```json
{ "session_id": "..." }
```

Result:

```json
{ "current": "...", "thinking": "none", "models": ["..."], "levels": ["none", "low"] }
```

`models` leaves out embedding models. `levels` is the reasoning list for the current model. A catalog failure returns a short error. The current model stays.

### `session/model`

Params:

```json
{ "session_id": "...", "model": "..." }
```

Result:

```json
{ "levels": ["none", "low"] }
```

This sets the model on the active thread. It does not write a Mancer config key. `levels` is the reasoning list for the new model. A change is rejected while a turn or a permission is open.

### `session/thinking`

Params:

```json
{ "session_id": "...", "level": "low" }
```

Result: `{}`

This sets the reasoning level on the active thread. A level the model does not accept is rejected. A change is rejected while a turn or a permission is open.

### `session/paths`

Params:

```json
{ "session_id": "...", "query": "src" }
```

`query` may be empty.

Result:

```json
{ "paths": ["src/main.rs"] }
```

The list has at most 20 workspace paths. The window inserts `@` plus the path.

### `service/list`

Params:

```json
{ "session_id": "..." }
```

Result:

```json
{ "services": [ { "id": "local/api", "name": "api", "state": "running", "port": 41000, "on_crash": "report" } ] }
```

`state` is `stopped`, `starting`, `running`, `unhealthy`, `backing_off`, or `failed`. `on_crash` is `report` or `investigate`. `investigate` is recorded only. It does not start an agent. This call does not wait for a turn.

### `service/logs`

Params:

```json
{ "session_id": "...", "service_id": "local/api" }
```

Result:

```json
{ "text": "..." }
```

`text` is the tail of the process output. It does not include environment values.

### `service/start`

Params:

```json
{ "session_id": "...", "name": "api", "project": "/work/acme", "run": "cargo run --bin api" }
```

Result: one service object, the same fields as a list row.

This starts an ephemeral service for the session. The result arrives when the process is spawned. It does not wait until the process is healthy. A second copy of the same name gets another port.

### `service/stop`

Params:

```json
{ "session_id": "...", "service_id": "local/api" }
```

Result: `{}`

### `service/restart`

Params:

```json
{ "session_id": "...", "service_id": "local/api" }
```

Result: `{}`

### `service/persist`

Params:

```json
{ "session_id": "...", "service_id": "local/api" }
```

Result: `{}`

This writes `automations/agent/<name>.lua` in the config directory and reloads it. The file mode is `0600`. A missing config directory is an error.

### `review/list`

Params:

```json
{ "session_id": "..." }
```

Result:

```json
{ "reviews": [ { "id": "abc", "branch": "mancer/abc", "path": "/work/acme/.mancer/worktrees/abc", "base_ref": "abc123" } ] }
```

The list is the daemon's task worktrees for the project directory. It does not include another agent's trees. If the project directory is not the git root, the call returns an error. This call does not wait for a turn.

### `review/diff`

Params:

```json
{ "session_id": "...", "id": "abc" }
```

Result:

```json
{ "diff": "..." }
```

`diff` is capped. The base is the recorded base, then `HEAD`.

### `review/accept`

Params:

```json
{ "session_id": "...", "id": "abc" }
```

Result: `{}`

This merges `mancer/<id>` into the current branch, then removes the worktree and the branch. The merge is allowed on `main` and `master`. There is no push.

### `review/toss`

Params:

```json
{ "session_id": "...", "id": "abc" }
```

Result: `{}`

This removes the worktree and the branch. An unmerged branch is refused.

### `config/get`

Params:

```json
{ "session_id": "...", "section": "agents" }
```

Result:

```json
{
  "section": "agents",
  "from_cli": false,
  "agents": [
    { "name": "harn", "argv": ["harn", "acp"], "state": "running", "error": "" }
  ]
}
```

`section` is `agents`. An unknown section is an error. `from_cli` is true when `--agent` replaced the list. `state` is `running` or `failed`. `error` is empty when the process started.

### `config/set`

Params:

```json
{
  "session_id": "...",
  "section": "agents",
  "agents": [ { "name": "harn", "argv": ["harn", "acp"] } ]
}
```

Result: the same object as `config/get`, after the daemon applies the list.

The daemon writes `agents.lua`. It starts a new name, stops a removed name, and restarts a name whose arguments changed. `from_cli` true refuses the write. A turn or a permission blocks the call.

A name is 1–32 characters from `a-z`, `0-9`, and `-`. The list holds 1–16 agents. `argv` holds 1–32 strings. Each string is at most 256 bytes and has no NUL or newline. The daemon starts that program with that argument vector. It does not use a shell.

### `job/list`

Params: `{ "session_id": "..." }`

Result: `{ "jobs": [ ... ], "runs": [ ... ] }`

A job has `id`, `name`, `when`, `next`, `last_result`, `paused`, `owner`, `created_by`, `session`, `kind`, `catch_up`, `overlap`, `rate`, `prompt`, `project`, and `managed`. `kind` is `schedule` or `event`. A run has `name`, `at`, `message`, `response`, `thread`, and `done`.

### `job/run`, `job/pause`, `job/resume`, `job/remove`

Params: `{ "session_id": "...", "id": "..." }`

Result: the same object as `job/list`.

### `job/save`

Params:

```json
{
  "session_id": "...",
  "name": "watch",
  "when": "daily 08:00",
  "catch_up": "skip",
  "overlap": "skip",
  "rate": "15m",
  "prompt": "...",
  "project": "/home/user/work",
  "previous": ""
}
```

`catch_up` is `skip`, `once`, or `all`. `overlap` is `skip`, `queue`, or `parallel`. `previous` renames a managed job. Result: the same object as `job/list`.

### `fs/list`

Params:

```json
{ "session_id": "...", "path": "src" }
```

`path` is relative to the active thread folder. An empty path lists that folder.

Result:

```json
{
  "root": "/home/user/work",
  "path": "src",
  "entries": [ { "name": "main.rs", "path": "src/main.rs", "kind": "file", "size": 12 } ]
}
```

`kind` is `dir` or `file`. The list holds at most 2,000 entries. A path with `..`, an absolute path, or a symlink that leaves the folder is an error.

### `fs/read`

Params:

```json
{ "session_id": "...", "path": "src/main.rs" }
```

Result:

```json
{ "path": "src/main.rs", "text": "...", "version": "1710000000:0:12" }
```

`text` is UTF-8 and at most 512 KiB. A binary file is an error. `version` is the modification time and the byte length.

### `fs/write`

Params:

```json
{
  "session_id": "...",
  "path": "src/main.rs",
  "text": "...",
  "expected_version": "1710000000:0:12"
}
```

`expected_version` may be omitted. When it is set and the file changed, the call returns an error and the file stays as it was.

Result:

```json
{ "path": "src/main.rs", "version": "1710000001:0:14" }
```

The write is atomic. The file stays inside the active thread folder.

### `terminal/open`

Params:

```json
{ "session_id": "...", "cols": 80, "rows": 24 }
```

`cols` is 2–500. `rows` is 2–200. A session holds at most 4 terminals.

Result:

```json
{ "terminal_id": "t1", "cwd": "/home/user/work" }
```

The shell starts in the active thread folder. Output arrives as `terminal_output` events.

### `terminal/write`

Params:

```json
{ "session_id": "...", "terminal_id": "t1", "data": "bHM=" }
```

`data` is base64. The decoded bytes are at most 64 KiB.

Result: `{}`

### `terminal/resize`

Params:

```json
{ "session_id": "...", "terminal_id": "t1", "cols": 100, "rows": 30 }
```

Result: `{}`

### `terminal/close`

Params:

```json
{ "session_id": "...", "terminal_id": "t1" }
```

Result: `{}`

This stops the shell. A later `terminal_exit` event may also arrive.

## Events

Method: `session/event`

The params object has a `type` field.

| `type` | Fields |
| --- | --- |
| `assistant` | `text` |
| `thinking` | `text` |
| `tool` | `id`, `text`, `input`, `output` |
| `permission_requested` | `request` (`id`, `kind`, `title`, optional `command`, optional `path`) |
| `memory` | `marker` (`injected` or `saved`), `text` |
| `turn_ended` | none |
| `error` | `message` |
| `service` | `id`, `name`, `state`, `on_crash` |
| `job` | `id` |
| `review` | `id` |
| `terminal_output` | `terminal_id`, `data` (base64 bytes) |
| `terminal_exit` | `terminal_id`, `code` |

`kind` is `read`, `edit`, `execute`, or `fetch`.

## Errors

| Code | Meaning |
| --- | --- |
| `-32700` | The frame is not JSON |
| `-32600` | The frame is not a request |
| `-32601` | The method is unknown |
| `-32602` | The params are invalid |
| `-32001` | A session is already open |
| `-32002` | The session id does not match |
| `-32003` | No permission is waiting |
| `-32004` | A turn is already running, or the turn failed |
| `-32005` | The daemon hit an internal failure |
