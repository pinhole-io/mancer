# Mancer Design Doc

Nov 15, 2026 · @Nicholas Young

## Overview

Mancer is a chief of staff for a solo developer's digital work: one chat-first hub where you work with agents, schedule them, connect them to your tools over MCP, and keep the things they build running.

- **Who it's for:** a single developer running their business through agents. No accounts, orgs, or team features.
- **What it does:** takes requests, sends them to the right agent, keeps automations and small services running, remembers context across agents, and only interrupts you when a decision is actually yours.
- **What it is not:** a general-purpose service manager or a team platform. Services exist because agents (or you) need them.

The core loop: you (or a schedule, trigger, or another agent) start work, the chief delegates it to a worker agent over ACP, the worker runs in its own git worktree, and the result lands in a review queue and the activity feed.

## Architecture

A closed-source daemon, `mancerd`, owns all state and work; every UI is a client of it, and every worker agent is an ACP subprocess under it.

&#91;embedded content: Mancer architecture: clients, daemon, agents\]

Clients talk to the daemon over the public `mancer-protocol`; the daemon talks to agents over ACP and shares one memory backend with your agent.

**Three layers**

1. **Core runtime:** your agent framework, a library with built-in memory.
2. **The chief:** built on the core runtime, embedded in `mancerd`.
3. **Worker agents over ACP:** your coding agent (also on the core runtime, separate binary), Claude Code, Cursor, and others.

**Crate layout (Rust workspace)**

- `mancer-protocol`: shared types, schemas, client SDK (permissive license).
- `mancer-acp`: ACP client side; spawns agents, streams updates, implements client capabilities.
- `mancer-daemon`: sessions, chief, scheduler, services, permissions, IPC/remote API.
- `mancer-lua`: `mlua` runtime for config, middleware, automations, themes.
- `mancer-scheduler` and `mancer-services`: automation and supervision.
- `mancer-ui`: gpui client with vendored Zed editor crates (GPL).

## Licensing boundary

The desktop client is open source under GPL-3.0 so it can reuse Zed's editor crates; the daemon stays closed source. That split holds only if nothing links across the line.

| Component | License | Why |
| --- | --- | --- |
| Desktop client (gpui + Zed editor crates) | GPL-3.0 | Zed's `editor`, `language`, `lsp`, `project` crates are GPL |
| `mancer-protocol` (types, schemas, client SDK) | MIT or Apache-2.0 | Shared by both sides; must not pull the daemon into GPL |
| `mancerd` daemon | Closed source | Business core; may use gpui and other permissive crates, never GPL Zed crates |
| Web / mobile client | Your choice | Separate stack talking to the public protocol |

- Publish the protocol spec. A documented public API is the strongest sign that client and daemon are separate programs.
- The open client should be useful on its own, for example a local-only mode that talks to ACP agents directly.
- Bundling both in one installer is generally "mere aggregation", as long as GPL source and license ship with it.
- Use a CLA for outside contributors to the client, so relicensing stays possible later.
- Vendor the needed Zed crates and sync on a schedule; depending on the Zed repo by git pulls in a huge workspace.
- Tradeoff: anyone could write an open daemon against the public protocol. The moat is daemon quality, remote access, scheduling reliability, and the web client.
- Get a short legal review before launch given the closed component.

## Agents and ACP

Every worker agent connects over ACP (JSON-RPC over stdio), so Mancer treats them all the same and lights up extra features only where an agent supports them.

| Agent | How it connects | Notes |
| --- | --- | --- |
| Your coding agent | Native ACP, built on your core runtime | Has native memory; uses `_meta` and `_`-prefixed methods for extras |
| Cursor CLI | Native: `agent acp` | Modes: agent, plan, ask. `session/load` varies by version; `session/list`, `session/resume`, `session/set_model` reported missing; MCP via `session/new` reported broken |
| Claude Code | ACP adapter | Adapter is well maintained |
| Others (Gemini CLI, Codex, ...) | Native or adapter | Added through the same capability checks |

