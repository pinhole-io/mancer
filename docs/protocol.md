# Local protocol

The desktop client and `mancerd` use newline-delimited JSON-RPC 2.0 on a local Unix socket.

`mancerd` does not open a TCP listener.

## Socket

- Primary path: `$XDG_RUNTIME_DIR/mancer/mancerd.sock`
- Fallback path: `~/.mancer/mancerd.sock`
- Directory mode: `0700`
- Socket mode: `0700`

## Frames

- Each line holds one JSON object.
- Each line ends with `\n`, with an optional `\r` before `\n`.
- `mancerd` rejects a frame that is larger than 1 MiB.
- `mancerd` returns a JSON-RPC error when a bad frame has an `id`.
- `mancerd` sends a `session/event` error when a bad frame has no `id`.

## Source types

A `BotId` has 1 to 32 characters from `a-z`, `0-9`, and `-`.
`mancerd` rejects the reserved bot ids `owner`, `chief`, and `mine`.

### `TurnSource`

`TurnSource` identifies an open thread on an agent, a bot, or the chief.

```json
{ "kind": "agent", "agent": "harn", "thread_id": "t-1" }
```

```json
{ "kind": "bot", "bot_id": "qa-bot", "thread_id": "t-2" }
```

```json
{ "kind": "chief", "thread_id": "main" }
```

### `OpenTarget`

`OpenTarget` selects an existing thread or asks `mancerd` to create a new thread.
Omit `thread_id` to create a new thread. Omit `agent` on `"kind": "agent"` to use the default running agent.

### `RequestSource`

`RequestSource` identifies the caller that asked for an approval.
It uses the three `TurnSource` variants plus `{ "kind": "mcp", "caller": "..." }`.

## Session methods

### `session/start`

Params: `{}`

Result:

```json
{ "session_id": "...", "project": "/home/user/work" }
```

Multiple clients can connect at the same time. Each client receives its own `session_id` and the default `project` path.

### `session/open`

Params:

```json
{
  "session_id": "...",
  "target": { "kind": "agent", "agent": "harn", "thread_id": "t-1" },
  "folder": "/home/user/work"
}
```

`folder` is optional. When present, `folder` must be an absolute host path.

`workspace` is optional. A missing object uses the `mancer.worktrees` default. The default mode is `folder`.

```json
{
  "mode": "branch",
  "base": "main",
  "start_from_origin": false,
  "branch": "",
  "repos": ["api", "web"],
  "prompt": "Add the export"
}
```

- `mode` is `folder`, `branch`, `checkout`, or `attach`.
- `base` is the branch a `branch` mode tree starts from. Empty uses `HEAD`.
- `start_from_origin` fetches that one remote branch, then the new branch starts there.
- `branch` is required for `checkout` and `attach`.
- `repos` lists relative repo keys from `git/repos`. Empty means the root only when the project has one repo. Eight or fewer repos are selected by default. More than eight start with none selected.
- `prompt` is the first message. Mode `branch` uses it to name `mancer/<slug>` before the agent starts. An empty prompt waits for the first `session/prompt`.

Result:

```json
{
  "target": { "kind": "agent", "agent": "harn", "thread_id": "t-1" },
  "folder": "/home/user/work",
  "title": "New thread",
  "updated_at": "2026-11-26T12:00:00.000Z",
  "model": "...",
  "thinking": "none",
  "levels": ["none", "low", "medium", "high"],
  "models": ["..."],
  "lines": [ { "role": "user", "text": "..." } ],
  "commands": [
    { "name": "compact", "description": "Summarize this conversation", "hint": "" }
  ]
}
```

`role` is `user`, `assistant`, `thinking`, or `tool`. `folder` is `null` when the target has no host directory.

`records` is the tail of the thread log. `log_seq` is the highest seq. Both are absent when the log is empty. A record kind is `user`, `assistant`, `thinking`, `tool`, `files`, `comment`, or `checkpoint`. A tool record may include `changes`. Each item has `path` and `diff`. An old record has no `changes` field.

`commands` lists the slash commands the ACP agent advertised. Each command has `name`, `description`, and an optional `hint`. A missing `commands` field is an empty list. The chief, a bot, and an embedded Harn session send an empty list.

