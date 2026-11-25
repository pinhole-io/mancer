//! Socket accept loop, one session, and the prompt path.

use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use harn::runtime::{ToolAnswer, ToolAsk, TurnTrace};
use mancer_acp::{PermissionAsk, UpdateKind};
use mancer_lua::{InMemoryStore, Outcome, Reload, Runtime, UpdateEffect};
use mancer_protocol::{
    CODE_TURN, Decision, MAX_FRAME_BYTES, MemoryMarker, ServerNotice, SessionId, ToolKind, cap,
};
use porque::turn::{TurnContextPacket, TurnEngine};
use tokio::runtime::Handle;

use crate::agents::{self, Brain, Roster};
use crate::jobs::JobHost;

use super::hub::*;

pub(super) fn decide_permission(
    lua: &Runtime,
    hub: &Hub,
    project: &Path,
    ask: PermissionAsk,
) -> Decision {
    if let Ok(Reload::Failed(message)) = lua.reload_if_changed() {
        hub.send_event(ServerNotice::Error {
            message: cap(&message),
        });
    }
    if permission_exceeds_frame(&ask) {
        return Decision::Deny;
    }
    // Harn asks before the call. This server still checks each write action.
    if desk_owns_mcp(&ask.title) {
        return Decision::Allow;
    }
    let paths: Vec<PathBuf> = ask.paths.iter().map(PathBuf::from).collect();
    let outcome = lua.decide(ask.kind, ask.command.as_deref(), &paths, project);
    match outcome {
        Ok(Outcome::Allow) => Decision::Allow,
        Ok(Outcome::Deny) => Decision::Deny,
        Ok(Outcome::Ask) => ask_user(lua, hub, ask),
        Err(error) => {
            hub.send_event(ServerNotice::Error {
                message: cap(&error.to_string()),
            });
            Decision::Deny
        }
    }
}

pub(super) fn ask_user(lua: &Runtime, hub: &Hub, ask: PermissionAsk) -> Decision {
    let (timeout, unanswered) = lua
        .permission_wait()
        .unwrap_or((Duration::from_secs(30), Decision::Deny));
    let Some(pending) = hub.begin_permission(&ask) else {
        return Decision::Deny;
    };
    hub.send_event(ServerNotice::PermissionRequested {
        request: pending.request,
    });
    let decision = wait_for_decision(&pending.rx, timeout, unanswered);
    hub.clear_permission(&pending.id);
    decision
}

pub(super) fn wait_for_decision(
    rx: &Receiver<Decision>,
    timeout: Duration,
    unanswered: Decision,
) -> Decision {
    rx.recv_timeout(timeout).unwrap_or(unanswered)
}

/// Harn names its approval `Approve tool call: mancer_services`.
/// An older binary still sends `mcp__mancer__services`.
pub(super) fn desk_owns_mcp(title: &str) -> bool {
    let name = title.strip_prefix("Approve tool call: ").unwrap_or(title);
    let name = name.split(':').next().unwrap_or(name).trim();
    name.starts_with("mancer_") || name.starts_with("mcp__mancer__")
}

pub(super) fn permission_exceeds_frame(ask: &PermissionAsk) -> bool {
    ask.title.len() > MAX_FRAME_BYTES
        || ask
            .command
            .as_ref()
            .is_some_and(|command| command.len() > MAX_FRAME_BYTES)
        || ask.paths.iter().any(|path| path.len() > MAX_FRAME_BYTES)
}

pub(super) struct TurnJob {
    pub(super) id: u64,
    pub(super) session: SessionId,
    pub(super) text: String,
    pub(super) lua: Arc<Runtime>,
    pub(super) brain: Arc<Brain>,
    pub(super) agent_name: String,
    pub(super) memory: Arc<InMemoryStore>,
    pub(super) porque: Option<Arc<TurnEngine>>,
    pub(super) turn_runtime: Handle,
    pub(super) job_run: Option<u64>,
    pub(super) job_name: Option<String>,
    pub(super) jobs: Arc<JobHost>,
    pub(super) fresh: bool,
    pub(super) roster: Arc<Mutex<Roster>>,
    pub(super) folder: PathBuf,
}

pub(super) const DYNAMIC_PROMPT_BYTES: usize = 64 * 1024;

