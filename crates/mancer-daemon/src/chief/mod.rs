//! Resident `Chief` coordinator built on `jig::AgentRunner`, `SuperGlueCompleter`,
//! audited internal desk tools, and `porque::AgentScope::Chief`.
//!
//! Zero phrase-list routing (`0-c-no-phrase-routing.mdc`): uses a single unified
//! `StaticDriver` (`sole_decision` in `jig`).

pub(crate) mod ideas;
mod research;
mod tools;

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use jig::{
    AgentRunner, AgentSpec, Budget, CoordinationSource, DoneCheck, EngineDriver, RoundBudget,
    StaticDriver, StreamPiece, SuperGlueCompleter, ToolPoint, ToolPolicy, ToolSet, TurnError,
    TurnInput, TurnMessage, TurnRole, VerifierRegistry, WorkflowRegistry,
};
use mancer_lua::{Runtime, SystemMode};
use mancer_protocol::{
    DeletedThread, LineRole, ModelList, OpenedThread, PlanStep, ServerNotice, TranscriptLine,
    TurnSource,
};
use porque::AgentScope;
use serde_json::{Value, json};
use superglue::http::{ClientConfig, HttpClient};
use superglue::openai::{ChatMessage, MessageContent};
use superglue::tools::ToolRegistry;
use tokio::sync::Mutex as AsyncMutex;
use tokio_util::sync::CancellationToken;

use crate::Settings;
use crate::agents::utc_stamp;
use crate::bots::BotHost;
use crate::jobs::JobHost;
use crate::mcp::SessionDesk;
use crate::models::{
    assemble_model_list, build_completer, context_usage, provider_credentials,
    resolve_model_list_best_effort, resolve_model_list_strict, with_last_call_cache,
};
use crate::server::Hub;
use crate::services::ServiceHost;
use crate::titles::state_dir;

use research::{ResearchFeed, ResearchSession};
use tools::{CHIEF_TOOL_NAMES, ChiefToolContext, register_chief_tools};

mod model;
mod prompt;
mod thread;

use model::save_state;
#[cfg(test)]
use thread::resolve_chief_thread_id;

const CHIEF_LANE_ID: &str = "chief_desk";
const CHIEF_DEFAULT_THREAD: &str = "main";

const CHIEF_DRIVERS: &[&str] = &[CHIEF_LANE_ID];

static CHIEF_SPEC: AgentSpec = AgentSpec {
    id: "mancer-chief",
    prompt: "You are the resident Mancer Chief coordinating threads, autonomous microVM bots, supervised services, scheduled automations, and git review worktrees across the desk. Reply directly to greetings and conversational messages without calling tools. Inspect state with read actions before mutating, delegate focused coding or browser tasks to bots or agent sessions when helpful, and report concise status. When you delegate, write the prompt as the user and include the context they gave you. The receiver sees only that prompt. Do not mention a handoff or that someone else is asking. Use research for a current public-web question, pass the user's question plus the context they gave you, and set level to brief, standard, deep, or max. max does not cap turns or the report. Use ideas_start, ideas_read, ideas_expand, ideas_followups, ideas_outcome, ideas_topics_list, and ideas_topics_save to run deep novel idea generation, expand research on a stored idea, generate follow-on ideas, check run results, record confirmed/dismissed outcomes, and manage saved idea topics. Use plans_save to publish a plan on this thread. A plan has a title, a markdown body, and steps. plans_read returns the saved plan. An empty sessions_list means the desk has no threads. That result is complete. Do not call the same read tool again. sessions_list returns titles only. sessions_read returns the conversation for one thread.",
    instructions: "",
    tools: ToolPolicy {
        single_attended: ToolSet::Only(CHIEF_TOOL_NAMES),
        single_unattended: ToolSet::Only(CHIEF_TOOL_NAMES),
        orchestrate_attended: ToolSet::Only(CHIEF_TOOL_NAMES),
        orchestrate_unattended: ToolSet::Only(CHIEF_TOOL_NAMES),
    },
    max_tool_rounds: RoundBudget::Server,
    coordination: CoordinationSource::Single,
    drivers: CHIEF_DRIVERS,
    worktree: false,
    done_check: DoneCheck::None,
    children: &[],
    swarm: false,
    primary: true,
    awaits_verify: false,
    tools_error: "requested tool is unavailable for Chief",
};