`plan` is the latest plan for the thread. Each item has `content`, `priority` (`high`, `medium`, or `low`), and `status` (`pending`, `in_progress`, or `completed`). A missing `plan` field is an empty list. The list holds at most 200 items. Each `content` value holds at most 500 characters.

`plan_title` and `plan_body` are the plan document. `plan_body` is markdown. A missing field is empty. The body holds at most 24,000 characters. The title holds at most 200 characters.

`usage` is the latest context window usage for the thread (`{ "used": 68000, "size": 200000 }`). Optional `prompt` and `cached` are the last-call prompt tokens and cached prompt tokens. Those fields are absent when the agent did not report them. The `usage` object is absent when the agent has not reported usage.

### `session/threads`

Params:

```json
{ "session_id": "..." }
```

Result:

```json
{
  "threads": [
    {
      "target": { "kind": "agent", "agent": "harn", "thread_id": "t-1" },
      "title": "New thread",
      "updated_at": "2026-11-26T12:00:00.000Z",
      "folder": "/home/user/work"
    }
  ]
}
```

The list merges threads from running agents, bots, and the chief.

`busy` is true when that thread has a turn in progress. A missing `busy` field means the thread is idle.

### `session/delete`

Params:

```json
{
  "session_id": "...",
  "target": { "kind": "agent", "agent": "harn", "thread_id": "t-1" }
}
```

Result:

```json
{ "opened": null }
```

`opened` holds the replacement `OpenedThread` when one is opened, or `null`.

### `session/clear`

Params:

```json
{
  "session_id": "...",
  "target": { "kind": "chief", "thread_id": "main" }
}
```

Result: one `OpenedThread` for the same chat, with `lines` empty.

The call drops the saved transcript for that target. A running turn is rejected. An agent clear can open a new thread id in the same folder. The result uses that id.

## Thread log

The log is one JSONL file per agent thread. A record stores `seq`, `actor`, and `kind`. A file record stores paths and a commit id. It does not store file bodies.

A new agent thread on a git root runs in `.mancer/worktrees/<id>`. Checkpoint commits go to `refs/mancer/log/<id>`. They are not on branch `mancer/<id>`.

### `thread/log`

Params:

```json
{
  "session_id": "...",
  "target": { "kind": "agent", "agent": "harn", "thread_id": "t-1" },
  "after": 0,
  "limit": 200
}
```

`after` and `limit` are optional. `limit` is at most 200.

Result:

```json
{ "records": [], "head": 0 }
```

The call returns records with `seq` greater than `after`.

### `thread/rewind`

Params:

```json
{
  "session_id": "...",
  "target": { "kind": "agent", "agent": "harn", "thread_id": "t-1" },
  "seq": 4
}
```

Result:

```json
{ "seq": 4, "commit": "abc123" }
```

**Warning:** This call restores the worktree to the latest checkpoint at or before `seq` and drops later log records.

The call is rejected while that thread has a running turn. The folder must be that thread's worktree.

### `thread/comment`

Params:

```json
{
  "session_id": "...",
  "target": { "kind": "agent", "agent": "harn", "thread_id": "t-1" },
  "parent": 4,
  "text": "look here"
}
```

`parent` is optional. Zero means the comment has no parent.

Result: one `comment` record.

The call does not move the worktree or `HEAD`.

### `thread/mount`

Params:

```json
{
  "session_id": "...",
  "target": { "kind": "agent", "agent": "harn", "thread_id": "t-1" }
}
```

Result:

```json
{ "folder": "/work/acme/.mancer/worktrees/abc", "review_id": "abc" }
```

The call puts an archived worktree back on disk and restores its log file.

### `session/models`

Params:

```json
{
  "session_id": "...",
  "target": { "kind": "agent", "agent": "harn", "thread_id": "t-1" }
}
```

Result:

```json
{ "current": "...", "thinking": "none", "models": ["..."], "levels": ["none", "low"] }
```

### `session/model`

Params:

```json
{
  "session_id": "...",
  "target": { "kind": "agent", "agent": "harn", "thread_id": "t-1" },
  "model": "..."
}
```

Result:

```json
{ "current": "...", "thinking": "none", "models": ["..."], "levels": ["none", "low"] }
```

This call sets the model on `target`.

### `session/thinking`