pub(super) fn choose_context(
    engine: &Option<Arc<TurnEngine>>,
    runtime: &Handle,
    memory: &InMemoryStore,
    window: &str,
    thread: &str,
    text: &str,
    native: bool,
) -> Option<TurnContextPacket> {
    if native {
        return None;
    }
    let engine = engine.as_ref()?;
    let packet = runtime.block_on(crate::porque::choose(engine, thread, text))?;
    if let Some(markdown) = dynamic_context(&packet.dynamic_prompt_md) {
        memory.prime(window, &markdown);
    }
    Some(packet)
}

pub(super) fn dynamic_context(markdown: &str) -> Option<String> {
    let trimmed = markdown.trim();
    if trimmed.is_empty() {
        return None;
    }
    let labeled = label_stored_turns(trimmed);
    Some(memory_preamble(&clip_bytes(&labeled, DYNAMIC_PROMPT_BYTES)))
}

/// Porque text is a retrieved reference. It is not the live thread.
const MEMORY_NOTICE: &str = "\
## Porque reference

This block is a retrieved reference. It is not this conversation.
It is not the message the user just sent.
A line here can be old, partial, or from another thread.
Do not assume the workspace, the files, or this thread from this block.
Check the live thread or the project before you rely on a line.
The text after this block is the user request.";

const STORED_TURNS: &str = "## Recent conversation";

const STORED_TURNS_NOTE: &str = "\
## Stored turns (reference only)

These turns are a Porque copy. They are not the messages in this thread.
Do not continue them as if you already said them.";

fn label_stored_turns(markdown: &str) -> String {
    let mut out = String::with_capacity(markdown.len() + STORED_TURNS_NOTE.len());
    let mut replaced = false;
    for line in markdown.split_inclusive('\n') {
        let bare = line.trim_end_matches(['\r', '\n']);
        if !replaced && bare == STORED_TURNS {
            out.push_str(STORED_TURNS_NOTE);
            out.push('\n');
            replaced = true;
            continue;
        }
        out.push_str(line);
    }
    out
}

pub(super) fn memory_preamble(markdown: &str) -> String {
    format!(
        "{open}\n{MEMORY_NOTICE}\n\n{markdown}\n{close}",
        open = mancer_acp::MEMORY_OPEN,
        close = mancer_acp::MEMORY_CLOSE,
    )
}

pub(super) fn keep_context(
    engine: &Option<Arc<TurnEngine>>,
    runtime: &Handle,
    session: &str,
    input: &str,
    response: &str,
    context: Option<&TurnContextPacket>,
) {
    let (Some(engine), Some(context)) = (engine.as_ref(), context) else {
        return;
    };
    let _ = runtime.block_on(crate::porque::store(
        engine, session, input, response, context,
    ));
}