static CHIEF_BLANK_SPEC: AgentSpec = AgentSpec {
    id: "mancer-chief",
    prompt: "",
    instructions: "",
    tools: ToolPolicy {
        single_attended: ToolSet::Only(CHIEF_TOOL_NAMES),
        single_unattended: ToolSet::Only(CHIEF_TOOL_NAMES),
        orchestrate_attended: ToolSet::Only(CHIEF_TOOL_NAMES),
        orchestrate_unattended: ToolSet::Only(CHIEF_TOOL_NAMES),
    },
    max_tool_rounds: RoundBudget::Server,
    coordination: CoordinationSource::Single,
    drivers: CHIEF_DRIVERS,
    worktree: false,
    done_check: DoneCheck::None,
    children: &[],
    swarm: false,
    primary: true,
    awaits_verify: false,
    tools_error: "requested tool is unavailable for Chief",
};

#[derive(Clone, Debug)]
struct ChiefThreadState {
    id: String,
    title: String,
    updated_at: String,
    folder: Option<String>,
    lines: Vec<TranscriptLine>,
    transcript: Vec<ChatMessage>,
    /// Engineering loop. This is not one of `lines`.
    loop_state: Option<Value>,
    plan_title: String,
    plan_body: String,
    plan: Vec<PlanStep>,
    /// Last reported prompt token count for this thread.
    used_tokens: u64,
    /// Last-call prompt tokens. Absent when no turn has reported usage.
    prompt_tokens: Option<u64>,
    /// Last-call cached prompt tokens. Absent when unknown.
    cached_tokens: Option<u64>,
}

fn new_chief_thread(id: String, folder: Option<String>) -> ChiefThreadState {
    ChiefThreadState {
        id,
        title: "Chief".to_string(),
        updated_at: utc_stamp(),
        folder,
        lines: Vec::new(),
        transcript: Vec::new(),
        loop_state: None,
        plan_title: String::new(),
        plan_body: String::new(),
        plan: Vec::new(),
        used_tokens: 0,
        prompt_tokens: None,
        cached_tokens: None,
    }
}

#[derive(Clone, Debug, Default)]
struct PersistedChiefState {
    model: String,
    thinking: String,
    threads: BTreeMap<String, ChiefThreadState>,
}

pub(crate) struct ChiefHost {
    completer: Arc<SuperGlueCompleter>,
    http: HttpClient,
    settings: Settings,
    state_path: PathBuf,
    state: Arc<Mutex<PersistedChiefState>>,
    project: PathBuf,
    hub: Arc<Hub>,
    lua: Arc<Runtime>,
    bots: Arc<BotHost>,
    jobs: Arc<JobHost>,
    services: Arc<ServiceHost>,
    sessions: Arc<dyn SessionDesk>,
    porque: Option<Arc<porque::AppState>>,
    research_gate: Arc<AsyncMutex<()>>,
}

pub(crate) struct ChiefDeps {
    pub(crate) hub: Arc<Hub>,
    pub(crate) lua: Arc<Runtime>,
    pub(crate) bots: Arc<BotHost>,
    pub(crate) jobs: Arc<JobHost>,
    pub(crate) services: Arc<ServiceHost>,
    pub(crate) sessions: Arc<dyn SessionDesk>,
    pub(crate) porque: Option<Arc<porque::AppState>>,
}

fn truncate_chief_entry_before_user(entry: &mut ChiefThreadState, user_index: u32) {
    let mut seen = 0u32;
    let mut cut_lines = entry.lines.len();
    for (idx, line) in entry.lines.iter().enumerate() {
        if line.role == LineRole::User {
            if seen == user_index {
                cut_lines = idx;
                break;
            }
            seen = seen.saturating_add(1);
        }
    }
    entry.lines.truncate(cut_lines);

    let mut seen_chat = 0u32;
    let mut cut_transcript = entry.transcript.len();
    for (idx, msg) in entry.transcript.iter().enumerate() {
        if msg.role == "user" {
            if seen_chat == user_index {
                cut_transcript = idx;
                break;
            }
            seen_chat = seen_chat.saturating_add(1);
        }
    }
    entry.transcript.truncate(cut_transcript);
    entry.used_tokens = 0;
    entry.prompt_tokens = None;
    entry.cached_tokens = None;
    entry.loop_state = None;
    entry.updated_at = utc_stamp();
}