Params:

```json
{
  "session_id": "...",
  "target": { "kind": "agent", "agent": "harn", "thread_id": "t-1" },
  "level": "low"
}
```

Result: `{}`

This call sets the reasoning level on `target`.

### `session/prompt`

Params:

```json
{
  "session_id": "...",
  "target": { "kind": "agent", "agent": "harn", "thread_id": "t-1" },
  "text": "..."
}
```

Result: `{}`

Streamed updates arrive as `session/event` frames before the `session/prompt` result.

### `session/cancel`

Params:

```json
{
  "session_id": "...",
  "target": { "kind": "agent", "agent": "harn", "thread_id": "t-1" }
}
```

Result: `{}`

This call cancels an active turn on `target`.

### `session/paths`

Params:

```json
{ "session_id": "...", "folder": "/home/user/work", "query": "src" }
```

`folder` must be an absolute host path. `query` may be empty.

Result:

```json
{ "paths": ["src/main.rs"] }
```

The list holds at most 20 relative workspace paths.

## Approval methods

### `approval/list`

Params:

```json
{ "session_id": "..." }
```

Result:

```json
{
  "approvals": [
    {
      "id": "req-1",
      "source": { "kind": "agent", "agent": "harn", "thread_id": "t-1" },
      "kind": "execute",
      "title": "Run cargo test",
      "command": "cargo test",
      "project": "/home/user/work",
      "input": "cargo test",
      "expires_unix": 1700000030,
      "requires_human": false
    }
  ]
}
```

`kind` is `read`, `edit`, `execute`, or `fetch`. Optional fields on an approval are `command`, `path`, `project`, `resource`, and `expires_unix`.

### `session/decide`

Params:

```json
{ "session_id": "...", "request_id": "req-1", "decision": "allow_always" }
```

`decision` is `allow`, `allow_always`, or `deny`.

Result: `{}`

If `request_id` is not waiting, `mancerd` returns error `-32003`.

## Question methods

An `ask_user` question waits until the client answers or cancels.
A text question has an empty `choices` list.
A boolean or select question lists two or more `choices`.

### `question/list`

Params:

```json
{ "session_id": "..." }
```

Result:

```json
{
  "questions": [
    {
      "id": "q-1",
      "source": { "kind": "agent", "agent": "harn", "thread_id": "t-1" },
      "prompt": "What is your favorite color?"
    },
    {
      "id": "q-2",
      "source": { "kind": "agent", "agent": "harn", "thread_id": "t-1" },
      "prompt": "Which plan action adds a task?",
      "choices": [
        { "value": "add_task", "label": "Create a new task in the plan" },
        { "value": "update", "label": "Overwrite the whole plan" }
      ]
    }
  ]
}
```

`prompt` is at most 16 KiB.
A choice `value` is at most 256 bytes. A choice `label` is at most 4 KiB.

### `session/answer`

Params for a text reply:

```json
{ "session_id": "...", "request_id": "q-1", "text": "blue" }
```

`text` must be non-empty, at most 16 KiB, and free of NUL and control characters.
For a choice question, `text` must match one choice `value`.

Params to cancel:

```json
{ "session_id": "...", "request_id": "q-1", "cancel": true }
```

Result: `{}`

If `request_id` is not waiting, `mancerd` returns error `-32003`.

## Bot methods

### `bot/list`

Params:

```json
{ "session_id": "..." }
```

Result:

```json
{
  "bots": [
    {
      "config": {
        "id": "qa-bot",
        "name": "QA Bot",
        "role_prompt": "Test web flows.",
        "vm_mode": "hybrid",
        "model": "...",
        "thinking": "medium",
        "profile_id": "default",
        "credential_aliases": ["github"],
        "project": "/home/user/work"
      },
      "presence": { "state": "idle" }
    }
  ]
}
```

`vm_mode` is `coding`, `browser`, or `hybrid`.
`presence.state` is `idle`, `booting_vm`, `working`, `waiting_approval`, `human_takeover` (`view_url`, `reason`), `sleeping` (`wake_unix`, `note`), or `failed` (`error`).

### `bot/save`

Params:

```json
{ "session_id": "...", "bot": { "id": "qa-bot", "name": "QA Bot", "role_prompt": "...", "vm_mode": "coding", "model": "...", "thinking": "low", "credential_aliases": [] } }
```