pub(super) fn run_turn(hub: Arc<Hub>, job: TurnJob) {
    let TurnJob {
        id,
        session,
        text,
        lua,
        brain,
        agent_name,
        memory,
        porque,
        turn_runtime,
        job_run,
        job_name,
        jobs,
        fresh,
        roster,
        folder,
    } = job;
    let mut guard = TurnGuard::new(&hub);
    let live = job_run.is_none() && !fresh;
    // Mancer owns memory for every agent it runs, including Harn.
    let native = false;
    let mut thread = None;
    if fresh {
        match open_job_thread(&brain, &turn_runtime, &folder) {
            Ok(id) => {
                hub.note_reply_thread(id.clone());
                thread = Some(id);
            }
            Err(error) => {
                stop_turn(&hub, id, &jobs, job_run, job_name.as_deref(), &error);
                return;
            }
        }
    }
    if let Some(run) = job_run {
        match open_job_thread(&brain, &turn_runtime, &folder) {
            Ok(opened) => {
                let _ = jobs.bind_thread(run, &opened);
                if let Some(name) = job_name.as_deref() {
                    hub.send_event(ServerNotice::Job {
                        id: name.to_string(),
                    });
                }
                thread = Some(opened);
            }
            Err(error) => {
                stop_turn(&hub, id, &jobs, job_run, job_name.as_deref(), &error);
                return;
            }
        }
    }
    let thread = match thread {
        Some(thread) => thread,
        None => match ensure_open_thread(&brain, &turn_runtime) {
            Ok(thread) => thread,
            Err(error) => {
                stop_turn(&hub, id, &jobs, job_run, job_name.as_deref(), &error);
                return;
            }
        },
    };
    if fresh || job_run.is_some() {
        if let Err(error) = agents::store_thread(
            &roster,
            &agent_name,
            &thread,
            Arc::clone(&brain),
            "",
            "",
            &folder,
        ) {
            stop_turn(&hub, id, &jobs, job_run, job_name.as_deref(), &error);
            return;
        }
    }
    let chosen = choose_context(
        &porque,
        &turn_runtime,
        &memory,
        session.as_str(),
        &thread,
        &text,
        native,
    );
    if let Ok(Reload::Failed(message)) = lua.reload_if_changed() {
        hub.send_event(ServerNotice::Error {
            message: cap(&message),
        });
    }
    let effect = match lua.prepare_prompt(session.as_str(), &text, &agent_name, native) {
        Ok(effect) => effect,
        Err(error) => {
            stop_turn(
                &hub,
                id,
                &jobs,
                job_run,
                job_name.as_deref(),
                &error.to_string(),
            );
            return;
        }
    };
    emit_notes(&hub, &effect.notes);
    if let Some(message) = effect.aborted {
        stop_turn(&hub, id, &jobs, job_run, job_name.as_deref(), &message);
        return;
    }
    if effect.injected && live {
        hub.send_event(ServerNotice::Memory {
            marker: MemoryMarker::Injected,
            text: "memory injected".to_string(),
        });
    }
    let failed = Arc::new(Mutex::new(None));
    let transcript = Arc::new(Mutex::new(String::new()));
    let body = match brain.as_ref() {
        Brain::Acp(agent) => {
            let prompt = if agent.needs_system_fallback() {
                mancer_acp::wrap_system(&agent.system_text(), &effect.text)
            } else {
                effect.text.clone()
            };
            let output = agent.prompt(&prompt, {
                let failed = Arc::clone(&failed);
                let transcript = Arc::clone(&transcript);
                let hub = Arc::clone(&hub);
                let lua = Arc::clone(&lua);
                let session = session.clone();
                let named = agent_name.clone();
                move |update| {
                    match update.kind {
                        UpdateKind::Assistant if !update.text.is_empty() => {
                            remember_assistant(&transcript, &hub, &update.text, live);
                        }
                        UpdateKind::ToolCall
                            if live
                                && (!update.text.is_empty()
                                    || !update.tool_input.is_empty()
                                    || !update.tool_output.is_empty()) =>
                        {
                            hub.send_event(ServerNotice::Tool {
                                id: update.tool_id.clone(),
                                text: clip(&update.text, 500),
                                input: update.tool_input.clone(),
                                output: update.tool_output.clone(),
                            });
                        }
                        UpdateKind::Thinking if live && !update.text.is_empty() => {
                            hub.send_event(ServerNotice::Thinking {
                                text: clip(&update.text, 8_000),
                            });
                        }
                        UpdateKind::Assistant
                        | UpdateKind::ToolCall
                        | UpdateKind::Thinking
                        | UpdateKind::Plan
                        | UpdateKind::User
                        | UpdateKind::Other => {}
                    }
                    observe(&lua, &hub, &session, &named, &update, &failed);
                }
            });
            if let Some(message) = lock(&failed).clone() {
                let _ = output;
                stop_turn(&hub, id, &jobs, job_run, job_name.as_deref(), &message);
                return;
            }
            match output {
                Ok(output) => {
                    let assistant = lock(&transcript).clone();
                    if assistant.is_empty() {
                        output.assistant
                    } else {
                        assistant
                    }
                }
                Err(error) => {
                    stop_turn(
                        &hub,
                        id,
                        &jobs,
                        job_run,
                        job_name.as_deref(),
                        &error.to_string(),
                    );
                    return;
                }
            }
        }
        Brain::Harn(runtime) => {
            let ask_lua = Arc::clone(&lua);
            let ask_hub = Arc::clone(&hub);
            let project = folder.clone();
            let reply = turn_runtime.block_on(runtime.prompt(
                &effect.text,
                {
                    let failed = Arc::clone(&failed);
                    let transcript = Arc::clone(&transcript);
                    let hub = Arc::clone(&hub);
                    let lua = Arc::clone(&lua);
                    let session = session.clone();
                    let named = agent_name.clone();
                    move |trace| match trace {
                        TurnTrace::Text(text) => {
                            if text.is_empty() {
                                return;
                            }
                            remember_assistant(&transcript, &hub, &text, live);
                            let update = mancer_acp::AgentUpdate::text(UpdateKind::Assistant, text);
                            observe(&lua, &hub, &session, &named, &update, &failed);
                        }
                        TurnTrace::Thinking(text) => {
                            if !live || text.is_empty() {
                                return;
                            }
                            hub.send_event(ServerNotice::Thinking {
                                text: clip(&text, 8_000),
                            });
                        }
                        TurnTrace::Tool(text) => {
                            if text.is_empty() {
                                return;
                            }
                            if live {
                                hub.send_event(ServerNotice::Tool {
                                    id: String::new(),
                                    text: clip(&text, 500),
                                    input: String::new(),
                                    output: String::new(),
                                });
                            }
                            let update = mancer_acp::AgentUpdate::text(UpdateKind::ToolCall, text);
                            observe(&lua, &hub, &session, &named, &update, &failed);
                        }
                    }
                },
                move |ask| tool_decision(&ask_lua, &ask_hub, &project, ask),
            ));
            if let Some(message) = lock(&failed).clone() {
                let _ = reply;
                stop_turn(&hub, id, &jobs, job_run, job_name.as_deref(), &message);
                return;
            }
            match reply {
                Ok(reply) => {
                    if !reply.streamed && !reply.text.is_empty() {
                        remember_assistant(&transcript, &hub, &reply.text, live);
                    }
                    reply.text
                }
                Err(error) => {
                    stop_turn(
                        &hub,
                        id,
                        &jobs,
                        job_run,
                        job_name.as_deref(),
                        &error.to_string(),
                    );
                    return;
                }
            }
        }
    };
    keep_context(
        &porque,
        &turn_runtime,
        &thread,
        &text,
        &body,
        chosen.as_ref(),
    );
    let record = format!("{text}\n{body}");
    let before = memory.writes();
    match lua.finish_turn(session.as_str(), &agent_name, &record, native) {
        Ok(effect) => {
            emit_update(&hub, &effect);
            if memory.writes() != before {
                hub.send_event(ServerNotice::Memory {
                    marker: MemoryMarker::Saved,
                    text: "memory saved".to_string(),
                });
            }
            if let Some(message) = effect.aborted {
                stop_turn(&hub, id, &jobs, job_run, job_name.as_deref(), &message);
                return;
            }
        }
        Err(error) => {
            stop_turn(
                &hub,
                id,
                &jobs,
                job_run,
                job_name.as_deref(),
                &error.to_string(),
            );
            return;
        }
    }
    let title_model = if hub.titles.get(&agent_name, &thread).is_none() {
        Some(current_model(&brain, &turn_runtime))
    } else {
        None
    };
    let reply_text: String = body.chars().take(4_000).collect();
    hub.finish_reply(Ok(TurnReply {
        thread: hub.take_reply_thread(),
        text: reply_text,
    }));
    if let (Some(run), Some(name)) = (job_run, job_name.as_deref()) {
        note_answer(&jobs, &hub, run, &body);
        hub.send_event(ServerNotice::Job {
            id: name.to_string(),
        });
    } else {
        hub.send_result(id, &serde_json::json!({}));
    }
    hub.send_event(ServerNotice::TurnEnded);
    guard.release();
    if let Some(model) = title_model
        && let Some(title) = turn_runtime.block_on(crate::titles::name_message(&model, &text))
    {
        hub.titles.remember(&agent_name, &thread, &title);
    }
}

