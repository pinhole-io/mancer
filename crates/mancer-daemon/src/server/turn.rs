//! Concurrent turn execution across `Agent`, `Bot`, and `Chief` sources.

use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use harn::runtime::{ToolAnswer, ToolAsk, TurnTrace};
use mancer_acp::{PermissionAsk, UpdateKind};
use mancer_lua::{
    EventPayload, HookScope, InMemoryStore, Reload, Runtime, TurnEnd, UpdateEffect, UpdateInput,
};
use mancer_protocol::{
    BotId, CODE_TURN, Decision, FileChange, LogKind, MAX_LOG_TEXT, MAX_PLAN_BODY, MAX_PLAN_TITLE,
    MemoryMarker, PlanStep, RequestSource, ServerNotice, ToolKind, TurnSource, cap, clip_plan_text,
    valid_workspace_path,
};
use porque::turn::TurnContextPacket;
use porque::{AgentScope, AppState};
use tokio::runtime::Handle;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::agents::{Brain, Roster};
use crate::bots::BotHost;
use crate::chief::ChiefHost;
use crate::jobs::JobHost;

use super::approvals::{ApprovalSpec, block_on_safe, decide_permission};
use super::hub::{ConnId, Hub, TurnReply, clip, clip_bytes, lock};

pub(super) const DYNAMIC_PROMPT_BYTES: usize = 64 * 1024;
/// Harn rejects a submit prompt longer than this with `invalid field`.
pub(super) const HARN_SUBMIT_BYTES: usize = 16 * 1024;

pub(super) enum TurnExec {
    Agent {
        roster: Arc<Mutex<Roster>>,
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
        resume_user: Option<u32>,
    },
    Chief {
        chief: Arc<ChiefHost>,
        thread_id: String,
        folder: Option<PathBuf>,
        unattended: bool,
        resume_user: Option<u32>,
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

fn send_plan(
    hub: &Hub,
    source: TurnSource,
    entries: Vec<PlanStep>,
    title: &str,
    body: &str,
    replace_body: bool,
    replace_steps: bool,
) {
    hub.send_event(ServerNotice::Plan {
        source,
        entries: PlanStep::bound(entries),
        title: clip_plan_text(title, MAX_PLAN_TITLE),
        body: clip_plan_text(body, MAX_PLAN_BODY),
        replace_body,
        replace_steps,
    });
}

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

/// Keep a Harn submit inside the byte limit. The user request stays whole.
///
/// The memory block is a retrieved reference. It can shrink. The request cannot.
pub(super) fn fit_harn_prompt(prompt: &str) -> Result<String, &'static str> {
    if prompt.as_bytes().contains(&0) {
        return Err("the prompt contains an invalid character");
    }
    if prompt.len() <= HARN_SUBMIT_BYTES {
        return Ok(prompt.to_string());
    }
    let user = mancer_protocol::visible_user_text(prompt);
    if user.len() > HARN_SUBMIT_BYTES {
        return Err("the request is too large for the agent");
    }
    let Some(head) = prompt.strip_suffix(user.as_str()) else {
        return Err("the prompt is too large for the agent");
    };
    let Some(open_at) = head.find(mancer_acp::MEMORY_OPEN) else {
        return Err("the prompt is too large for the agent");
    };
    let close_rel = head[open_at..]
        .find(mancer_acp::MEMORY_CLOSE)
        .ok_or("the prompt is too large for the agent")?;
    let close_at = open_at + close_rel;
    let system = &head[..open_at];
    let body_start = open_at + mancer_acp::MEMORY_OPEN.len();
    let body = &head[body_start..close_at];
    let suffix = &head[close_at + mancer_acp::MEMORY_CLOSE.len()..];
    let fixed = system.len()
        + mancer_acp::MEMORY_OPEN.len()
        + mancer_acp::MEMORY_CLOSE.len()
        + suffix.len()
        + user.len();
    if fixed > HARN_SUBMIT_BYTES {
        return drop_memory(system, suffix, &user);
    }
    let kept = clip_bytes(body, HARN_SUBMIT_BYTES - fixed);
    let fitted = format!(
        "{system}{open}{kept}{close}{suffix}{user}",
        open = mancer_acp::MEMORY_OPEN,
        close = mancer_acp::MEMORY_CLOSE,
    );
    if fitted.len() > HARN_SUBMIT_BYTES {
        return Err("the prompt is too large for the agent");
    }
    Ok(fitted)
}

fn drop_memory(system: &str, suffix: &str, user: &str) -> Result<String, &'static str> {
    let fitted = format!("{system}{user}");
    if fitted.len() <= HARN_SUBMIT_BYTES {
        return Ok(fitted);
    }
    let fitted = format!("{system}{suffix}{user}");
    if fitted.len() <= HARN_SUBMIT_BYTES {
        Ok(fitted)
    } else {
        Err("the prompt is too large for the agent")
    }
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
    match lua.reload_if_changed() {
        Ok(Reload::Failed(message)) => {
            hub.send_event(ServerNotice::Error {
                source: Some(source.clone()),
                message: cap(&message),
            });
            hub.send_event(crate::server::lua_config_event(vec![message]));
        }
        Ok(Reload::Applied) => {
            if let Ok(config) = lua.worktrees() {
                crate::worktree::set_settings(config);
            }
            if let Ok(issues) = lua.config_issues() {
                hub.send_event(crate::server::lua_config_event(issues));
            }
        }
        Ok(Reload::Same) | Err(_) => {}
    }

