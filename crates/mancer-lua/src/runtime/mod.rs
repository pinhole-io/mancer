use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use mlua::{Function, Lua, LuaOptions, StdLib, Table, Value, VmState};
use tokio::sync::oneshot;

use mancer_protocol::{Decision, ToolKind, WorktreeConfig};
use mancer_schedule::Spec as JobSpec;
use mancer_services::Spec;

use crate::bots::{self, BotSpec};
use crate::chief::ChiefSpec;
use crate::error::LuaError;
use crate::jobs::{self, EventPayload, FireReport, is_user_automation};
use crate::memory::MemoryStore;
use crate::permissions::{Outcome, PermissionSource, Permissions, Query};
use crate::services::{self, is_service_source};
use crate::{PROMPT_BUDGET, TURN_BUDGET, UPDATE_BUDGET};

mod host;
mod kv;
mod load;

mod decide;
mod diagnostic;
mod finish;
mod fire_prepare;
mod open;
mod types;

pub(super) use finish::lua_message;
use finish::{budget_hook, cap};

/// One configured agent. An empty `argv` is not stored here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentSpec {
    pub name: String,
    pub argv: Vec<String>,
    /// Standing instructions for this agent. Empty when the config omits `system`.
    pub system: String,
    pub model: Option<String>,
    pub thinking: Option<String>,
    pub default_folder: Option<String>,
    /// Extra environment entries. Values stay off the process argument list.
    pub env: Vec<(String, String)>,
    pub require_review: bool,
}

impl AgentSpec {
    pub fn new(name: impl Into<String>, argv: Vec<String>) -> Self {
        Self {
            name: name.into(),
            argv,
            system: String::new(),
            model: None,
            thinking: None,
            default_folder: None,
            env: Vec::new(),
            require_review: false,
        }
    }
}

/// Fields every middleware hook can read from `ctx`.
#[derive(Clone, Debug)]
pub struct HookScope {
    pub session: String,
    pub agent: String,
    pub native_memory: bool,
    pub source: String,
    pub thread_id: String,
    pub project: String,
    pub unattended: bool,
}

impl HookScope {
    pub fn plain(
        session: impl Into<String>,
        agent: impl Into<String>,
        native_memory: bool,
    ) -> Self {
        Self {
            session: session.into(),
            agent: agent.into(),
            native_memory,
            source: String::new(),
            thread_id: String::new(),
            project: String::new(),
            unattended: false,
        }
    }
}

/// One streamed update passed to `on_update`.
#[derive(Clone, Debug)]
pub struct UpdateInput {
    pub scope: HookScope,
    pub kind: String,
    pub text: String,
    pub tool_id: String,
    pub tool_input: String,
    pub tool_output: String,
}

/// Turn metadata passed as the third argument of `on_turn_end`.
#[derive(Clone, Debug)]
pub struct TurnEnd {
    pub scope: HookScope,
    pub transcript: String,
    pub prompt: String,
    pub reply: String,
    pub ok: bool,
}

/// One permission question, including the scope that asked.
#[derive(Clone, Debug)]
pub struct DecideQuery {
    pub kind: ToolKind,
    pub command: Option<String>,
    pub paths: Vec<PathBuf>,
    pub project: PathBuf,
    pub agent: Option<String>,
    pub bot_id: Option<String>,
    pub source: PermissionSource,
    pub tool: Option<String>,
}

impl DecideQuery {
    pub fn basic(
        kind: ToolKind,
        command: Option<String>,
        paths: Vec<PathBuf>,
        project: PathBuf,
    ) -> Self {
        Self {
            kind,
            command,
            paths,
            project,
            agent: None,
            bot_id: None,
            source: PermissionSource::Manual,
            tool: None,
        }
    }
}

/// Which permission scope supplies the wait timeout.
#[derive(Clone, Debug)]
pub struct WaitScope {
    pub agent: Option<String>,
    pub bot_id: Option<String>,
    pub source: PermissionSource,
    pub project: PathBuf,
}

/// Hook time limits from `mancer.config`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HookBudget {
    pub prompt: Duration,
    pub update: Duration,
    pub turn: Duration,
}

