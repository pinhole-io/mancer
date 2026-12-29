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

mod agent;
mod fail;
mod runner;
mod tool;
mod types;

use runner::run_turn_async;
#[cfg(test)]
use tool::append_assistant_text;
#[cfg(test)]
pub(super) use tool::{kind_for, permission_title};
pub(super) use tool::{note_answer, open_job_thread_async, placed_changes, tool_decision};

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

#[cfg(test)]
mod tests;
