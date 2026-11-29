//! Concurrent turn execution across `Agent`, `Bot`, and `Chief` sources.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use harn::runtime::{ToolAnswer, ToolAsk, TurnTrace};
use mancer_acp::{PermissionAsk, UpdateKind};
use mancer_lua::{InMemoryStore, Reload, Runtime, UpdateEffect};
use mancer_protocol::{
    BotId, CODE_TURN, Decision, MemoryMarker, RequestSource, ServerNotice, ToolKind, TurnSource,
    cap,
};
use porque::turn::TurnContextPacket;
use porque::{AgentScope, AppState};
use tokio::runtime::Handle;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::agents::Brain;
use crate::bots::BotHost;
use crate::chief::ChiefHost;
use crate::jobs::JobHost;

use super::approvals::{ApprovalSpec, DEFAULT_APPROVAL_TTL, block_on_safe, decide_permission};
use super::hub::{ConnId, Hub, TurnReply, clip, clip_bytes, lock};

pub(super) const DYNAMIC_PROMPT_BYTES: usize = 64 * 1024;

pub(super) enum TurnExec {
    Agent {
        brain: Arc<Brain>,
        agent_name: String,
        thread_id: String,
        folder: PathBuf,
    },
    Bot {
        bots: Arc<BotHost>,
        bot_id: BotId,
        thread_id: String,
        folder: Option<PathBuf>,
        unattended: bool,
    },
    Chief {
        chief: Arc<ChiefHost>,
        thread_id: String,
        folder: Option<PathBuf>,
        unattended: bool,
    },
}

pub(super) struct TurnJob {
    pub(super) id: u64,
    pub(super) conn_id: Option<ConnId>,
    pub(super) source: TurnSource,
    pub(super) text: String,
    pub(super) lua: Arc<Runtime>,
    pub(super) memory: Arc<InMemoryStore>,
    pub(super) porque: Option<Arc<AppState>>,
    pub(super) turn_runtime: Handle,
    pub(super) job_run: Option<u64>,
    pub(super) job_name: Option<String>,
    pub(super) jobs: Arc<JobHost>,
    pub(super) live: bool,
    pub(super) reply_tx: Option<oneshot::Sender<Result<TurnReply, String>>>,
    pub(super) cancel: CancellationToken,
    pub(super) exec: TurnExec,
}

#[cfg(test)]
pub(super) fn choose_context(
    state: &Option<Arc<AppState>>,
    runtime: &Handle,
    memory: &InMemoryStore,
    turn_key: &str,
    source: &TurnSource,
    text: &str,
    native: bool,
) -> Option<TurnContextPacket> {
    block_on_safe(
        runtime,
        choose_context_async(state, memory, turn_key, source, text, native),
    )
}