impl Default for HookBudget {
    fn default() -> Self {
        Self {
            prompt: PROMPT_BUDGET,
            update: UPDATE_BUDGET,
            turn: TURN_BUDGET,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reload {
    Same,
    Applied,
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobFire {
    pub result: String,
    pub message: String,
    pub prompt: String,
    pub agent: String,
    pub project: Option<String>,
    pub emits: Vec<String>,
    pub worktree: bool,
    /// The callback asked for one habits review.
    pub habits: bool,
}

impl From<FireReport> for JobFire {
    fn from(report: FireReport) -> Self {
        Self {
            result: report.result,
            message: report.message,
            prompt: report.prompt,
            agent: report.agent,
            project: report.project,
            emits: report.emits,
            worktree: report.worktree,
            habits: report.habits,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HookNote {
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromptEffect {
    pub text: String,
    pub injected: bool,
    pub notes: Vec<HookNote>,
    pub aborted: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateEffect {
    pub notes: Vec<HookNote>,
    pub aborted: Option<String>,
    /// Text returned by `on_update`. `None` keeps the original stream text.
    pub replacement: Option<String>,
}

pub struct Runtime {
    tx: Mutex<Option<Sender<Job>>>,
    thread: Mutex<Option<JoinHandle<()>>>,
    config_dir: Option<PathBuf>,
    memory: Arc<dyn MemoryStore>,
    resilient: bool,
}

impl Drop for Runtime {
    fn drop(&mut self) {
        let mut guard = self.tx.lock().unwrap_or_else(|poison| poison.into_inner());
        guard.take();
        drop(guard);
        if let Some(thread) = self
            .thread
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .take()
        {
            let _ = thread.join();
        }
    }
}

enum JobKind {
    Ping,
    Reload,
    Services,
    Prompt {
        scope: HookScope,
        text: String,
    },
    Update(UpdateInput),
    Turn(TurnEnd),
    Decide(DecideQuery),
    Agents,
    Worktrees,
    Wait(WaitScope),
    Jobs,
    Fire {
        name: String,
        event: String,
        payload: EventPayload,
    },
    Chief,
    Bots,
    Diagnostics,
    ConfigIssues,
}

enum JobReply {
    Pong,
    Reload(Reload),
    Services(Vec<Spec>),
    Agents(Vec<AgentSpec>),
    Worktrees(WorktreeConfig),
    Prompt(PromptEffect),
    Update(UpdateEffect),
    Decide(Outcome),
    Wait {
        timeout: Duration,
        unanswered: Decision,
    },
    Jobs(Vec<JobSpec>),
    Fire(FireReport),
    Chief(ChiefSpec),
    Bots(Vec<BotSpec>),
    Diagnostics(Vec<String>),
    ConfigIssues(Vec<String>),
}

enum ReplyTx {
    Sync(Sender<Result<JobReply, LuaError>>),
    Async(oneshot::Sender<Result<JobReply, LuaError>>),
}

impl ReplyTx {
    fn send(self, reply: Result<JobReply, LuaError>) {
        match self {
            Self::Sync(tx) => {
                let _ = tx.send(reply);
            }
            Self::Async(tx) => {
                let _ = tx.send(reply);
            }
        }
    }
}

struct Job {
    kind: JobKind,
    reply: ReplyTx,
}

struct Engine {
    config_dir: Option<PathBuf>,
    memory: Arc<dyn MemoryStore>,
    loaded: Loaded,
    last_failed_files: Option<Vec<(PathBuf, String)>>,
    seen_read_failed: BTreeSet<PathBuf>,
    reported: Vec<String>,
}

struct Loaded {
    lua: Lua,
    budget: Arc<Mutex<Option<Instant>>>,
    active_session: Arc<Mutex<String>>,
    permissions: Permissions,
    agents: Vec<AgentSpec>,
    services: Vec<Spec>,
    jobs: Vec<JobSpec>,
    chief: ChiefSpec,
    bots: Vec<BotSpec>,
    budgets: HookBudget,
    worktrees: WorktreeConfig,
    files: Vec<(PathBuf, String)>,
    issues: Vec<String>,
    valid_paths: BTreeSet<PathBuf>,
    failed_paths: BTreeSet<PathBuf>,
}

#[cfg(test)]
mod tests;