    let (project, unattended, thread_id) = hook_fields(&exec, job_run.is_some());
    let scope = HookScope {
        session: turn_key.clone(),
        agent: actor.clone(),
        native_memory: native,
        source: source_name(&source),
        thread_id,
        project,
        unattended,
    };
    let effect = match lua.prepare_scoped(&scope, &text) {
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
            roster,
            brain,
            agent_name,
            thread_id,
            folder,
        } => {
            let record_acp = matches!(brain.as_ref(), Brain::Acp { .. });
            brain.set_thread_id(&thread_id);
            let log = crate::agents::logs(&roster);
            let res = run_agent_exec(
                &hub,
                &lua,
                &turn_runtime,
                &source,
                &scope,
                &turn_key,
                &agent_name,
                &thread_id,
                &folder,
                &log,
                &brain,
                &effect.text,
                live,
                cancel,
            )
            .await;
            if record_acp && let Ok(body) = &res {
                crate::agents::note_completed_turn(&roster, &agent_name, &thread_id, &text, body);
            }
            res
        }
        TurnExec::Bot {
            bots,
            bot_id,
            thread_id,
            folder,
            unattended,
            resume_user,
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
                    resume_user,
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
            resume_user,
        } => {
            chief
                .run_prompt(
                    &thread_id,
                    &effect.text,
                    folder.as_deref(),
                    unattended,
                    resume_user,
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
    match lua.finish_scoped(TurnEnd {
        scope: scope.clone(),
        transcript: record,
        prompt: text.clone(),
        reply: body.clone(),
        ok: true,
    }) {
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
    note_turn(&hub, &source, true, "");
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
    scope: &HookScope,
    _turn_key: &str,
    _agent_name: &str,
    thread_id: &str,
    folder: &Path,
    log: &crate::thread_log::ThreadLog,
    brain: &Brain,
    prompt_text: &str,
    live: bool,
    cancel: CancellationToken,
) -> Result<String, String> {
    let harn_limit = matches!(brain, Brain::Harn(_)) || _agent_name == "harn";
    let prompt_text = if harn_limit {
        fit_harn_prompt(prompt_text).map_err(str::to_string)?
    } else {
        prompt_text.to_string()
    };
    let prompt_text = prompt_text.as_str();
    let failed = Arc::new(Mutex::new(None));
    let transcript = Arc::new(Mutex::new(String::new()));
    let after_tool = Arc::new(Mutex::new(false));
    let turn_log = TurnLog::open(log, _agent_name, thread_id, folder, prompt_text);

    match brain {
        Brain::Acp { handle, .. } => {
            hub.set_acp_cancel(source, handle.clone(), thread_id.to_string());
            let prompt = if handle.needs_system_fallback() {
                mancer_acp::wrap_system(&handle.system_text(), prompt_text)
            } else {
                prompt_text.to_string()
            };
            let prompt = if harn_limit {
                fit_harn_prompt(&prompt).map_err(str::to_string)?
            } else {
                prompt
            };
            let update_failed = Arc::clone(&failed);
            let update_transcript = Arc::clone(&transcript);
            let update_after_tool = Arc::clone(&after_tool);
            let update_hub = Arc::clone(hub);
            let update_lua = Arc::clone(lua);
            let update_source = source.clone();
            let update_scope = scope.clone();
            let update_log = turn_log.clone();
            let update_folder = folder.to_path_buf();

            let mut prompt_fut = Box::pin(handle.prompt_async(&prompt, move |update| {
                let shown = observe(
                    &update_lua,
                    &update_hub,
                    &update_source,
                    &update_scope,
                    &update,
                    &update_failed,
                );
                match update.kind {
                    UpdateKind::Assistant if !shown.is_empty() => {
                        remember_assistant(
                            &update_transcript,
                            &update_after_tool,
                            &update_hub,
                            &update_source,
                            &shown,
                            live,
                        );
                        update_log.push(LogKind::Assistant, &shown);
                    }
                    UpdateKind::ToolCall
                        if live
                            && (!shown.is_empty()
                                || !update.tool_input.is_empty()
                                || !update.tool_output.is_empty()
                                || !update.changes.is_empty()) =>
                    {
                        *lock(&update_after_tool) = true;
                        let changes = placed_changes(&update_folder, &update.changes);
                        update_hub.send_event(ServerNotice::Tool {
                            source: update_source.clone(),
                            id: update.tool_id.clone(),
                            text: clip(&shown, 500),
                            input: update.tool_input.clone(),
                            output: update.tool_output.clone(),
                            changes: changes.clone(),
                        });
                        update_log.tool(
                            &shown,
                            &update.tool_id,
                            &update.tool_input,
                            &update.tool_output,
                            &changes,
                        );
                    }
                    UpdateKind::Thinking if live && !shown.is_empty() => {
                        update_hub.send_event(ServerNotice::Thinking {
                            source: update_source.clone(),
                            text: clip(&shown, 8_000),
                        });
                        update_log.push(LogKind::Thinking, &shown);
                    }
                    UpdateKind::Plan => {
                        send_plan(
                            &update_hub,
                            update_source.clone(),
                            update.plan.clone(),
                            &update.plan_title,
                            &update.plan_body,
                            update.replace_body,
                            update.replace_steps,
                        );
                    }
                    UpdateKind::Usage => {
                        if let Some(usage) = update.usage
                            && usage.size > 0
                        {
                            update_hub.send_event(ServerNotice::Usage {
                                source: update_source.clone(),
                                used: usage.used,
                                size: usage.size,
                                prompt: usage.prompt,
                                cached: usage.cached,
                            });
                        }
                    }
                    UpdateKind::ToolCall => {
                        *lock(&update_after_tool) = true;
                    }
                    UpdateKind::Assistant
                    | UpdateKind::Thinking
                    | UpdateKind::User
                    | UpdateKind::Other => {}
                }
                if !update.plan_body.is_empty() && update.kind != UpdateKind::Plan {
                    send_plan(
                        &update_hub,
                        update_source.clone(),
                        update.plan.clone(),
                        &update.plan_title,
                        &update.plan_body,
                        false,
                        false,
                    );
                }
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
            let update_after_tool = Arc::clone(&after_tool);
            let update_hub = Arc::clone(hub);
            let update_lua = Arc::clone(lua);
            let update_source = source.clone();
            let update_scope = scope.clone();
            let update_log = turn_log.clone();

            let prompt_fut = session.prompt(
                prompt_text,
                move |trace| match trace {
                    TurnTrace::Text(text) => {
                        if text.is_empty() {
                            return;
                        }
                        let update = mancer_acp::AgentUpdate::text(UpdateKind::Assistant, text);
                        let shown = observe(
                            &update_lua,
                            &update_hub,
                            &update_source,
                            &update_scope,
                            &update,
                            &update_failed,
                        );
                        if shown.is_empty() {
                            return;
                        }
                        remember_assistant(
                            &update_transcript,
                            &update_after_tool,
                            &update_hub,
                            &update_source,
                            &shown,
                            live,
                        );
                        update_log.push(LogKind::Assistant, &shown);
                    }
                    TurnTrace::Thinking(text) => {
                        if text.is_empty() {
                            return;
                        }
                        let update = mancer_acp::AgentUpdate::text(UpdateKind::Thinking, text);
                        let shown = observe(
                            &update_lua,
                            &update_hub,
                            &update_source,
                            &update_scope,
                            &update,
                            &update_failed,
                        );
                        if shown.is_empty() {
                            return;
                        }
                        update_log.push(LogKind::Thinking, &shown);
                        if !live {
                            return;
                        }
                        update_hub.send_event(ServerNotice::Thinking {
                            source: update_source.clone(),
                            text: clip(&shown, 8_000),
                        });
                    }
                    TurnTrace::Plan(draw) => {
                        let entries = draw
                            .steps
                            .into_iter()
                            .map(|step| PlanStep {
                                content: step.content,
                                priority: step.priority,
                                status: step.status,
                            })
                            .collect();
                        send_plan(
                            &update_hub,
                            update_source.clone(),
                            entries,
                            &draw.title,
                            &draw.body,
                            false,
                            false,
                        );
                    }
                    TurnTrace::Usage {
                        used,
                        size,
                        prompt,
                        cached,
                    } => {
                        if live && size > 0 {
                            update_hub.send_event(ServerNotice::Usage {
                                source: update_source.clone(),
                                used,
                                size,
                                prompt,
                                cached,
                            });
                        }
                    }
                    TurnTrace::Tool(text) => {
                        *lock(&update_after_tool) = true;
                        if text.is_empty() {
                            return;
                        }
                        let update = mancer_acp::AgentUpdate::text(UpdateKind::ToolCall, text);
                        let shown = observe(
                            &update_lua,
                            &update_hub,
                            &update_source,
                            &update_scope,
                            &update,
                            &update_failed,
                        );
                        if shown.is_empty() {
                            return;
                        }
                        update_log.tool(&shown, "", "", "", &[]);
                        if !live {
                            return;
                        }
                        update_hub.send_event(ServerNotice::Tool {
                            source: update_source.clone(),
                            id: String::new(),
                            text: clip(&shown, 500),
                            input: String::new(),
                            output: String::new(),
                            changes: Vec::new(),
                        });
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
                remember_assistant(&transcript, &after_tool, hub, source, &reply.text, live);
            }
            Ok(reply.text)
        }
    }
}

const MAX_CHECKPOINTS: u32 = 32;

#[derive(Clone)]
struct TurnLog {
    state: Arc<Mutex<TurnState>>,
}

struct TurnState {
    log: crate::thread_log::ThreadLog,
    agent: String,
    thread_id: String,
    folder: PathBuf,
    review_id: String,
    pending_kind: Option<LogKind>,
    pending: String,
    checkpoints: u32,
    finished: bool,
}

impl TurnLog {
    fn open(
        log: &crate::thread_log::ThreadLog,
        agent: &str,
        thread_id: &str,
        folder: &Path,
        prompt: &str,
    ) -> Self {
        let review_id = crate::review::worktree_id(folder).unwrap_or_default();
        let turn = Self {
            state: Arc::new(Mutex::new(TurnState {
                log: log.clone(),
                agent: agent.to_string(),
                thread_id: thread_id.to_string(),
                folder: folder.to_path_buf(),
                review_id,
                pending_kind: None,
                pending: String::new(),
                checkpoints: 0,
                finished: false,
            })),
        };
        turn.push(LogKind::User, &mancer_protocol::visible_user_text(prompt));
        turn
    }

    fn push(&self, kind: LogKind, text: &str) {
        if text.is_empty() {
            return;
        }
        let mut state = lock(&self.state);
        if state.pending_kind == Some(kind) {
            state.pending.push_str(text);
            return;
        }
        state.flush();
        state.pending_kind = Some(kind);
        state.pending = text.to_string();
    }

    fn tool(&self, title: &str, tool_id: &str, input: &str, output: &str, changes: &[FileChange]) {
        let mut state = lock(&self.state);
        state.flush();
        let mut text = title.to_string();
        if !input.is_empty() {
            text.push('\n');
            text.push_str(input);
        }
        if !output.is_empty() {
            text.push('\n');
            text.push_str(output);
        }
        let _ = state.append_changes(LogKind::Tool, &text, tool_id, changes);
        state.checkpoint();
    }
}

impl Drop for TurnLog {
    fn drop(&mut self) {
        let mut state = lock(&self.state);
        if state.finished {
            return;
        }
        state.finished = true;
        state.flush();
        state.checkpoint();
    }
}

impl TurnState {
    fn flush(&mut self) {
        let Some(kind) = self.pending_kind.take() else {
            return;
        };
        let text = std::mem::take(&mut self.pending);
        if text.is_empty() {
            return;
        }
        let actor = if kind == LogKind::User {
            "user".to_string()
        } else {
            self.agent.clone()
        };
        let _ = self.append_as(&actor, kind, &text, "", &[]);
    }

    fn append_changes(
        &mut self,
        kind: LogKind,
        text: &str,
        tool_id: &str,
        changes: &[FileChange],
    ) -> Result<(), String> {
        let actor = if kind == LogKind::User {
            "user".to_string()
        } else {
            self.agent.clone()
        };
        self.append_as(&actor, kind, text, tool_id, changes)
    }

    fn append_as(
        &mut self,
        actor: &str,
        kind: LogKind,
        text: &str,
        tool_id: &str,
        changes: &[FileChange],
    ) -> Result<(), String> {
        self.log.append(
            &self.agent,
            &self.thread_id,
            crate::thread_log::LogDraft {
                actor: actor.to_string(),
                kind,
                text: text.to_string(),
                tool_id: tool_id.to_string(),
                paths: Vec::new(),
                commit: String::new(),
                parent: 0,
                changes: changes.to_vec(),
            },
        )?;
        Ok(())
    }

    fn checkpoint(&mut self) {
        if self.review_id.is_empty() || self.checkpoints >= MAX_CHECKPOINTS {
            return;
        }
        let Ok(Some(captured)) =
            crate::checkpoint::capture(&self.folder, &self.review_id, &self.agent)
        else {
            return;
        };
        self.checkpoints += 1;
        let _ =
            crate::thread_ops::record_capture(&self.log, &self.agent, &self.thread_id, &captured);
    }
}

fn actor_name(source: &TurnSource) -> String {
    match source {
        TurnSource::Agent { agent, .. } => agent.clone(),
        TurnSource::Bot { bot_id, .. } => format!("bot:{bot_id}"),
        TurnSource::Chief { .. } => "chief".to_string(),
    }
}

fn append_assistant_text(stored: &mut String, text: &str, after_tool: &mut bool) {
    if *after_tool && !stored.is_empty() {
        if !stored.ends_with('\n') {
            stored.push('\n');
        }
        stored.push('\n');
    }
    *after_tool = false;
    stored.push_str(text);
}

fn remember_assistant(
    transcript: &Mutex<String>,
    after_tool: &Mutex<bool>,
    hub: &Hub,
    source: &TurnSource,
    text: &str,
    live: bool,
) {
    let mut stored = lock(transcript);
    let mut boundary = lock(after_tool);
    append_assistant_text(&mut stored, text, &mut boundary);
    drop(boundary);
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
        if !hub.ask_mode().asks(ToolKind::Execute) {
            return ToolAnswer::Allow;
        }
        let permission = permission_from_tool(&ask, ToolKind::Execute);
        let spec = ApprovalSpec::from_acp(source, project, &permission);
        return match block_on_safe(handle, hub.request_approval_unbounded(spec)) {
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
    scope: &HookScope,
    update: &mancer_acp::AgentUpdate,
    failed: &Mutex<Option<String>>,
) -> String {
    if lock(failed).is_some() {
        return update.text.clone();
    }
    match lua.observe_scoped(UpdateInput {
        scope: scope.clone(),
        kind: update.kind.as_str().to_string(),
        text: update.text.clone(),
        tool_id: update.tool_id.clone(),
        tool_input: update.tool_input.clone(),
        tool_output: update.tool_output.clone(),
    }) {
        Ok(effect) => {
            emit_update(hub, source, &effect);
            if let Some(message) = effect.aborted {
                *lock(failed) = Some(message);
            }
            effect.replacement.unwrap_or_else(|| update.text.clone())
        }
        Err(error) => {
            *lock(failed) = Some(error.to_string());
            update.text.clone()
        }
    }
}

fn hook_fields(exec: &TurnExec, job: bool) -> (String, bool, String) {
    match exec {
        TurnExec::Agent {
            folder, thread_id, ..
        } => (folder.display().to_string(), job, thread_id.clone()),
        TurnExec::Bot {
            folder,
            unattended,
            thread_id,
            ..
        } => (
            folder
                .as_ref()
                .map(|path| path.display().to_string())
                .unwrap_or_default(),
            *unattended,
            thread_id.clone(),
        ),
        TurnExec::Chief {
            folder,
            unattended,
            thread_id,
            ..
        } => (
            folder
                .as_ref()
                .map(|path| path.display().to_string())
                .unwrap_or_default(),
            *unattended,
            thread_id.clone(),
        ),
    }
}

fn source_name(source: &TurnSource) -> String {
    match source {
        TurnSource::Agent { .. } => "agent".to_string(),
        TurnSource::Bot { .. } => "bot".to_string(),
        TurnSource::Chief { .. } => "chief".to_string(),
    }
}

fn note_turn(hub: &Hub, source: &TurnSource, ok: bool, error: &str) {
    let (agent, bot_id) = match source {
        TurnSource::Agent { agent, .. } => (agent.clone(), String::new()),
        TurnSource::Bot { bot_id, .. } => (String::new(), bot_id.as_str().to_string()),
        TurnSource::Chief { .. } => (String::new(), String::new()),
    };
    hub.push_bus(
        "turn.finished",
        EventPayload {
            source: source_name(source),
            agent,
            bot_id,
            thread_id: source.thread_id().to_string(),
            error: error.chars().take(500).collect(),
            ok,
            ..EventPayload::default()
        },
    );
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

const MAX_PLACED_CHANGES: usize = 32;

/// Keep a change whose path stays inside `folder`.
///
/// An absolute path must sit under `folder`. A `..` segment is dropped.
pub(super) fn placed_changes(folder: &Path, changes: &[FileChange]) -> Vec<FileChange> {
    changes
        .iter()
        .filter_map(|change| place_one(folder, change))
        .take(MAX_PLACED_CHANGES)
        .collect()
}

fn place_one(folder: &Path, change: &FileChange) -> Option<FileChange> {
    let path = workspace_relative(folder, &change.path)?;
    if path.is_empty() || !valid_workspace_path(&path) {
        return None;
    }
    Some(FileChange {
        path,
        diff: clip_diff(&change.diff),
    })
}

fn workspace_relative(folder: &Path, raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() || raw.contains(['\0', '\n', '\r']) {
        return None;
    }
    let path = Path::new(raw);
    let relative = if path.is_absolute() {
        let folder = lexical_normal(folder);
        let file = lexical_normal(path);
        file.strip_prefix(&folder).ok()?.to_path_buf()
    } else {
        lexical_normal(path)
    };
    let text = relative_text(&relative);
    if text.is_empty() { None } else { Some(text) }
}

fn relative_text(path: &Path) -> String {
    path.components()
        .filter(|component| !matches!(component, Component::RootDir | Component::Prefix(_)))
        .map(|component| component.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

fn lexical_normal(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => match out.components().next_back() {
                Some(Component::Normal(_)) => {
                    out.pop();
                }
                Some(Component::ParentDir) | None => out.push(".."),
                Some(Component::RootDir) | Some(Component::Prefix(_)) | Some(Component::CurDir) => {
                }
            },
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn clip_diff(text: &str) -> String {
    text.chars().take(MAX_LOG_TEXT).collect()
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
    crate::log_line(&format!("turn failed: {message}"));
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
        note_turn(hub, source, false, message);
        return;
    }
    if message == "the turn was cancelled" {
        hub.send_event(ServerNotice::TurnEnded {
            source: source.clone(),
        });
        note_turn(hub, source, false, message);
        if let Some(cid) = conn_id {
            hub.send_result(cid, id, &serde_json::json!({}));
        }
        return;
    }
    hub.send_event(ServerNotice::Error {
        source: Some(source.clone()),
        message: cap(message),
    });
    hub.send_event(ServerNotice::TurnEnded {
        source: source.clone(),
    });
    note_turn(hub, source, false, message);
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

#[cfg(test)]
mod tests {
    use super::{
        HARN_SUBMIT_BYTES, append_assistant_text, fit_harn_prompt, memory_preamble, placed_changes,
    };
    use mancer_protocol::FileChange;
    use std::path::Path;

    fn change(path: &str) -> FileChange {
        FileChange {
            path: path.to_string(),
            diff: "-old\n+new\n".to_string(),
        }
    }

    #[test]
    fn a_path_inside_the_folder_stays_relative() {
        let folder = Path::new("/work/app");
        let placed = placed_changes(
            folder,
            &[
                change("/work/app/src/main.rs"),
                change("src/lib.rs"),
                change("/work/app/../secret.rs"),
                change("../secret.rs"),
                change("/other/file.rs"),
                change("/work/app"),
            ],
        );
        let paths: Vec<&str> = placed.iter().map(|item| item.path.as_str()).collect();
        assert_eq!(paths, ["src/main.rs", "src/lib.rs"]);
    }

    #[test]
    fn assistant_replies_split_after_a_tool_and_join_stream_chunks() {
        let mut stored = String::new();
        let mut after_tool = false;
        append_assistant_text(&mut stored, "I started ", &mut after_tool);
        append_assistant_text(&mut stored, "the wave.", &mut after_tool);
        assert_eq!(stored, "I started the wave.");
        after_tool = true;
        append_assistant_text(&mut stored, "The site is ready.", &mut after_tool);
        assert_eq!(stored, "I started the wave.\n\nThe site is ready.");
    }

    #[test]
    fn an_injected_prompt_fits_the_harn_submit_limit() -> Result<(), String> {
        let memory = memory_preamble(&"é".repeat(20_000));
        let prompt = format!("{memory}\n\nstart django as a service");
        assert!(prompt.len() > HARN_SUBMIT_BYTES);
        let fitted = fit_harn_prompt(&prompt).map_err(str::to_string)?;
        assert!(fitted.len() <= HARN_SUBMIT_BYTES, "{}", fitted.len());
        assert_eq!(
            mancer_protocol::visible_user_text(&fitted),
            "start django as a service"
        );
        assert!(fitted.starts_with(mancer_acp::MEMORY_OPEN));
        assert!(fitted.contains(mancer_acp::MEMORY_CLOSE));
        assert!(fitted.contains("This block is a retrieved reference."));
        Ok(())
    }

    #[test]
    fn a_short_prompt_is_unchanged_by_the_harn_limit() -> Result<(), String> {
        let prompt = format!("{}\n\ntry again", memory_preamble("Nick"));
        let fitted = fit_harn_prompt(&prompt).map_err(str::to_string)?;
        assert_eq!(fitted, prompt);
        Ok(())
    }

    #[test]
    fn a_request_larger_than_the_harn_limit_is_rejected() -> Result<(), String> {
        let prompt = "a".repeat(HARN_SUBMIT_BYTES + 1);
        let error = match fit_harn_prompt(&prompt) {
            Ok(_) => return Err("oversized request was accepted".to_string()),
            Err(error) => error,
        };
        assert_eq!(error, "the request is too large for the agent");
        Ok(())
    }

    #[test]
    fn a_system_fallback_stays_in_front_of_a_clipped_prompt() -> Result<(), String> {
        let memory = memory_preamble(&"m".repeat(20_000));
        let typed = format!("{memory}\n\ntry again");
        let prompt = mancer_acp::wrap_system("Desk rule.", &typed);
        let fitted = fit_harn_prompt(&prompt).map_err(str::to_string)?;
        assert!(fitted.len() <= HARN_SUBMIT_BYTES);
        assert!(fitted.starts_with(mancer_acp::SYSTEM_OPEN));
        assert!(fitted.contains("Desk rule."));
        assert_eq!(mancer_protocol::visible_user_text(&fitted), "try again");
        Ok(())
    }
}