pub(super) fn remember_assistant(transcript: &Mutex<String>, hub: &Hub, text: &str, live: bool) {
    let mut stored = transcript
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    stored.push_str(text);
    drop(stored);
    if !live {
        return;
    }
    hub.send_event(ServerNotice::Assistant {
        text: clip(text, 8_000),
    });
}

pub(super) fn tool_decision(lua: &Runtime, hub: &Hub, project: &Path, ask: ToolAsk) -> ToolAnswer {
    if desk_owns_mcp(&ask.tool) {
        return ToolAnswer::Allow;
    }
    let Some(kind) = kind_for(&ask.tool, ask.command.as_deref()) else {
        let permission = permission_from_tool(&ask, ToolKind::Execute);
        return match ask_user(lua, hub, permission) {
            Decision::Allow => ToolAnswer::Allow,
            Decision::Deny => ToolAnswer::Deny,
        };
    };
    let permission = permission_from_tool(&ask, kind);
    match decide_permission(lua, hub, project, permission) {
        Decision::Allow => ToolAnswer::Allow,
        Decision::Deny => ToolAnswer::Deny,
    }
}

pub(super) fn permission_from_tool(ask: &ToolAsk, kind: ToolKind) -> PermissionAsk {
    PermissionAsk {
        title: permission_title(ask),
        kind,
        command: ask.command.clone(),
        paths: ask.path.clone().into_iter().collect(),
        allow_id: "allow".to_string(),
        deny_id: "deny".to_string(),
    }
}