Result: one `BotSummary` object (`config` and `presence`).

### `bot/delete`

Params:

```json
{ "session_id": "...", "bot_id": "qa-bot" }
```

Result: `{}`

### `bot/wake`

Params:

```json
{ "session_id": "...", "bot_id": "qa-bot", "prompt": "Check open pull requests." }
```

`prompt` is optional.

Result: `{}`

### `bot/pause`

Params:

```json
{ "session_id": "...", "bot_id": "qa-bot" }
```

Result: `{}`

### `bot/live_view`

Params:

```json
{ "session_id": "...", "bot_id": "qa-bot", "interactive": true }
```

Result:

```json
{
  "ws_url": "ws://127.0.0.1:42000/ws",
  "view_url": "http://127.0.0.1:42000/view",
  "width": 1280,
  "height": 800,
  "interactive": true
}
```

### `bot/release_takeover`

Params:

```json
{ "session_id": "...", "bot_id": "qa-bot" }
```

Result: `{}`

## Service methods

### `service/list`

Params:

```json
{ "session_id": "..." }
```

Result:

```json
{ "services": [ { "id": "local/api", "name": "api", "state": "running", "port": 41000, "on_crash": "report", "restart": "on-failure" } ] }
```

`state` is `stopped`, `starting`, `running`, `unhealthy`, `backing_off`, or `failed`. `on_crash` is `report` or `investigate`. `restart` is `never`, `on-failure`, or `always`.

### `service/logs`

Params:

```json
{ "session_id": "...", "service_id": "local/api" }
```

Result:

```json
{ "text": "..." }
```

`text` holds the tail of the process output and excludes environment values.

### `service/start`

Params:

```json
{ "session_id": "...", "name": "api", "project": "/work/acme", "run": "cargo run --bin api" }
```

Result: one `ServiceStatus` object.

### `service/stop`

Params:

```json
{ "session_id": "...", "service_id": "local/api" }
```

Result: `{}`

`mancerd` stops the process group and waits until the service is `stopped`. The `restart` policy does not apply to this stop.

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

This call writes `automations/agent/<name>.lua` with mode `0600` and reloads the config.

### `service/set`

Params:

```json
{ "session_id": "...", "service_id": "local/api", "restart": "never" }
```

Result: one `ServiceStatus` object.

`restart` is `never`, `on-failure`, or `always`. The running process keeps running. For a persistent service, `mancerd` also writes the new policy into the Lua file that defines the service.

## Review methods

### `review/list`

Params:

```json
{ "session_id": "...", "folder": "/work/acme" }
```

`folder` must be an absolute host path at a git root.

Result:

```json
{ "reviews": [ { "id": "abc", "branch": "mancer/add-the-export", "path": "/home/user/.mancer/worktrees/acme/mancer-add-the-export-0123abcd", "base_ref": "abc123", "repos": [""], "pr_url": "" } ] }
```

### `review/diff`

Params:

```json
{ "session_id": "...", "folder": "/work/acme", "id": "abc" }
```

Result:

```json
{ "diff": "..." }
```

### `review/accept`

Params:

```json
{ "session_id": "...", "folder": "/work/acme", "id": "abc" }
```

Result:

```json
{ "url": "https://github.com/acme/app/pull/1" }
```

**Warning:** This call does not merge into the checked-out branch. It does not delete the tree.

`mancerd` runs `git push -u origin HEAD` in the review tree, then `gh pr create --fill`. The remote is `origin` only. `gh` must already be logged in. A missing `gh` or a missing `origin` returns an error. The tree stays.

### `review/toss`

Params:

```json
{ "session_id": "...", "folder": "/work/acme", "id": "abc" }
```

Result: `{}`

**Warning:** This call discards uncommitted and unmerged work in `mancer/<id>`.

`mancerd` removes the worktree and force-deletes the review branch, even when the branch has unmerged commits. It keeps `refs/mancer/archive/<id>` and moves the thread log to `archive/<agent>/<thread_id>.jsonl`. `thread/mount` puts an old `.mancer/worktrees/<id>` tree back.

## Worktree methods

### `worktree/get`

Params:

```json
{ "session_id": "..." }
```