pub(super) async fn choose_context_async(
    state: &Option<Arc<AppState>>,
    memory: &InMemoryStore,
    turn_key: &str,
    source: &TurnSource,
    text: &str,
    native: bool,
) -> Option<TurnContextPacket> {
    if native {
        return None;
    }
    let state = state.as_ref()?;
    let packet = crate::porque::choose(state, &AgentScope::Owner, source, text).await?;
    if let Some(markdown) = dynamic_context(&packet.dynamic_prompt_md) {
        memory.prime(turn_key, &markdown);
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

pub(super) fn spawn_turn_task(hub: Arc<Hub>, job: TurnJob) {
    tokio::spawn(async move {
        run_turn_async(hub, job).await;
    });
}

async fn run_turn_async(hub: Arc<Hub>, job: TurnJob) {
    let TurnJob {
        id,
        conn_id,
        source,
        text,
        lua,
        memory,
        porque,
        turn_runtime,
        job_run,
        job_name,
        jobs,
        live,
        mut reply_tx,
        cancel,
        exec,
    } = job;

    let mut guard = TurnSourceGuard::new(&hub, source.clone());
    if live && !text.is_empty() {
        hub.send_event(ServerNotice::TurnStarted {
            source: source.clone(),
            text: text.chars().take(8_000).collect(),
        });
    }
    let turn_seq = hub.next_turn_id();
    let turn_key = format!("{}:{turn_seq}", crate::porque::source_key(&source));
    let native = !matches!(source, TurnSource::Agent { .. });
    let actor = actor_name(&source);

    let chosen = choose_context_async(&porque, &memory, &turn_key, &source, &text, native).await;
    if let Ok(Reload::Failed(message)) = lua.reload_if_changed() {
        hub.send_event(ServerNotice::Error {
            source: Some(source.clone()),
            message: cap(&message),
        });
    }

    let effect = match lua.prepare_prompt(&turn_key, &text, &actor, native) {
        Ok(effect) => effect,
        Err(error) => {
            fail_turn(
                &hub,
                conn_id,
                id,
                &source,
                &jobs,
                job_run,
                job_name.as_deref(),
                &mut reply_tx,
                &error.to_string(),
            );
            return;
        }
    };
    emit_notes(&hub, &source, &effect.notes);
    if let Some(message) = effect.aborted {
        fail_turn(
            &hub,
            conn_id,
            id,
            &source,
            &jobs,
            job_run,
            job_name.as_deref(),
            &mut reply_tx,
            &message,
        );
        return;
    }
    if effect.injected && live {
        hub.send_event(ServerNotice::Memory {
            source: source.clone(),
            marker: MemoryMarker::Injected,
            text: "memory injected".to_string(),
        });
    }

    let title_target = match &exec {
        TurnExec::Agent {
            brain,
            agent_name,
            thread_id,
            ..
        } if hub.titles.get(agent_name, thread_id).is_none() => {
            let model = current_model_async(brain).await;
            Some((agent_name.clone(), thread_id.clone(), model))
        }
        _ => None,
    };

    let outcome = match exec {
        TurnExec::Agent {
            brain,
            agent_name,
            thread_id,
            folder,
        } => {
            brain.set_thread_id(&thread_id);
            run_agent_exec(
                &hub,
                &lua,
                &turn_runtime,
                &source,
                &turn_key,
                &agent_name,
                &thread_id,
                &folder,
                &brain,
                &effect.text,
                live,
                cancel,
            )
            .await
        }
        TurnExec::Bot {
            bots,
            bot_id,
            thread_id,
            folder,
            unattended,
        } => {
            let (done_tx, done_rx) = oneshot::channel::<()>();
            let cancel_bots = Arc::clone(&bots);
            let cancel_bid = bot_id.clone();
            let cancel_tok = cancel.clone();
            tokio::spawn(async move {
                tokio::select! {
                    () = cancel_tok.cancelled() => {
                        let _ = cancel_bots.cancel_turn(&cancel_bid).await;
                    }
                    _ = done_rx => {}
                }
            });
            let res = bots
                .run_prompt(
                    &bot_id,
                    &thread_id,
                    &effect.text,
                    folder.as_deref(),
                    unattended,
                )
                .await;
            let _ = done_tx.send(());
            res
        }
        TurnExec::Chief {
            chief,
            thread_id,
            folder,
            unattended,
        } => {
            chief
                .run_prompt(
                    &thread_id,
                    &effect.text,
                    folder.as_deref(),
                    unattended,
                    cancel,
                )
                .await
        }
    };

    let body = match outcome {
        Ok(body) => body,
        Err(message) => {
            fail_turn(
                &hub,
                conn_id,
                id,
                &source,
                &jobs,
                job_run,
                job_name.as_deref(),
                &mut reply_tx,
                &message,
            );
            return;
        }
    };

    if !native && let (Some(state), Some(pkt)) = (&porque, chosen.as_ref()) {
        let _ = crate::porque::store(
            state,
            &AgentScope::Owner,
            "mancerd",
            &source,
            &text,
            &body,
            pkt,
        )
        .await;
    }

    let record = format!("{text}\n{body}");
    let before = memory.writes();
    match lua.finish_turn(&turn_key, &actor, &record, native) {
        Ok(finish_effect) => {
            emit_update(&hub, &source, &finish_effect);
            if memory.writes() != before {
                hub.send_event(ServerNotice::Memory {
                    source: source.clone(),
                    marker: MemoryMarker::Saved,
                    text: "memory saved".to_string(),
                });
            }
            if let Some(message) = finish_effect.aborted {
                fail_turn(
                    &hub,
                    conn_id,
                    id,
                    &source,
                    &jobs,
                    job_run,
                    job_name.as_deref(),
                    &mut reply_tx,
                    &message,
                );
                return;
            }
        }
        Err(error) => {
            fail_turn(
                &hub,
                conn_id,
                id,
                &source,
                &jobs,
                job_run,
                job_name.as_deref(),
                &mut reply_tx,
                &error.to_string(),
            );
            return;
        }
    }

    if let Some(tx) = reply_tx.take() {
        let reply_text: String = body.chars().take(4_000).collect();
        let _ = tx.send(Ok(TurnReply {
            thread: source.thread_id().to_string(),
            text: reply_text,
        }));
    }

    if let (Some(run), Some(name)) = (job_run, job_name.as_deref()) {
        note_answer(&jobs, &hub, &source, run, &body);
        hub.send_event(ServerNotice::Job {
            id: name.to_string(),
        });
    } else if let Some(cid) = conn_id {
        hub.send_result(cid, id, &serde_json::json!({}));
    }

    hub.send_event(ServerNotice::TurnEnded {
        source: source.clone(),
    });
    guard.release();

    if let Some((agent_name, thread_id, model)) = title_target
        && let Some(title) = crate::titles::name_message(&model, &text).await
    {
        hub.titles.remember(&agent_name, &thread_id, &title);
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_agent_exec(
    hub: &Arc<Hub>,
    lua: &Arc<Runtime>,
    turn_runtime: &Handle,
    source: &TurnSource,
    turn_key: &str,
    agent_name: &str,
    thread_id: &str,
    folder: &Path,
    brain: &Brain,
    prompt_text: &str,
    live: bool,
    cancel: CancellationToken,
) -> Result<String, String> {
    let failed = Arc::new(Mutex::new(None));
    let transcript = Arc::new(Mutex::new(String::new()));

    match brain {
        Brain::Acp { handle, .. } => {
            hub.set_acp_cancel(source, handle.clone(), thread_id.to_string());
            let prompt = if handle.needs_system_fallback() {
                mancer_acp::wrap_system(&handle.system_text(), prompt_text)
            } else {
                prompt_text.to_string()
            };
            let update_failed = Arc::clone(&failed);
            let update_transcript = Arc::clone(&transcript);
            let update_hub = Arc::clone(hub);
            let update_lua = Arc::clone(lua);
            let update_source = source.clone();
            let update_key = turn_key.to_string();
            let update_agent = agent_name.to_string();

            let mut prompt_fut = Box::pin(handle.prompt_async(&prompt, move |update| {
                match update.kind {
                    UpdateKind::Assistant if !update.text.is_empty() => {
                        remember_assistant(
                            &update_transcript,
                            &update_hub,
                            &update_source,
                            &update.text,
                            live,
                        );
                    }
                    UpdateKind::ToolCall
                        if live
                            && (!update.text.is_empty()
                                || !update.tool_input.is_empty()
                                || !update.tool_output.is_empty()) =>
                    {
                        update_hub.send_event(ServerNotice::Tool {
                            source: update_source.clone(),
                            id: update.tool_id.clone(),
                            text: clip(&update.text, 500),
                            input: update.tool_input.clone(),
                            output: update.tool_output.clone(),
                        });
                    }
                    UpdateKind::Thinking if live && !update.text.is_empty() => {
                        update_hub.send_event(ServerNotice::Thinking {
                            source: update_source.clone(),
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
                observe(
                    &update_lua,
                    &update_hub,
                    &update_source,
                    &update_key,
                    &update_agent,
                    &update,
                    &update_failed,
                );
            }));

            let output = tokio::select! {
                biased;
                () = cancel.cancelled() => {
                    let _ = handle.cancel_turn(Some(thread_id)).await;
                    match tokio::time::timeout(Duration::from_secs(2), &mut prompt_fut).await {
                        Ok(Ok(out)) => Ok(out),
                        Ok(Err(err)) => Err(err.to_string()),
                        Err(_) => Err("the turn was cancelled".to_string()),
                    }
                }
                res = &mut prompt_fut => res.map_err(|err| err.to_string()),
            }?;

            if let Some(message) = lock(&failed).clone() {
                return Err(message);
            }
            let assistant = lock(&transcript).clone();
            if assistant.is_empty() {
                Ok(output.assistant)
            } else {
                Ok(assistant)
            }
        }
        Brain::Harn(session) => {
            let ask_lua = Arc::clone(lua);
            let ask_hub = Arc::clone(hub);
            let ask_handle = turn_runtime.clone();
            let ask_source = RequestSource::from(source.clone());
            let project = folder.to_path_buf();

            let update_failed = Arc::clone(&failed);
            let update_transcript = Arc::clone(&transcript);
            let update_hub = Arc::clone(hub);
            let update_lua = Arc::clone(lua);
            let update_source = source.clone();
            let update_key = turn_key.to_string();
            let update_agent = agent_name.to_string();

            let prompt_fut = session.prompt(
                prompt_text,
                move |trace| match trace {
                    TurnTrace::Text(text) => {
                        if text.is_empty() {
                            return;
                        }
                        remember_assistant(
                            &update_transcript,
                            &update_hub,
                            &update_source,
                            &text,
                            live,
                        );
                        let update = mancer_acp::AgentUpdate::text(UpdateKind::Assistant, text);
                        observe(
                            &update_lua,
                            &update_hub,
                            &update_source,
                            &update_key,
                            &update_agent,
                            &update,
                            &update_failed,
                        );
                    }
                    TurnTrace::Thinking(text) => {
                        if !live || text.is_empty() {
                            return;
                        }
                        update_hub.send_event(ServerNotice::Thinking {
                            source: update_source.clone(),
                            text: clip(&text, 8_000),
                        });
                    }
                    TurnTrace::Tool(text) => {
                        if text.is_empty() {
                            return;
                        }
                        if live {
                            update_hub.send_event(ServerNotice::Tool {
                                source: update_source.clone(),
                                id: String::new(),
                                text: clip(&text, 500),
                                input: String::new(),
                                output: String::new(),
                            });
                        }
                        let update = mancer_acp::AgentUpdate::text(UpdateKind::ToolCall, text);
                        observe(
                            &update_lua,
                            &update_hub,
                            &update_source,
                            &update_key,
                            &update_agent,
                            &update,
                            &update_failed,
                        );
                    }
                },
                move |ask| {
                    tool_decision(
                        &ask_lua,
                        &ask_hub,
                        &ask_handle,
                        ask_source.clone(),
                        &project,
                        ask,
                    )
                },
            );

            let reply = tokio::select! {
                biased;
                () = cancel.cancelled() => return Err("the turn was cancelled".to_string()),
                res = prompt_fut => res.map_err(|err| err.to_string())?,
            };

            if let Some(message) = lock(&failed).clone() {
                return Err(message);
            }
            if !reply.streamed && !reply.text.is_empty() {
                remember_assistant(&transcript, hub, source, &reply.text, live);
            }
            Ok(reply.text)
        }
    }
}

fn actor_name(source: &TurnSource) -> String {
    match source {
        TurnSource::Agent { agent, .. } => agent.clone(),
        TurnSource::Bot { bot_id, .. } => format!("bot:{bot_id}"),
        TurnSource::Chief { .. } => "chief".to_string(),
    }
}

fn remember_assistant(
    transcript: &Mutex<String>,
    hub: &Hub,
    source: &TurnSource,
    text: &str,
    live: bool,
) {
    let mut stored = lock(transcript);
    stored.push_str(text);
    drop(stored);
    if !live {
        return;
    }
    hub.send_event(ServerNotice::Assistant {
        source: source.clone(),
        text: clip(text, 8_000),
    });
}

pub(super) fn tool_decision(
    lua: &Runtime,
    hub: &Arc<Hub>,
    handle: &Handle,
    source: RequestSource,
    project: &Path,
    ask: ToolAsk,
) -> ToolAnswer {
    if super::approvals::desk_owns_mcp(&ask.tool) {
        return ToolAnswer::Allow;
    }
    let Some(kind) = kind_for(&ask.tool, ask.command.as_deref()) else {
        let permission = permission_from_tool(&ask, ToolKind::Execute);
        let spec = ApprovalSpec::from_acp(source, project, &permission);
        let (timeout, unanswered) = match lua.permission_wait() {
            Ok((wait, default_decision)) => (Some(wait), default_decision),
            Err(_) => (Some(DEFAULT_APPROVAL_TTL), Decision::Deny),
        };
        return match block_on_safe(
            handle,
            hub.request_approval_async(spec, timeout, unanswered),
        ) {
            Decision::Allow | Decision::AllowAlways => ToolAnswer::Allow,
            Decision::Deny => ToolAnswer::Deny,
        };
    };
    let permission = permission_from_tool(&ask, kind);
    match decide_permission(lua, hub, handle, source, project, permission) {
        Decision::Allow | Decision::AllowAlways => ToolAnswer::Allow,
        Decision::Deny => ToolAnswer::Deny,
    }
}

pub(super) fn permission_from_tool(ask: &ToolAsk, kind: ToolKind) -> PermissionAsk {
    PermissionAsk {
        title: permission_title(ask),
        kind,
        command: ask.command.clone(),
        paths: ask.path.clone().into_iter().collect(),
        input: String::new(),
        allow_once_id: "allow".to_string(),
        allow_always_id: "allow_always".to_string(),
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

async fn current_model_async(brain: &Brain) -> String {
    match brain {
        Brain::Acp { handle, .. } => handle
            .models_async()
            .await
            .map(|list| list.current)
            .unwrap_or_default(),
        Brain::Harn(session) => session
            .models()
            .await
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

fn observe(
    lua: &Runtime,
    hub: &Hub,
    source: &TurnSource,
    turn_key: &str,
    actor: &str,
    update: &mancer_acp::AgentUpdate,
    failed: &Mutex<Option<String>>,
) {
    if lock(failed).is_some() {
        return;
    }
    match lua.observe_update(turn_key, actor, update.kind.as_str(), &update.text) {
        Ok(effect) => {
            emit_update(hub, source, &effect);
            if let Some(message) = effect.aborted {
                *lock(failed) = Some(message);
            }
        }
        Err(error) => {
            *lock(failed) = Some(error.to_string());
        }
    }
}

fn emit_notes(hub: &Hub, source: &TurnSource, notes: &[mancer_lua::HookNote]) {
    for note in notes {
        hub.send_event(ServerNotice::Error {
            source: Some(source.clone()),
            message: cap(&note.message),
        });
    }
}

fn emit_update(hub: &Hub, source: &TurnSource, effect: &UpdateEffect) {
    emit_notes(hub, source, &effect.notes);
}

pub(super) async fn open_job_thread_async(brain: &Brain, folder: &Path) -> Result<String, String> {
    match brain {
        Brain::Acp { handle, .. } => handle
            .open_async(None, folder)
            .await
            .map(|opened| opened.id)
            .map_err(|error| error.to_string()),
        Brain::Harn(session) => session
            .ensure_thread()
            .await
            .map_err(|error| error.to_string()),
    }
}

pub(super) fn note_answer(jobs: &JobHost, hub: &Hub, source: &TurnSource, run: u64, body: &str) {
    if let Err(error) = jobs.answer(run, body) {
        hub.send_event(ServerNotice::Error {
            source: Some(source.clone()),
            message: cap(&error),
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn fail_turn(
    hub: &Hub,
    conn_id: Option<ConnId>,
    id: u64,
    source: &TurnSource,
    jobs: &JobHost,
    run: Option<u64>,
    name: Option<&str>,
    reply_tx: &mut Option<oneshot::Sender<Result<TurnReply, String>>>,
    message: &str,
) {
    if let Some(tx) = reply_tx.take() {
        let _ = tx.send(Err(message.to_string()));
    }
    if let (Some(run), Some(name)) = (run, name) {
        note_answer(jobs, hub, source, run, message);
        hub.send_event(ServerNotice::Job {
            id: name.to_string(),
        });
        hub.send_event(ServerNotice::Error {
            source: Some(source.clone()),
            message: cap(message),
        });
        hub.send_event(ServerNotice::TurnEnded {
            source: source.clone(),
        });
        return;
    }
    hub.send_event(ServerNotice::Error {
        source: Some(source.clone()),
        message: cap(message),
    });
    hub.send_event(ServerNotice::TurnEnded {
        source: source.clone(),
    });
    if let Some(cid) = conn_id {
        hub.send_error(cid, Some(id), CODE_TURN, "the turn failed");
    }
}

struct TurnSourceGuard<'a> {
    hub: &'a Hub,
    source: TurnSource,
    active: bool,
}

impl<'a> TurnSourceGuard<'a> {
    fn new(hub: &'a Hub, source: TurnSource) -> Self {
        Self {
            hub,
            source,
            active: true,
        }
    }

    fn release(&mut self) {
        if self.active {
            self.active = false;
            self.hub.end_turn_source(&self.source);
        }
    }
}

impl Drop for TurnSourceGuard<'_> {
    fn drop(&mut self) {
        self.release();
    }
}