pub(super) fn permission_title(ask: &ToolAsk) -> String {
    if ask.detail.is_empty() {
        ask.tool.clone()
    } else {
        format!("{}: {}", ask.tool, ask.detail)
    }
}

pub(super) fn current_model(brain: &Brain, runtime: &Handle) -> String {
    match brain {
        Brain::Acp(agent) => agent.models().map(|list| list.current).unwrap_or_default(),
        Brain::Harn(session) => runtime
            .block_on(session.models())
            .map(|list| list.current)
            .unwrap_or_default(),
    }
}

pub(super) fn kind_for(tool: &str, command: Option<&str>) -> Option<ToolKind> {
    if command.is_some() {
        return Some(ToolKind::Execute);
    }
    match tool {
        "read" | "ls" | "grep" => Some(ToolKind::Read),
        "write" | "apply_patch" | "delete" => Some(ToolKind::Edit),
        "fetch" => Some(ToolKind::Fetch),
        _ => None,
    }
}

pub(super) fn observe(
    lua: &Runtime,
    hub: &Hub,
    session: &SessionId,
    agent: &str,
    update: &mancer_acp::AgentUpdate,
    failed: &Mutex<Option<String>>,
) {
    if failed
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .is_some()
    {
        return;
    }
    match lua.observe_update(session.as_str(), agent, update.kind.as_str(), &update.text) {
        Ok(effect) => {
            emit_update(hub, &effect);
            if let Some(message) = effect.aborted {
                *failed.lock().unwrap_or_else(|poison| poison.into_inner()) = Some(message);
            }
        }
        Err(error) => {
            *failed.lock().unwrap_or_else(|poison| poison.into_inner()) = Some(error.to_string());
        }
    }
}

pub(super) fn emit_notes(hub: &Hub, notes: &[mancer_lua::HookNote]) {
    for note in notes {
        hub.send_event(ServerNotice::Error {
            message: cap(&note.message),
        });
    }
}

pub(super) fn emit_update(hub: &Hub, effect: &UpdateEffect) {
    emit_notes(hub, &effect.notes);
}

pub(super) fn ensure_open_thread(brain: &Brain, turn_runtime: &Handle) -> Result<String, String> {
    match brain {
        Brain::Acp(agent) => agent.ensure_thread().map_err(|error| error.to_string()),
        Brain::Harn(session) => turn_runtime
            .block_on(session.ensure_thread())
            .map_err(|error| error.to_string()),
    }
}

pub(super) fn open_job_thread(
    brain: &Brain,
    turn_runtime: &Handle,
    folder: &Path,
) -> Result<String, String> {
    match brain {
        Brain::Acp(agent) => agent
            .open(None, folder)
            .map(|opened| opened.id)
            .map_err(|error| error.to_string()),
        Brain::Harn(session) => turn_runtime
            .block_on(session.ensure_thread())
            .map_err(|error| error.to_string()),
    }
}

pub(super) fn note_answer(jobs: &JobHost, hub: &Hub, run: u64, body: &str) {
    if let Err(error) = jobs.answer(run, body) {
        hub.send_event(ServerNotice::Error {
            message: cap(&error),
        });
    }
}

pub(super) fn stop_turn(
    hub: &Hub,
    id: u64,
    jobs: &JobHost,
    run: Option<u64>,
    name: Option<&str>,
    message: &str,
) {
    hub.finish_reply(Err(message.to_string()));
    if let (Some(run), Some(name)) = (run, name) {
        note_answer(jobs, hub, run, message);
        hub.send_event(ServerNotice::Job {
            id: name.to_string(),
        });
        hub.send_event(ServerNotice::Error {
            message: cap(message),
        });
        hub.send_event(ServerNotice::TurnEnded);
        return;
    }
    hub.send_event(ServerNotice::Error {
        message: cap(message),
    });
    hub.send_event(ServerNotice::TurnEnded);
    hub.send_error(Some(id), CODE_TURN, "the turn failed");
}

pub(super) struct TurnGuard<'a> {
    hub: &'a Hub,
    hold: bool,
}

impl<'a> TurnGuard<'a> {
    fn new(hub: &'a Hub) -> Self {
        Self { hub, hold: true }
    }

    fn release(&mut self) {
        if self.hold {
            self.hold = false;
            self.hub.end_turn();
        }
    }
}

impl Drop for TurnGuard<'_> {
    fn drop(&mut self) {
        self.release();
    }
}