Result: the loaded `mancer.worktrees` object. `config.lua` stays the source of truth.

```json
{
  "default_mode": "folder",
  "dir": "",
  "prefix": "mancer",
  "on_create": [],
  "allow_project_scripts": false,
  "submodules": "init",
  "delete_with_thread": false,
  "delete_merged": false,
  "idle_days": 0,
  "settle_days": 0,
  "delete_unchanged": false,
  "keep_dirty": true
}
```

### `worktree/cleanup`

Params:

```json
{ "session_id": "..." }
```

Result:

```json
{ "removed": 0 }
```

**Warning:** This call deletes trees that match a cleanup rule.

The call fails when every cleanup rule is off. It does not remove a tree that has a running turn. It does not remove a dirty tree when `keep_dirty` is true.

## Git methods

`folder` is the host folder for the open thread. `repo` is empty for the git repository that contains that folder. Every other `repo` is a relative path of a repository under `folder`.

A `repo` value cannot contain `..`. A branch name cannot start with `-` and cannot contain `..` or `@{`.

### `git/repos`

Params:

```json
{ "session_id": "...", "folder": "/work/acme" }
```

Result:

```json
{ "repos": [ { "repo": "", "path": "/work/acme", "name": "acme", "kind": "root" } ] }
```

`kind` is `root`, `submodule`, or `nested`.

### `git/status`

Params:

```json
{ "session_id": "...", "folder": "/work/acme", "repo": "" }
```

Result:

```json
{
  "repo": "",
  "path": "/work/acme",
  "branch": "main",
  "upstream": "origin/main",
  "ahead": 1,
  "behind": 0,
  "detached": false,
  "files": [ { "path": "src/lib.rs", "kind": "modified", "staged": false } ],
  "truncated": false
}
```

### `git/stage`

Params:

```json
{ "session_id": "...", "folder": "/work/acme", "repo": "", "paths": ["src/lib.rs"] }
```

An empty `paths` list stages every change. Result is the same object as `git/status`.

### `git/unstage`

Params:

```json
{ "session_id": "...", "folder": "/work/acme", "repo": "", "paths": ["src/lib.rs"] }
```

An empty `paths` list unstages every change. Result is the same object as `git/status`.

### `git/discard`

**Warning:** This call deletes untracked files and restores tracked files. The change is not saved in git.

Params:

```json
{ "session_id": "...", "folder": "/work/acme", "repo": "", "paths": ["src/lib.rs"] }
```

Result is the same object as `git/status`.

### `git/diff`

Params:

```json
{ "session_id": "...", "folder": "/work/acme", "repo": "", "path": "src/lib.rs", "staged": false, "sha": "" }
```

Set `sha` to a commit id to diff that commit. Leave `sha` empty to diff `path` in the worktree.

Result:

```json
{ "repo": "", "path": "src/lib.rs", "staged": false, "sha": "", "diff": "..." }
```

### `git/commit`

Params:

```json
{ "session_id": "...", "folder": "/work/acme", "repo": "", "message": "Add the panel", "amend": false, "stage_all": false }
```

This call runs the repository hooks. Result is the same object as `git/status`.

### `git/sync`

Params:

```json
{ "session_id": "...", "folder": "/work/acme", "repo": "" }
```

This call fetches, fast-forwards when the branch is behind, then pushes when the branch is ahead. Result is the same object as `git/status`.

### `git/fetch`

Params:

```json
{ "session_id": "...", "folder": "/work/acme", "repo": "" }
```

Result is the same object as `git/status`.

### `git/pull`

Params:

```json
{ "session_id": "...", "folder": "/work/acme", "repo": "" }
```

This call uses `--ff-only`. Result is the same object as `git/status`.

### `git/push`

Params:

```json
{ "session_id": "...", "folder": "/work/acme", "repo": "" }
```

Result is the same object as `git/status`.

### `git/branches`

Params:

```json
{ "session_id": "...", "folder": "/work/acme", "repo": "" }
```

Result:

```json
{ "repo": "", "branches": [ { "name": "main", "current": true, "remote": false } ] }
```

### `git/checkout`

Params:

```json
{ "session_id": "...", "folder": "/work/acme", "repo": "", "name": "feature/git", "create": true }
```