/// Keeps the user message when the model turn fails.
///
/// A later prompt, including "try again", can see that message.
fn remember_failed_turn(
    state: &Mutex<PersistedChiefState>,
    state_path: &Path,
    thread_id: &str,
    user_text: &str,
    mut new_lines: Vec<TranscriptLine>,
    mut transcript: Vec<ChatMessage>,
    message: &str,
) {
    new_lines.push(TranscriptLine {
        role: LineRole::Assistant,
        text: message.to_string(),
    });
    transcript.push(ChatMessage::text("user", user_text.to_string()));
    transcript.push(ChatMessage::text("assistant", message.to_string()));
    let mut guard = state.lock().unwrap_or_else(|poison| poison.into_inner());
    if let Some(entry) = guard.threads.get_mut(thread_id) {
        entry.lines.extend(new_lines);
        entry.transcript = transcript;
        entry.updated_at = utc_stamp();
        if thread_id != CHIEF_DEFAULT_THREAD
            && entry.title == "Chief"
            && let Some(first_line) = user_text.lines().find(|line| !line.trim().is_empty())
        {
            entry.title = first_line.trim().chars().take(72).collect();
        }
    }
    save_state(state_path, &guard);
}

fn history_from_transcript(transcript: &[ChatMessage]) -> Vec<TurnMessage> {
    transcript
        .iter()
        .filter_map(|msg| {
            let role = match msg.role.as_str() {
                "user" => TurnRole::User,
                "assistant" => TurnRole::Assistant,
                _ => return None,
            };
            let text = msg
                .content
                .as_ref()
                .map(MessageContent::text_for_summary)
                .unwrap_or_default();
            if role == TurnRole::Assistant && text.is_empty() {
                return None;
            }
            Some(TurnMessage {
                role,
                text,
                images: Vec::new(),
            })
        })
        .collect()
}

fn load_state(path: &Path) -> PersistedChiefState {
    let Ok(raw) = fs::read_to_string(path) else {
        return PersistedChiefState::default();
    };
    let Ok(val) = serde_json::from_str::<Value>(&raw) else {
        return PersistedChiefState::default();
    };
    let model = val
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let thinking = val
        .get("thinking")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let mut threads = BTreeMap::new();
    if let Some(arr) = val.get("threads").and_then(Value::as_array) {
        for item in arr {
            let Some(id) = item.get("id").and_then(Value::as_str) else {
                continue;
            };
            let title = item
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("Chief")
                .to_string();
            let updated_at = item
                .get("updated_at")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let folder = item
                .get("folder")
                .and_then(Value::as_str)
                .filter(|f| !f.is_empty())
                .map(str::to_string);
            let lines = item
                .get("lines")
                .cloned()
                .and_then(|v| serde_json::from_value::<Vec<TranscriptLine>>(v).ok())
                .unwrap_or_default();
            let transcript = item
                .get("transcript")
                .cloned()
                .and_then(|v| serde_json::from_value::<Vec<ChatMessage>>(v).ok())
                .unwrap_or_default();
            threads.insert(
                id.to_string(),
                ChiefThreadState {
                    id: id.to_string(),
                    title,
                    updated_at,
                    folder,
                    lines,
                    transcript,
                    loop_state: item.get("loop").filter(|value| value.is_object()).cloned(),
                    plan_title: item
                        .get("plan_title")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    plan_body: item
                        .get("plan_body")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    plan: item
                        .get("plan")
                        .cloned()
                        .and_then(|value| serde_json::from_value::<Vec<PlanStep>>(value).ok())
                        .unwrap_or_default(),
                    used_tokens: item.get("used_tokens").and_then(Value::as_u64).unwrap_or(0),
                    prompt_tokens: item.get("prompt_tokens").and_then(Value::as_u64),
                    cached_tokens: item.get("cached_tokens").and_then(Value::as_u64),
                },
            );
        }
    }
    PersistedChiefState {
        model,
        thinking,
        threads,
    }
}

#[cfg(test)]
mod tests;