- **Capability matrix:** read each agent's capabilities at `initialize`, hide what it can't do, and fall back where possible. Example: if MCP servers aren't passed through, inject memory context into the prompt instead.
- **Client capabilities Mancer implements:** file read/write, terminals, and permission requests (routed through the permission system).
- **Test agents early.** They differ in which capabilities they actually use.

Sources: [Cursor ACP docs](https://cursor.com/docs/cli/acp), [CodeAgentSwarm Cursor guide](https://www.codeagentswarm.com/en/guides/cursor-agent-cli-acp-codeagentswarm), [cursor-acp adapter](https://gh.hhj520.top/raphaelluethy/cursor-acp), [Cursor forum: MCP in ACP mode](https://forum.cursor.com/t/mcp-servers-passed-via-session-new-dont-work-in-acp-mode/153823)

## The chief

The chief is Mancer's resident agent, built on your core runtime and embedded in `mancerd`. It's what you talk to by default, on desktop and over WhatsApp. It coordinates; it does not do the work.

- **Tools:** start and resume worker sessions, read their progress, manage schedules and services, query memory, send notifications, handle reviews. No direct file editing.
- **Same API as everyone else:** the chief calls the same operations as Mancer's MCP server, so permissions, audit logs, and badges apply uniformly.
- **Routing:** "the invoice export is broken" becomes: find the project, pick an agent, open a worktree, report back when there's a diff.
- **Permissions middle manager:** approves routine worker requests within your rules and escalates the rest with a short explanation (see Permissions).
- **Briefings:** morning summary of overnight runs, failures, and pending reviews, plus an end-of-day wrap-up. Both are Lua schedules.
- **Follow-through:** tracks open loops (reviews waiting two days, unanswered agent questions) and nudges you.
- **Runtime versioning:** the chief and your coding agent share the core runtime; version it so one can update without breaking the other.

## Memory and Lua middleware

Memory stays built into your core runtime. Third-party agents get the same memory through a Lua middleware pipeline in Mancer, and both paths share one memory backend.

**Middleware hooks**

- `on_prompt(ctx, prompt) -> prompt`: pre-processing before `session/prompt` is forwarded.
- `on_update(ctx, update)`: watches the stream; scripts subscribe only to event types they need (`tool_call`, `diff`, `plan`), since this is the hot path.
- `on_turn_end(ctx, transcript)`: post-processing with the full turn.

```lua
return mancer.middleware {
  name = "memory",
  agents = { "cursor", "claude-code" },
  fail = "open",

  on_prompt = function(ctx, prompt)
    if ctx.agent.meta.nativeMemory then return prompt end
    local recalled = mancer.memory.recall(ctx.session, prompt.text)
    return prompt:prepend_context(recalled)
  end,

  on_turn_end = function(ctx, transcript)
    mancer.memory.ingest(ctx.session, transcript)
  end,
}
```

**Rules**

- **One store, two entry points:** your agent and the middleware use the same backend, so anything learned in a Claude Code session is recallable by your agent.
- **Auto-skip:** your agent reports `_meta: { nativeMemory: true }` at `initialize`; the memory middleware turns itself off for that session.
- **Rust does the work, Lua decides:** host APIs `mancer.memory`, `mancer.http`, `mancer.kv`, `mancer.secrets`, `mancer.log`, `mancer.notify`.
- **Async via `mlua` on tokio**, so lookups don't block other sessions.
- **Time budget per hook** and `fail = "open" | "closed"`. Memory fails open; a secrets redactor fails closed.
- **Sandboxed:** no raw `io` or `os`.
- **Hot reload:** save the file, new turns use it; errors show in the activity feed.
- **Visible in the feed:** "memory injected" and "memory saved" markers per turn, expandable.
- **Other middleware:** secret redaction, token and cost tracking, per-agent tool policy.

## Automation: triggers and schedules

All automation lives in Lua files. Agents can write automations too, but in their own folder, with a clear visual distinction from yours.

```lua
mancer.every("weekdays 08:00", {
  name = "morning-triage",
  catch_up = "once",
}, function(ctx)
  ctx:session {
    agent = "mine",
    project = "~/work/acme",
    prompt = "Triage new issues and summarize anything urgent.",
  }
end)

mancer.on("service.crashed", function(ctx, ev)
  ctx:session {
    agent = "claude-code",
    project = ev.service.project,
    prompt = "Service " .. ev.service.name .. " crashed. Read the logs and propose a fix.",
    worktree = true,
  }
  mancer.notify.whatsapp("Crash in " .. ev.service.name .. ", agent is on it.")
end)
```

**Intake (all four)**

- **Manual:** new chat with a chosen agent and project.
- **Schedules:** cron syntax plus readable forms like "weekdays 08:00".
- **Triggers:** webhooks hosted by the daemon, MCP polling with built-in dedup, file watches, and Mancer's own events (service crashed, job failed, session finished, permission waiting too long).
- **Delegation:** agents spawn sub-sessions through Mancer's MCP, shown nested in the feed.

**Reliability**

- `catch_up = "skip" | "once" | "all"` for runs missed while the daemon was off.
- Overlap policy per job: skip, queue, or run in parallel.
- Loop protection: max chain depth and a rate limit per job.
- Dry runs: `mancer test <job>` and `mancer emit <event>` for fake events.
- The UI lists every job with next run, last result, run now, and pause/resume. Pause is runtime state, not a file edit.

**Agent-created automations**

- Written as Lua in `automations/agent/`; yours live in `automations/`.
- Every agent file starts with a header: `@mancer created_by`, `session` (link to the creating chat), `created`, `reason`.
- In the UI: an agent badge and accent color on jobs, feed items, and runs. Clicking it opens the creating session.
- Git commit per change, authored as `<agent> via mancer`.
- Agents can only edit their own files; yours are read-only to them.
- Files are parsed and sandbox-run before loading; broken files are rejected.
- **Adopt:** one click moves an agent job into your folder and drops the badge.
- Optional per-agent `require_review = true` holds new agent jobs as pending.

## Services

Mancer is a mini service manager for itself: it runs what agents build or need, plus small tools you'd otherwise set up cron or a supervisor for. It is not a general system service manager.

|  | Ephemeral | Persistent |
| --- | --- | --- |
| Started by | An agent via `services.start` (command, folder, optional port) | A Lua file, written by you or an agent |
| Lifetime | Tied to the session's worktree; stops when the session ends or the worktree is merged/deleted | Runs until stopped; restarts with the daemon |
| On crash | Crash and logs go straight into the starting agent's chat | Restart with backoff, then an agent investigates, plus a WhatsApp ping |

```lua
mancer.service {
  name = "api",
  project = "~/work/acme",
  run = "cargo run --bin api",
  env = { DATABASE_URL = mancer.secret("acme/db") },
  health = { http = "http://localhost:${port}/health", every = "10s" },
  depends_on = { "postgres" },
  restart = { policy = "on-failure", backoff = "exp", max = 5 },
  on_crash = "investigate",
}
```

- **Promote instead of configure:** "Keep running" in the UI (or `services.persist` from the agent) writes the service as Lua in `automations/agent/` with the agent badge.
- **Per-worktree instances:** auto-assigned ports (`${port}`), so parallel agents each test against their own running app; the review queue links a live preview next to each diff.
- **Backends:** native processes are core. Docker/Compose is available as a tool agents can use (for example a Postgres for a project). No systemd/launchd adapters.
- **Crash handling:** crash-loop detection stops restarts and marks the service failed; repeat crashes attach to the existing investigation; investigations get a context bundle (last N log lines, exit code, recent commits, config) and work in a worktree so fixes go through review.
- **Logs and health:** per-service, searchable, streamed live; health checks by process, HTTP, TCP, or command. Agents use `services.logs`, `services.status`, `services.restart`.
- **Small tools without cron:** `mancer.every(...)` for scheduled scripts, `mancer.service { ... }` for long-running ones, with history and failures in the feed.
- **Multi-machine later:** IDs are `machine/service` from day one, and the UI talks to nodes through the daemon API.

## Permissions

Permissions are fully configurable in Lua. Each request passes through up to three deciders, and each step can be skipped.

1. **Rules (Lua):** fast and deterministic. Allow, deny, or pass on.
2. **The chief:** decides what rules pass on, using your instructions and context. Approves or escalates.
3. **You:** desktop or WhatsApp, with the chief's summary of what is being asked and why.

```lua
mancer.permissions {
  preset = "balanced",   -- "strict" | "balanced" | "trusting"
  rules = {
    { kind = "read",    decide = "allow" },
    { kind = "edit",    inside = "worktree", decide = "allow" },
    { kind = "edit",    outside = "worktree", decide = "me" },
    { kind = "execute", command = "^cargo (test|build|check)", decide = "allow" },
    { kind = "execute", command = "rm %-rf", decide = "deny" },
    { kind = "fetch",   decide = "chief" },
  },
  fallback = "chief",
}

mancer.permissions.for_agent("cursor", { preset = "strict" })
mancer.permissions.for_source("schedule", { unanswered = "deny", timeout = "30m" })
```

- **Scopes, most specific wins:** global, project, agent, source (manual, schedule, trigger, delegated), single session.
- **Match on:** ACP tool kind (read, edit, delete, move, search, execute, fetch, ...), command patterns, paths relative to the worktree, requesting agent.
- **Unattended runs:** each scope sets what happens when nobody answers and how long to wait.
- **Approvals become rules:** "always allow this for this project" writes a user-owned rule.
- **Audit:** the feed shows who decided (rule, chief, you) with the same badge style as agent-created files.
- **The chief is governed too:** full access to Mancer by default, restrictable like any agent.

## Git, worktrees and review

A new agent thread stays in the project folder. A worktree is created when the workspace mode asks for one, or when `mancer.worktrees` sets the default to `branch`.

**Warning:** **Open pull request** pushes the branch to `origin` and runs `gh pr create`. It does not merge into the checked-out branch. It does not delete the tree. **Toss** still deletes the tree and the branch.

- **Workspace:** a new agent thread opens a dialog. The user chooses the folder, then where the thread works: in that folder, on a new branch, or on an existing branch. A new branch starts from the current checkout, or from the remote tip. An existing branch must not be checked out in the project folder. A new thread can attach to an open review tree.
- **Location:** new trees live under `~/.mancer/worktrees`. The registry `~/.mancer/worktrees.json` is the identity of a tree. An old tree at `<repo>/.mancer/worktrees/<id>` still works.
- **Share:** more than one thread can use the same tree.
- **Setup:** `on_create` is an argv. It runs in the new tree. A project file `<repo>/.mancer/worktree.lua` can set `prefix` and `on_create`. The project command runs only when `allow_project_scripts` is true.
- **Hooks:** `git worktree add` runs checkout hooks. Daemon commits keep hooks off.
- **Cleanup:** the daemon can delete a tree when the last thread is gone, when the pull request merges, after idle days, after settle days, or when the branch has no commits past the base. A dirty tree stays when `keep_dirty` is true. A running turn is never removed. The safety ceiling is 128 open trees.
- **Multi-repo:** a layout directory holds one linked worktree per selected repo. Files outside those repos are symlinks into the layout.

## Connections and MCP

Mancer owns one list of MCP servers and credentials and hands them to every agent, and it exposes its own MCP server so agents can drive Mancer.

**Connections hub**

- One Connections page for every MCP server and credential, stored in the daemon's vault.
- Passed to agents through `session/new`, so one config serves every agent.
- Per-connection rules decide which agents and jobs can use which connections.

**Mancer's own MCP server (full access)**

- Sessions: start, resume, read progress, delegate sub-sessions.
- Automations: create and edit schedules and triggers (written to `automations/agent/`).
- Services: `services.start`, `services.persist`, `services.logs`, `services.status`, `services.restart`.
- Guardrails: audit log of every write, agent-created tags, caps on jobs per agent, loop protection, and a pause-everything switch.

## Remote access and notifications

`mancerd` is reachable remotely, and WhatsApp is a second chat client into the chief, not just a notifier.

- **SSH tunnel:** like Zed remote dev, no extra infra.
- **Tailscale / LAN direct:** paired device key.
- **Web / mobile client:** a separate stack (gpui doesn't target the browser) speaking the public protocol, for example JSON-RPC over WebSocket.
- **Desktop notifications** for everything that needs you.
- **WhatsApp:** pings when something needs you, reply "approve" or "deny", start new chats, send voice notes that the chief turns into tasks.
- **WhatsApp route to decide:** Meta's WhatsApp Business Cloud API needs a business number and limits free-form messages to a window after your last message, with pre-approved templates outside it. Unofficial libraries (whatsmeow, Baileys) are easier but risk a ban. Verify current rules before building.

## UI (deferred)

The UI gets its own design pass later; these decisions are already made.

- **Home is the activity feed:** every chat, scheduled run, triggered task, and delegated sub-task is one item that opens into a full chat. Filters by source and status; items waiting on you are pinned at the top.
- **Full editor** built on Zed's editor crates (GPL client).
- **Themes, keybindings, and config in Lua**, declarative and hot-reloaded, validated into Rust structs.
- **Badges everywhere** for who created or decided something: you, the chief, a rule, or a named agent.
- To design later: how chats, the feed, the review queue, and running services share the screen.

## Feature backlog and use cases

Candidates not yet committed. Checkpoints/undo and playbooks look like the highest early value.

**Features**

| Area | Feature | What it does |
| --- | --- | --- |
| Safety | Checkpoints and undo | Snapshot worktree and service state before each agent turn; one-click rollback |
| Safety | Budgets | Spend caps per agent, job, project, or day; the chief pauses or downgrades |
| Safety | Pause everything | One button or WhatsApp message stops all agents, schedules, triggers |
| Safety | Sandboxed sessions | Run untrusted tasks in a container or VM |
| Agents | Fork a session | Branch a chat and try another approach or agent side by side |
| Agents | Hand off mid-task | Move a session between agents with context |
| Agents | Playbooks | Lua bundles of agent, prompt, permissions, services; launch by slash command or WhatsApp |
| Agents | Context packs | Specs and docs attached to a project for every session |
| Attention | Focus modes | Quiet hours that hold notifications and batch approvals |
| Attention | Approval digests | Low-risk requests approved in one tap |
| Attention | Outputs shelf | Everything agents produced, in one place |
| Platform | Lua packages | Share and install middleware, playbooks, themes |
| Platform | Config sync | Lua setup in git; new machine in one clone |
| Platform | Command palette | Jump to any session, service, job, or project |

**Use cases**

- **Overnight work queue:** queue tasks at night, review diffs and previews in the morning briefing.
- **Personal tool factory:** ask for a tool, the coding agent builds it, Mancer keeps it running.
- **Voice notes to tasks** over WhatsApp.
- **Client status reports** drafted weekly from git activity and the feed.
- **Maintenance on autopilot:** weekly dependency and security bumps, tested in worktrees.
- **Uptime** for shipped sites and APIs, with an agent investigating outages.
- **Agent scorecard:** approval rate, rejections, and cost per agent and task type, used by the chief for routing.
- **Spotting automations:** the chief notices repeated requests and offers a Lua schedule.
- **Mancer improving Mancer:** dogfooding on its own code, configs, and themes.

## Open questions and milestones

**Open questions**

- [ ] Which WhatsApp route: official Business Cloud API or an unofficial library?
- [ ] Protocol transport for remote and web clients: JSON-RPC over WebSocket, or something else?
- [ ] Which Zed crates to vendor, and how often to sync them?
- [ ] Ephemeral service limits: max per session, port range, resource caps?
- [ ] UI layout for chats, feed, review queue, and services.

**Suggested milestones**

1. **Core loop:** `mancerd` spawns one ACP agent; a bare gpui window streams the chat and handles permission prompts.
2. **Parallel work:** worktree per session, review queue, capability matrix across your agent, Claude Code, and Cursor.
3. **Lua runtime:** config, permissions, memory middleware.
4. **Automation and services:** schedules, triggers, ephemeral and persistent services, Mancer MCP server.
5. **The chief:** embedded coordinator, briefings, permission middle-manager.
6. **Away from the desk:** remote access, web client, WhatsApp.
7. **Editor and UI polish:** Zed editor integration, theming, feed design.