`create` false switches to `name`. `create` true creates `name` from the current commit. Result is the same object as `git/status`.

### `git/graph`

Params:

```json
{ "session_id": "...", "folder": "/work/acme", "repo": "", "filter": "auto" }
```

`filter` is `auto`, `all`, or `branch:<name>`. Result:

```json
{
  "repo": "",
  "lane_count": 1,
  "commits": [
    {
      "sha": "abc123",
      "parents": [],
      "author": "ada",
      "time": 0,
      "subject": "init",
      "refs": ["main"],
      "column": 0,
      "rails": [0],
      "edges": []
    }
  ]
}
```

### `git/generate_commit_message`

Params:

```json
{ "session_id": "...", "folder": "/work/acme", "repo": "" }
```

The daemon reads the staged diff, or the unstaged diff when nothing is staged, and asks the model for a message.

Result:

```json
{ "repo": "", "message": "Add the git panel" }
```

## Config methods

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

### `config/set`

Params:

```json
{
  "session_id": "...",
  "section": "agents",
  "agents": [ { "name": "harn", "argv": ["harn", "acp"] } ]
}
```

Result: the updated `AgentSection` object.

An agent `name` has 1 to 32 characters from `a-z`, `0-9`, and `-`. `argv` holds 1 to 32 strings of at most 256 bytes each. `mancerd` executes the program directly without a shell.

## Setup methods

The window asks whether a model key exists. The reply is a boolean. It does not include the key.

`setup/save_key` stores one key in `~/.mancer/credentials`. The directory mode is `0700`. The file mode is `0600`. The file holds `KEY=value` lines. It is not `config.lua` and not `~/.config/mancer/config.toml`. An environment variable wins over the file. A new save replaces the other provider in that file.

Who can reach this: the one local Unix socket client. The worst input is a long key. A failure returns a fixed error and does not include the key.

### `setup/status`

Params:

```json
{ "session_id": "..." }
```

Result:

```json
{ "key_present": false }
```

A missing `key_present` field means no key is present.

### `setup/save_key`

Params:

```json
{ "session_id": "...", "provider": "openai", "api_key": "..." }
```

`provider` is `openai` or `gateway`. A gateway also sends `base_url`. An empty key is rejected. A key over 512 bytes is rejected. A gateway URL must be `https://`, or `http://` on localhost.

Result:

```json
{ "key_present": true }
```

## Feature methods

A missing file means every flag is on. The daemon stores the flags in `features.json` next to the other state files. The file mode is `0600`.

Who can reach this: the one local Unix socket client. The worst input is four bools. A failure returns an error string and does not leak a secret.

### `features/get`

Params:

```json
{ "session_id": "..." }
```

Result:

```json
{ "services": true, "reviews": true, "jobs": true, "bots": true }
```

### `features/set`

Params:

```json
{ "session_id": "...", "services": true, "reviews": true, "jobs": false, "bots": true }
```

Result: the stored flags.

A false flag stops that subsystem. It does not only hide a panel.

- `jobs` false keeps the scheduler paused across a restart. `job/run` and `job/save` return an error.
- `services` false stops running services. `service/start` and `service/restart` return an error.
- `bots` false pauses each bot. `bot/wake` returns an error. Saved bots stay on disk.
- `reviews` false refuses `review/accept`, `review/toss`, and `review/diff`. Worktrees stay on disk.

## Job methods

### `job/list`

Params:

```json
{ "session_id": "..." }
```

Result: `{ "jobs": [ ... ], "runs": [ ... ] }`

Each job includes `id`, `name`, `when`, `next`, `last_result`, `paused`, `owner`, `created_by`, `session`, `kind`, `catch_up`, `overlap`, `rate`, `prompt`, `project`, `agent`, `worktree`, and `managed`.
Each run includes `name`, `at`, `message`, `response`, `thread`, `agent`, and `done`.

### `job/run`, `job/pause`, `job/resume`, `job/remove`

Params:

```json
{ "session_id": "...", "id": "..." }
```

Result: the updated `JobList` object.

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
  "agent": "bot:qa-bot",
  "worktree": true,
  "previous": ""
}
```

`agent` accepts `mine`, `chief`, a valid agent name, or `bot:<bot_id>`. `catch_up` is `skip`, `once`, or `all`. `overlap` is `skip`, `queue`, or `parallel`.

Result: the updated `JobList` object.

## Filesystem methods

### `fs/list`

Params:

```json
{ "session_id": "...", "folder": "/home/user/work", "path": "src" }
```

`folder` is an absolute host directory. `path` is relative to `folder` and may be empty.

Result:

```json
{
  "root": "/home/user/work",
  "path": "src",
  "entries": [ { "name": "main.rs", "path": "src/main.rs", "kind": "file", "size": 12 } ]
}
```

`mancerd` rejects any `path` or symlink that leaves `folder`.

### `fs/read`

Params:

```json
{ "session_id": "...", "folder": "/home/user/work", "path": "src/main.rs" }
```

Result:

```json
{ "path": "src/main.rs", "text": "...", "version": "1710000000:0:12" }
```

`text` is UTF-8 and at most 512 KiB.

### `fs/write`

Params:

```json
{
  "session_id": "...",
  "folder": "/home/user/work",
  "path": "src/main.rs",
  "text": "...",
  "expected_version": "1710000000:0:12"
}
```

`expected_version` is optional. When `expected_version` does not match the current file version, `mancerd` rejects the write.

Result:

```json
{ "path": "src/main.rs", "version": "1710000001:0:14" }
```

## Terminal methods

### `terminal/open`

Params:

```json
{ "session_id": "...", "folder": "/home/user/work", "cols": 80, "rows": 24 }
```

`folder` is an absolute host directory. `cols` is 2 to 500. `rows` is 2 to 200.

Result:

```json
{ "terminal_id": "t1", "cwd": "/home/user/work" }
```

### `terminal/write`

Params:

```json
{ "session_id": "...", "terminal_id": "t1", "data": "bHM=" }
```

`data` is base64 and decodes to at most 64 KiB.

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

## Events

Method: `session/event`

Each notification carries a `type` tag in `params`.

| `type` | Fields |
| --- | --- |
| `assistant` | `source` (`TurnSource`), `text` |
| `thinking` | `source` (`TurnSource`), `text` |
| `tool` | `source` (`TurnSource`), `id`, `text`, `input`, `output`, optional `changes` (`path` and `diff` for each edited file) |
| `memory` | `source` (`TurnSource`), `marker` (`injected` or `saved`), `text` |
| `turn_ended` | `source` (`TurnSource`) |
| `error` | optional `source` (`TurnSource`), `message` |
| `permission_requested` | `request` (`PermissionRequest`) |
| `approval_resolved` | `request_id`, `decision` (`allow`, `allow_always`, or `deny`) |
| `question_requested` | `request` (`QuestionRequest`) |
| `question_resolved` | `request_id` |
| `bot_changed` | `bot` (`BotSummary`) |
| `takeover_requested` | `bot_id`, `thread_id`, `reason`, `view_url`, `ws_url` |
| `service` | `id`, `name`, `state`, `on_crash` |
| `job` | `id` |
| `review` | `id` |
| `terminal_output` | `terminal_id`, `data` (base64 bytes) |
| `terminal_exit` | `terminal_id`, `code` |
| `commands` | `source` (`TurnSource`), `commands` (slash commands for that thread) |
| `usage` | `source` (`TurnSource`), `used` (tokens used in the context window), `size` (total context window size in tokens), optional `prompt` (last-call prompt tokens), optional `cached` (last-call cached prompt tokens) |
| `plan` | `source` (`TurnSource`), `entries` (`content`, `priority`, `status`), optional `title`, optional `body` (markdown), optional `replace_body`, optional `replace_steps`. An empty `entries` list and an empty `body`, with both flags false, clears the plan. `replace_body` stores `body` even when it is empty. `replace_steps` stores `entries` even when the list is empty. |

## Errors

| Code | Meaning |
| --- | --- |
| `-32700` | The frame is not valid JSON |
| `-32600` | The frame is not a valid request |
| `-32601` | The method name is unknown |
| `-32602` | The request parameters are invalid |
| `-32001` | Session limit error |
| `-32002` | The `session_id` is unknown |
| `-32003` | The `request_id` has no open approval |
| `-32004` | A turn is already running on the target, or the turn failed |
| `-32005` | `mancerd` hit an internal failure |
