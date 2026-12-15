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

impl Runtime {
    pub fn open(
        config_dir: Option<PathBuf>,
        memory: Arc<dyn MemoryStore>,
    ) -> Result<Self, LuaError> {
        Self::start(config_dir, memory, false)
    }

    /// Load every config file that parses. A broken file is skipped.
    ///
    /// Missing permissions fall back to the balanced preset.
    pub fn open_resilient(
        config_dir: Option<PathBuf>,
        memory: Arc<dyn MemoryStore>,
    ) -> Result<Self, LuaError> {
        Self::start(config_dir, memory, true)
    }

    fn start(
        config_dir: Option<PathBuf>,
        memory: Arc<dyn MemoryStore>,
        resilient: bool,
    ) -> Result<Self, LuaError> {
        let (tx, rx) = mpsc::channel();
        let ready_tx = tx.clone();
        drop(tx);
        let kept_dir = config_dir.clone();
        let kept_memory = Arc::clone(&memory);
        let thread = std::thread::Builder::new()
            .name("mancer-lua".to_string())
            .spawn(move || thread_main(rx, config_dir, memory, resilient))
            .map_err(|source| LuaError::Io {
                path: PathBuf::from("mancer-lua"),
                source,
            })?;
        let runtime = Self {
            tx: Mutex::new(Some(ready_tx)),
            thread: Mutex::new(Some(thread)),
            config_dir: kept_dir,
            memory: kept_memory,
            resilient,
        };
        runtime.call(JobKind::Ping)?;
        Ok(runtime)
    }

    pub fn diagnostics(&self) -> Result<Vec<String>, LuaError> {
        match self.call(JobKind::Diagnostics)? {
            JobReply::Diagnostics(issues) => Ok(issues),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub async fn diagnostics_async(&self) -> Result<Vec<String>, LuaError> {
        match self.call_async(JobKind::Diagnostics).await? {
            JobReply::Diagnostics(issues) => Ok(issues),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    /// Issues the desk should show. This stays on the last failed edit.
    pub fn config_issues(&self) -> Result<Vec<String>, LuaError> {
        match self.call(JobKind::ConfigIssues)? {
            JobReply::ConfigIssues(issues) => Ok(issues),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub fn reload_if_changed(&self) -> Result<Reload, LuaError> {
        match self.call(JobKind::Reload)? {
            JobReply::Reload(outcome) => Ok(outcome),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub async fn reload_if_changed_async(&self) -> Result<Reload, LuaError> {
        match self.call_async(JobKind::Reload).await? {
            JobReply::Reload(outcome) => Ok(outcome),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub fn services(&self) -> Result<Vec<Spec>, LuaError> {
        match self.call(JobKind::Services)? {
            JobReply::Services(specs) => Ok(specs),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub async fn services_async(&self) -> Result<Vec<Spec>, LuaError> {
        match self.call_async(JobKind::Services).await? {
            JobReply::Services(specs) => Ok(specs),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub fn jobs(&self) -> Result<Vec<JobSpec>, LuaError> {
        match self.call(JobKind::Jobs)? {
            JobReply::Jobs(specs) => Ok(specs),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub async fn jobs_async(&self) -> Result<Vec<JobSpec>, LuaError> {
        match self.call_async(JobKind::Jobs).await? {
            JobReply::Jobs(specs) => Ok(specs),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub fn fire_job(&self, name: &str, event: &str, service: &str) -> Result<JobFire, LuaError> {
        self.fire_event(
            name,
            event,
            &EventPayload {
                service: service.to_string(),
                ..EventPayload::default()
            },
        )
    }

    pub async fn fire_job_async(
        &self,
        name: &str,
        event: &str,
        service: &str,
    ) -> Result<JobFire, LuaError> {
        self.fire_event_async(
            name,
            event,
            &EventPayload {
                service: service.to_string(),
                ..EventPayload::default()
            },
        )
        .await
    }

    pub fn fire_event(
        &self,
        name: &str,
        event: &str,
        payload: &EventPayload,
    ) -> Result<JobFire, LuaError> {
        match self.call(JobKind::Fire {
            name: name.to_string(),
            event: event.to_string(),
            payload: payload.clone(),
        })? {
            JobReply::Fire(report) => Ok(JobFire::from(report)),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub async fn fire_event_async(
        &self,
        name: &str,
        event: &str,
        payload: &EventPayload,
    ) -> Result<JobFire, LuaError> {
        match self
            .call_async(JobKind::Fire {
                name: name.to_string(),
                event: event.to_string(),
                payload: payload.clone(),
            })
            .await?
        {
            JobReply::Fire(report) => Ok(JobFire::from(report)),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub fn chief(&self) -> Result<ChiefSpec, LuaError> {
        match self.call(JobKind::Chief)? {
            JobReply::Chief(spec) => Ok(spec),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub async fn chief_async(&self) -> Result<ChiefSpec, LuaError> {
        match self.call_async(JobKind::Chief).await? {
            JobReply::Chief(spec) => Ok(spec),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub fn bots(&self) -> Result<Vec<BotSpec>, LuaError> {
        match self.call(JobKind::Bots)? {
            JobReply::Bots(specs) => Ok(specs),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub async fn bots_async(&self) -> Result<Vec<BotSpec>, LuaError> {
        match self.call_async(JobKind::Bots).await? {
            JobReply::Bots(specs) => Ok(specs),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub fn agents(&self) -> Result<Vec<AgentSpec>, LuaError> {
        match self.call(JobKind::Agents)? {
            JobReply::Agents(agents) => Ok(agents),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub async fn agents_async(&self) -> Result<Vec<AgentSpec>, LuaError> {
        match self.call_async(JobKind::Agents).await? {
            JobReply::Agents(agents) => Ok(agents),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub fn worktrees(&self) -> Result<WorktreeConfig, LuaError> {
        match self.call(JobKind::Worktrees)? {
            JobReply::Worktrees(config) => Ok(config),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub async fn worktrees_async(&self) -> Result<WorktreeConfig, LuaError> {
        match self.call_async(JobKind::Worktrees).await? {
            JobReply::Worktrees(config) => Ok(config),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub fn prepare_prompt(
        &self,
        session: &str,
        text: &str,
        agent: &str,
        native_memory: bool,
    ) -> Result<PromptEffect, LuaError> {
        self.prepare_scoped(&HookScope::plain(session, agent, native_memory), text)
    }

    pub async fn prepare_prompt_async(
        &self,
        session: &str,
        text: &str,
        agent: &str,
        native_memory: bool,
    ) -> Result<PromptEffect, LuaError> {
        self.prepare_scoped_async(&HookScope::plain(session, agent, native_memory), text)
            .await
    }

    pub fn prepare_scoped(&self, scope: &HookScope, text: &str) -> Result<PromptEffect, LuaError> {
        match self.call(JobKind::Prompt {
            scope: scope.clone(),
            text: text.to_string(),
        })? {
            JobReply::Prompt(effect) => Ok(effect),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub async fn prepare_scoped_async(
        &self,
        scope: &HookScope,
        text: &str,
    ) -> Result<PromptEffect, LuaError> {
        match self
            .call_async(JobKind::Prompt {
                scope: scope.clone(),
                text: text.to_string(),
            })
            .await?
        {
            JobReply::Prompt(effect) => Ok(effect),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub fn observe_update(
        &self,
        session: &str,
        agent: &str,
        kind: &str,
        text: &str,
    ) -> Result<UpdateEffect, LuaError> {
        self.observe_scoped(UpdateInput {
            scope: HookScope::plain(session, agent, false),
            kind: kind.to_string(),
            text: text.to_string(),
            tool_id: String::new(),
            tool_input: String::new(),
            tool_output: String::new(),
        })
    }

    pub async fn observe_update_async(
        &self,
        session: &str,
        agent: &str,
        kind: &str,
        text: &str,
    ) -> Result<UpdateEffect, LuaError> {
        self.observe_scoped_async(UpdateInput {
            scope: HookScope::plain(session, agent, false),
            kind: kind.to_string(),
            text: text.to_string(),
            tool_id: String::new(),
            tool_input: String::new(),
            tool_output: String::new(),
        })
        .await
    }

    pub fn observe_scoped(&self, input: UpdateInput) -> Result<UpdateEffect, LuaError> {
        match self.call(JobKind::Update(input))? {
            JobReply::Update(effect) => Ok(effect),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub async fn observe_scoped_async(&self, input: UpdateInput) -> Result<UpdateEffect, LuaError> {
        match self.call_async(JobKind::Update(input)).await? {
            JobReply::Update(effect) => Ok(effect),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub fn finish_turn(
        &self,
        session: &str,
        agent: &str,
        transcript: &str,
        native_memory: bool,
    ) -> Result<UpdateEffect, LuaError> {
        self.finish_scoped(TurnEnd {
            scope: HookScope::plain(session, agent, native_memory),
            transcript: transcript.to_string(),
            prompt: String::new(),
            reply: String::new(),
            ok: true,
        })
    }

    pub async fn finish_turn_async(
        &self,
        session: &str,
        agent: &str,
        transcript: &str,
        native_memory: bool,
    ) -> Result<UpdateEffect, LuaError> {
        self.finish_scoped_async(TurnEnd {
            scope: HookScope::plain(session, agent, native_memory),
            transcript: transcript.to_string(),
            prompt: String::new(),
            reply: String::new(),
            ok: true,
        })
        .await
    }

    pub fn finish_scoped(&self, end: TurnEnd) -> Result<UpdateEffect, LuaError> {
        match self.call(JobKind::Turn(end))? {
            JobReply::Update(effect) => Ok(effect),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub async fn finish_scoped_async(&self, end: TurnEnd) -> Result<UpdateEffect, LuaError> {
        match self.call_async(JobKind::Turn(end)).await? {
            JobReply::Update(effect) => Ok(effect),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub fn decide(
        &self,
        kind: ToolKind,
        command: Option<&str>,
        paths: &[PathBuf],
        project: &Path,
    ) -> Result<Outcome, LuaError> {
        self.decide_query(DecideQuery::basic(
            kind,
            command.map(str::to_string),
            paths.to_vec(),
            project.to_path_buf(),
        ))
    }

    pub async fn decide_async(
        &self,
        kind: ToolKind,
        command: Option<&str>,
        paths: &[PathBuf],
        project: &Path,
    ) -> Result<Outcome, LuaError> {
        self.decide_query_async(DecideQuery::basic(
            kind,
            command.map(str::to_string),
            paths.to_vec(),
            project.to_path_buf(),
        ))
        .await
    }

    pub fn decide_query(&self, query: DecideQuery) -> Result<Outcome, LuaError> {
        match self.call(JobKind::Decide(query))? {
            JobReply::Decide(outcome) => Ok(outcome),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub async fn decide_query_async(&self, query: DecideQuery) -> Result<Outcome, LuaError> {
        match self.call_async(JobKind::Decide(query)).await? {
            JobReply::Decide(outcome) => Ok(outcome),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub fn permission_wait(&self) -> Result<(Duration, Decision), LuaError> {
        self.permission_wait_for(WaitScope {
            agent: None,
            bot_id: None,
            source: PermissionSource::Manual,
            project: PathBuf::new(),
        })
    }

    pub async fn permission_wait_async(&self) -> Result<(Duration, Decision), LuaError> {
        self.permission_wait_for_async(WaitScope {
            agent: None,
            bot_id: None,
            source: PermissionSource::Manual,
            project: PathBuf::new(),
        })
        .await
    }

    pub fn permission_wait_for(&self, scope: WaitScope) -> Result<(Duration, Decision), LuaError> {
        match self.call(JobKind::Wait(scope))? {
            JobReply::Wait {
                timeout,
                unanswered,
            } => Ok((timeout, unanswered)),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub async fn permission_wait_for_async(
        &self,
        scope: WaitScope,
    ) -> Result<(Duration, Decision), LuaError> {
        match self.call_async(JobKind::Wait(scope)).await? {
            JobReply::Wait {
                timeout,
                unanswered,
            } => Ok((timeout, unanswered)),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    fn call(&self, kind: JobKind) -> Result<JobReply, LuaError> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.enqueue(Job {
            kind,
            reply: ReplyTx::Sync(reply_tx),
        })?;
        match reply_rx.recv_timeout(Duration::from_secs(3)) {
            Ok(result) => result,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                self.restart()?;
                Err(LuaError::Message(
                    "the hook exceeded its time budget".to_string(),
                ))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(LuaError::Stopped),
        }
    }

    async fn call_async(&self, kind: JobKind) -> Result<JobReply, LuaError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.enqueue(Job {
            kind,
            reply: ReplyTx::Async(reply_tx),
        })?;
        match tokio::time::timeout(Duration::from_secs(3), reply_rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(LuaError::Stopped),
            Err(_) => {
                self.restart()?;
                Err(LuaError::Message(
                    "the hook exceeded its time budget".to_string(),
                ))
            }
        }
    }

    fn enqueue(&self, job: Job) -> Result<(), LuaError> {
        let guard = self.tx.lock().unwrap_or_else(|poison| poison.into_inner());
        let tx = guard.as_ref().ok_or(LuaError::Stopped)?;
        tx.send(job).map_err(|_| LuaError::Stopped)
    }

    fn restart(&self) -> Result<(), LuaError> {
        {
            let mut guard = self.tx.lock().unwrap_or_else(|poison| poison.into_inner());
            guard.take();
        }
        {
            let mut thread = self
                .thread
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            drop(thread.take());
        }
        let (tx, rx) = mpsc::channel();
        let config_dir = self.config_dir.clone();
        let memory = Arc::clone(&self.memory);
        let resilient = self.resilient;
        let thread = std::thread::Builder::new()
            .name("mancer-lua".to_string())
            .spawn(move || thread_main(rx, config_dir, memory, resilient))
            .map_err(|source| LuaError::Io {
                path: PathBuf::from("mancer-lua"),
                source,
            })?;
        *self.tx.lock().unwrap_or_else(|poison| poison.into_inner()) = Some(tx);
        *self
            .thread
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = Some(thread);
        Ok(())
    }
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

fn thread_main(
    rx: Receiver<Job>,
    config_dir: Option<PathBuf>,
    memory: Arc<dyn MemoryStore>,
    resilient: bool,
) {
    let loaded = match Loaded::open(config_dir.as_deref(), Arc::clone(&memory), resilient) {
        Ok(loaded) => loaded,
        Err(error) => {
            while let Ok(job) = rx.recv() {
                job.reply.send(Err(LuaError::Message(error.to_string())));
            }
            return;
        }
    };
    let seen_read_failed = read_failures(&loaded);
    let reported = loaded.issues.clone();
    let mut engine = Engine {
        config_dir,
        memory,
        loaded,
        last_failed_files: None,
        seen_read_failed,
        reported,
    };
    while let Ok(job) = rx.recv() {
        let reply = engine.handle(job.kind);
        job.reply.send(reply);
    }
}

impl Engine {
    fn handle(&mut self, kind: JobKind) -> Result<JobReply, LuaError> {
        match kind {
            JobKind::Ping => Ok(JobReply::Pong),
            JobKind::Reload => Ok(JobReply::Reload(self.reload())),
            JobKind::Services => Ok(JobReply::Services(self.loaded.services.clone())),
            JobKind::Jobs => Ok(JobReply::Jobs(self.loaded.jobs.clone())),
            JobKind::Chief => Ok(JobReply::Chief(self.loaded.chief.clone())),
            JobKind::Bots => Ok(JobReply::Bots(self.loaded.bots.clone())),
            JobKind::Diagnostics => Ok(JobReply::Diagnostics(self.loaded.issues.clone())),
            JobKind::ConfigIssues => Ok(JobReply::ConfigIssues(self.reported.clone())),
            JobKind::Fire {
                name,
                event,
                payload,
            } => {
                let report = with_budget(&self.loaded.budget, self.loaded.budgets.turn, || {
                    jobs::fire(&self.loaded.lua, &name, &event, &payload).map_err(lua_message)
                })?;
                Ok(JobReply::Fire(report))
            }
            JobKind::Agents => Ok(JobReply::Agents(self.loaded.agents.clone())),
            JobKind::Worktrees => Ok(JobReply::Worktrees(self.loaded.worktrees.clone())),
            JobKind::Prompt { scope, text } => {
                Ok(JobReply::Prompt(self.loaded.prepare(&scope, &text)?))
            }
            JobKind::Update(input) => Ok(JobReply::Update(self.loaded.observe(input)?)),
            JobKind::Turn(end) => Ok(JobReply::Update(self.loaded.finish(end)?)),
            JobKind::Decide(query) => {
                let outcome = self.loaded.permissions.decide(&Query {
                    kind: query.kind,
                    command: query.command.as_deref(),
                    paths: &query.paths,
                    project: &query.project,
                    config: self.config_dir.as_deref(),
                    agent: query.agent.as_deref(),
                    bot_id: query.bot_id.as_deref(),
                    source: query.source,
                    tool: query.tool.as_deref(),
                });
                Ok(JobReply::Decide(outcome))
            }
            JobKind::Wait(scope) => {
                let project = if scope.project.as_os_str().is_empty() {
                    None
                } else {
                    Some(scope.project.as_path())
                };
                let (timeout, unanswered) =
                    self.loaded
                        .permissions
                        .wait_for(&crate::permissions::WaitQuery {
                            agent: scope.agent.as_deref(),
                            bot_id: scope.bot_id.as_deref(),
                            source: scope.source,
                            project,
                        });
                Ok(JobReply::Wait {
                    timeout,
                    unanswered,
                })
            }
        }
    }

    fn reload(&mut self) -> Reload {
        let batch = load::read_files_lenient(self.config_dir.as_deref());
        let unchanged = batch.failed == self.seen_read_failed
            && if let Some(failed) = &self.last_failed_files {
                failed == &batch.files
            } else {
                batch.files == self.loaded.files
            };
        if unchanged {
            return Reload::Same;
        }
        match Loaded::open(self.config_dir.as_deref(), Arc::clone(&self.memory), true) {
            Ok(loaded) => {
                let regressed = self
                    .loaded
                    .valid_paths
                    .iter()
                    .any(|path| loaded.failed_paths.contains(path));
                self.seen_read_failed = batch.failed;
                if regressed {
                    self.last_failed_files = Some(batch.files);
                    let message = if loaded.issues.is_empty() {
                        "lua config failed".to_string()
                    } else {
                        loaded.issues.join("\n")
                    };
                    self.reported = issue_lines(&message);
                    Reload::Failed(message)
                } else {
                    self.reported = loaded.issues.clone();
                    self.loaded = loaded;
                    self.last_failed_files = None;
                    Reload::Applied
                }
            }
            Err(error) => {
                let message = error.to_string();
                self.reported = issue_lines(&message);
                Reload::Failed(message)
            }
        }
    }
}

fn issue_lines(message: &str) -> Vec<String> {
    let lines: Vec<String> = message
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect();
    if lines.is_empty() {
        vec!["lua config failed".to_string()]
    } else {
        lines
    }
}

fn read_failures(loaded: &Loaded) -> BTreeSet<PathBuf> {
    loaded
        .failed_paths
        .iter()
        .filter(|path| !loaded.files.iter().any(|(file, _)| file == *path))
        .cloned()
        .collect()
}

struct LoadSlots {
    permissions: Arc<Mutex<Permissions>>,
    agents: Arc<Mutex<Vec<AgentSpec>>>,
    services: Arc<Mutex<Vec<Spec>>>,
    jobs: Arc<Mutex<Vec<JobSpec>>>,
    chief: Arc<Mutex<ChiefSpec>>,
    bots: Arc<Mutex<Vec<BotSpec>>>,
    budgets: Arc<Mutex<HookBudget>>,
    worktrees: Arc<Mutex<WorktreeConfig>>,
}

struct SlotSnap {
    permissions: Permissions,
    agents: Vec<AgentSpec>,
    services: Vec<Spec>,
    jobs: Vec<JobSpec>,
    chief: ChiefSpec,
    bots: Vec<BotSpec>,
    budgets: HookBudget,
    worktrees: WorktreeConfig,
    job_names: Vec<String>,
}

impl LoadSlots {
    fn snap(&self, lua: &Lua) -> Result<SlotSnap, LuaError> {
        Ok(SlotSnap {
            permissions: self
                .permissions
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .clone(),
            agents: self
                .agents
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .clone(),
            services: self
                .services
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .clone(),
            jobs: self
                .jobs
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .clone(),
            chief: self
                .chief
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .clone(),
            bots: self
                .bots
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .clone(),
            budgets: *self
                .budgets
                .lock()
                .unwrap_or_else(|poison| poison.into_inner()),
            worktrees: self
                .worktrees
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .clone(),
            job_names: job_names(lua)?,
        })
    }

    fn restore(&self, lua: &Lua, snap: &SlotSnap) -> Result<(), LuaError> {
        *self
            .permissions
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = snap.permissions.clone();
        *self
            .agents
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = snap.agents.clone();
        *self
            .services
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = snap.services.clone();
        *self
            .jobs
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = snap.jobs.clone();
        *self
            .chief
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = snap.chief.clone();
        *self
            .bots
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = snap.bots.clone();
        *self
            .budgets
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = snap.budgets;
        *self
            .worktrees
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = snap.worktrees.clone();
        let funcs: Table = lua
            .named_registry_value("mancer_job_fns")
            .map_err(lua_message)?;
        let mut current = Vec::new();
        for pair in funcs.pairs::<String, Value>() {
            let (key, _) = pair.map_err(lua_message)?;
            current.push(key);
        }
        for key in current {
            if !snap.job_names.iter().any(|name| name == &key) {
                funcs.set(key, Value::Nil).map_err(lua_message)?;
            }
        }
        Ok(())
    }
}

fn job_names(lua: &Lua) -> Result<Vec<String>, LuaError> {
    let funcs: Table = lua
        .named_registry_value("mancer_job_fns")
        .map_err(lua_message)?;
    let mut names = Vec::new();
    for pair in funcs.pairs::<String, Value>() {
        let (key, _) = pair.map_err(lua_message)?;
        names.push(key);
    }
    Ok(names)
}

struct FileLedger {
    issues: Vec<String>,
    valid_paths: BTreeSet<PathBuf>,
    failed_paths: BTreeSet<PathBuf>,
}

fn keep_file(
    lenient: bool,
    path: &Path,
    snap: &SlotSnap,
    lua: &Lua,
    slots: &LoadSlots,
    result: Result<(), LuaError>,
    ledger: &mut FileLedger,
) -> Result<(), LuaError> {
    match result {
        Ok(()) => {
            ledger.valid_paths.insert(path.to_path_buf());
            Ok(())
        }
        Err(error) => {
            slots.restore(lua, snap)?;
            ledger.failed_paths.insert(path.to_path_buf());
            let issue = format!("{}: {error}", path.display());
            if lenient {
                ledger.issues.push(issue);
                Ok(())
            } else {
                Err(LuaError::Message(issue))
            }
        }
    }
}

impl Loaded {
    fn open(
        config_dir: Option<&Path>,
        memory: Arc<dyn MemoryStore>,
        lenient: bool,
    ) -> Result<Self, LuaError> {
        let (files, mut ledger) = if lenient {
            let batch = load::read_files_lenient(config_dir);
            (
                batch.files,
                FileLedger {
                    issues: batch.issues,
                    valid_paths: BTreeSet::new(),
                    failed_paths: batch.failed,
                },
            )
        } else {
            (
                load::read_files(config_dir)?,
                FileLedger {
                    issues: Vec::new(),
                    valid_paths: BTreeSet::new(),
                    failed_paths: BTreeSet::new(),
                },
            )
        };
        let libs = StdLib::COROUTINE | StdLib::TABLE | StdLib::STRING | StdLib::UTF8 | StdLib::MATH;
        let lua = Lua::new_with(libs, LuaOptions::default()).map_err(lua_message)?;
        let budget = Arc::new(Mutex::new(None));
        let active_session = Arc::new(Mutex::new(String::new()));
        let slots = LoadSlots {
            permissions: Arc::new(Mutex::new(Permissions::empty())),
            agents: Arc::new(Mutex::new(Vec::new())),
            services: Arc::new(Mutex::new(Vec::new())),
            jobs: Arc::new(Mutex::new(Vec::new())),
            chief: Arc::new(Mutex::new(ChiefSpec::default())),
            bots: Arc::new(Mutex::new(Vec::new())),
            budgets: Arc::new(Mutex::new(HookBudget::default())),
            worktrees: Arc::new(Mutex::new(WorktreeConfig::default())),
        };
        host::install_host(
            &lua,
            Arc::clone(&memory),
            Arc::clone(&active_session),
            host::HostSlots {
                permissions: Arc::clone(&slots.permissions),
                agents: Arc::clone(&slots.agents),
                services: Arc::clone(&slots.services),
                jobs: Arc::clone(&slots.jobs),
                chief: Arc::clone(&slots.chief),
                bots: Arc::clone(&slots.bots),
                budgets: Arc::clone(&slots.budgets),
                worktrees: Arc::clone(&slots.worktrees),
                kv_path: config_dir.map(|dir| dir.join("lua_kv.json")),
            },
            Arc::clone(&budget),
        )?;
        let catalog = config_dir.map(|dir| dir.join("agents.lua"));
        let config = files.iter().find(|(path, _)| path.ends_with("config.lua"));
        if let Some((path, text)) = config {
            let snap = slots.snap(&lua)?;
            let result = lua
                .load(text)
                .set_name(path.display().to_string())
                .exec()
                .map_err(lua_message);
            keep_file(lenient, path, &snap, &lua, &slots, result, &mut ledger)?;
        }
        if let Some(path) = catalog.as_ref().filter(|path| path.is_file())
            && let Some(text) = files
                .iter()
                .find(|(candidate, _)| candidate == path)
                .map(|(_, text)| text.as_str())
        {
            let snap = slots.snap(&lua)?;
            let result = {
                *slots
                    .agents
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner()) = Vec::new();
                lua.load(text)
                    .set_name(path.display().to_string())
                    .exec()
                    .map_err(lua_message)
            };
            keep_file(lenient, path, &snap, &lua, &slots, result, &mut ledger)?;
        }
        for (path, text) in files.iter().filter(|(path, _)| bots::is_bot_source(path)) {
            let snap = slots.snap(&lua)?;
            let result = lua
                .load(text)
                .set_name(path.display().to_string())
                .exec()
                .map_err(lua_message);
            keep_file(lenient, path, &snap, &lua, &slots, result, &mut ledger)?;
        }
        for (path, text) in files
            .iter()
            .filter(|(path, _)| is_service_source(path) || is_user_automation(path))
        {
            let snap = slots.snap(&lua)?;
            let result = jobs::apply_origin(&lua, path, text)
                .map_err(lua_message)
                .and_then(|_| {
                    let loaded = slots
                        .jobs
                        .lock()
                        .unwrap_or_else(|poison| poison.into_inner())
                        .len();
                    lua.load(text)
                        .set_name(path.display().to_string())
                        .exec()
                        .map_err(lua_message)?;
                    jobs::fill_loaded(&slots.jobs, text, loaded);
                    Ok(())
                });
            keep_file(lenient, path, &snap, &lua, &slots, result, &mut ledger)?;
        }
        let service_specs = match services::finish(&slots.services) {
            Ok(specs) => specs,
            Err(error) => {
                let issue = format!("services: {}", lua_message(error));
                if lenient {
                    ledger.issues.push(issue);
                    Vec::new()
                } else {
                    return Err(LuaError::Message(issue));
                }
            }
        };
        let job_specs = match jobs::finish(&slots.jobs) {
            Ok(specs) => specs,
            Err(error) => {
                let issue = format!("jobs: {}", lua_message(error));
                if lenient {
                    ledger.issues.push(issue);
                    Vec::new()
                } else {
                    return Err(LuaError::Message(issue));
                }
            }
        };
        let list = lua.create_table().map_err(lua_message)?;
        for (path, text) in files.iter().filter(|(path, _)| {
            path.extension().is_some_and(|ext| ext == "lua")
                && !path.ends_with("config.lua")
                && catalog.as_ref() != Some(path)
                && !is_service_source(path)
                && !is_user_automation(path)
                && !bots::is_bot_source(path)
        }) {
            let snap = slots.snap(&lua)?;
            let result = lua
                .load(text)
                .set_name(path.display().to_string())
                .eval::<Table>()
                .map_err(lua_message);
            let table = result.as_ref().ok().cloned();
            keep_file(
                lenient,
                path,
                &snap,
                &lua,
                &slots,
                result.map(|_| ()),
                &mut ledger,
            )?;
            if let Some(table) = table {
                let len = list.raw_len();
                list.raw_set(len + 1, table).map_err(lua_message)?;
            }
        }
        lua.set_named_registry_value("mancer_middleware", list)
            .map_err(lua_message)?;
        let permissions = {
            let mut slot = slots
                .permissions
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            slot.ensure_global_default()?;
            slot.clone()
        };
        let agents = slots
            .agents
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone();
        let chief = slots
            .chief
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone();
        let bots = slots
            .bots
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone();
        let budgets = *slots
            .budgets
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let worktrees = slots
            .worktrees
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone();
        Ok(Self {
            lua,
            budget,
            active_session,
            permissions,
            agents,
            services: service_specs,
            jobs: job_specs,
            chief,
            bots,
            budgets,
            worktrees,
            files,
            issues: ledger.issues,
            valid_paths: ledger.valid_paths,
            failed_paths: ledger.failed_paths,
        })
    }

    fn prepare(&self, scope: &HookScope, text: &str) -> Result<PromptEffect, LuaError> {
        self.set_session(&scope.session);
        let mut current = text.to_string();
        let mut notes = Vec::new();
        let mut aborted = None;
        let list: Table = self
            .lua
            .named_registry_value("mancer_middleware")
            .map_err(lua_message)?;
        for value in list.sequence_values::<Table>() {
            let spec = value.map_err(lua_message)?;
            if !host::applies(&spec, &scope.agent)? {
                continue;
            }
            let Some(function) = spec
                .get::<Option<Function>>("on_prompt")
                .map_err(lua_message)?
            else {
                continue;
            };
            let fail_closed = host::fail_closed(&spec)?;
            let ctx = host::context(&self.lua, scope)?;
            let prompt = host::Prompt {
                text: current.clone(),
            };
            let result = with_budget(&self.budget, self.budgets.prompt, || {
                function.call::<Value>((ctx, prompt)).map_err(lua_message)
            });
            match result {
                Ok(value) => current = host::prompt_text(value)?,
                Err(error) if !fail_closed => notes.push(HookNote {
                    message: cap(&error.to_string()),
                }),
                Err(error) => {
                    aborted = Some(cap(&error.to_string()));
                    break;
                }
            }
        }
        Ok(PromptEffect {
            injected: current != text,
            text: current,
            notes,
            aborted,
        })
    }

    fn observe(&self, input: UpdateInput) -> Result<UpdateEffect, LuaError> {
        self.set_session(&input.scope.session);
        let mut notes = Vec::new();
        let mut aborted = None;
        let mut current = input.text.clone();
        let mut replaced = false;
        let list: Table = self
            .lua
            .named_registry_value("mancer_middleware")
            .map_err(lua_message)?;
        for value in list.sequence_values::<Table>() {
            let spec = value.map_err(lua_message)?;
            if !host::applies(&spec, &input.scope.agent)? {
                continue;
            }
            if !host::subscribed(&spec, &input.kind)? {
                continue;
            }
            let Some(function) = spec
                .get::<Option<Function>>("on_update")
                .map_err(lua_message)?
            else {
                continue;
            };
            let fail_closed = host::fail_closed(&spec)?;
            let result = with_budget(&self.budget, self.budgets.update, || {
                let ctx = host::context(&self.lua, &input.scope)?;
                let update = self.lua.create_table().map_err(lua_message)?;
                update
                    .set("type", input.kind.as_str())
                    .map_err(lua_message)?;
                update.set("text", current.as_str()).map_err(lua_message)?;
                update
                    .set("tool_id", input.tool_id.as_str())
                    .map_err(lua_message)?;
                update
                    .set("tool_input", input.tool_input.as_str())
                    .map_err(lua_message)?;
                update
                    .set("tool_output", input.tool_output.as_str())
                    .map_err(lua_message)?;
                let returned = function.call::<Value>((ctx, update)).map_err(lua_message)?;
                if let Value::String(text) = returned {
                    let text = text.to_str().map_err(lua_message)?.to_string();
                    if text.len() > 8_000 {
                        return Err(LuaError::Message("redaction is too long".to_string()));
                    }
                    current = text;
                    replaced = true;
                }
                Ok(())
            });
            match result {
                Ok(()) => {}
                Err(error) if !fail_closed => notes.push(HookNote {
                    message: cap(&error.to_string()),
                }),
                Err(error) => {
                    aborted = Some(cap(&error.to_string()));
                    break;
                }
            }
        }
        Ok(UpdateEffect {
            notes,
            aborted,
            replacement: replaced.then_some(current),
        })
    }

    fn finish(&self, end: TurnEnd) -> Result<UpdateEffect, LuaError> {
        self.run_hook(&end.scope, self.budgets.turn, |spec, lua| {
            let Some(function) = spec
                .get::<Option<Function>>("on_turn_end")
                .map_err(lua_message)?
            else {
                return Ok(());
            };
            let ctx = host::context(lua, &end.scope)?;
            let turn = lua.create_table().map_err(lua_message)?;
            turn.set("prompt", end.prompt.as_str())
                .map_err(lua_message)?;
            turn.set("reply", end.reply.as_str()).map_err(lua_message)?;
            turn.set("source", end.scope.source.as_str())
                .map_err(lua_message)?;
            turn.set("ok", end.ok).map_err(lua_message)?;
            function
                .call::<()>((ctx, end.transcript.as_str(), turn))
                .map_err(lua_message)
        })
    }

    fn run_hook(
        &self,
        scope: &HookScope,
        budget: Duration,
        hook: impl Fn(&Table, &Lua) -> Result<(), LuaError>,
    ) -> Result<UpdateEffect, LuaError> {
        self.set_session(&scope.session);
        let mut notes = Vec::new();
        let mut aborted = None;
        let list: Table = self
            .lua
            .named_registry_value("mancer_middleware")
            .map_err(lua_message)?;
        for value in list.sequence_values::<Table>() {
            let spec = value.map_err(lua_message)?;
            if !host::applies(&spec, &scope.agent)? {
                continue;
            }
            let fail_closed = host::fail_closed(&spec)?;
            let result = with_budget(&self.budget, budget, || hook(&spec, &self.lua));
            match result {
                Ok(()) => {}
                Err(error) if !fail_closed => notes.push(HookNote {
                    message: cap(&error.to_string()),
                }),
                Err(error) => {
                    aborted = Some(cap(&error.to_string()));
                    break;
                }
            }
        }
        Ok(UpdateEffect {
            notes,
            aborted,
            replacement: None,
        })
    }

    fn set_session(&self, session: &str) {
        *self
            .active_session
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = session.to_string();
    }
}

fn with_budget<T>(
    budget: &Mutex<Option<Instant>>,
    limit: Duration,
    body: impl FnOnce() -> Result<T, LuaError>,
) -> Result<T, LuaError> {
    *budget.lock().unwrap_or_else(|poison| poison.into_inner()) = Some(Instant::now() + limit);
    let result = body();
    *budget.lock().unwrap_or_else(|poison| poison.into_inner()) = None;
    result
}

fn budget_hook(budget: &Mutex<Option<Instant>>) -> mlua::Result<VmState> {
    let deadline = budget.lock().unwrap_or_else(|poison| poison.into_inner());
    if let Some(deadline) = *deadline
        && Instant::now() >= deadline
    {
        return Err(mlua::Error::external("the hook exceeded its time budget"));
    }
    Ok(VmState::Continue)
}

pub(super) fn lua_message(error: mlua::Error) -> LuaError {
    LuaError::Message(cap(&error.to_string()))
}

fn cap(message: &str) -> String {
    const MAX: usize = 400;
    let mut out = String::new();
    for ch in message.chars().take(MAX) {
        out.push(ch);
    }
    if message.chars().nth(MAX).is_some() {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::InMemoryStore;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::time::Instant;

    fn write_config(dir: &Path, config: &str, middleware: &str) -> Result<(), LuaError> {
        let middleware_dir = dir.join("middleware");
        fs::create_dir_all(&middleware_dir).map_err(|source| LuaError::Io {
            path: middleware_dir,
            source,
        })?;
        let config_path = dir.join("config.lua");
        fs::write(&config_path, config).map_err(|source| LuaError::Io {
            path: config_path,
            source,
        })?;
        let middleware_path = dir.join("middleware/memory.lua");
        fs::write(&middleware_path, middleware).map_err(|source| LuaError::Io {
            path: middleware_path,
            source,
        })?;
        Ok(())
    }

    #[test]
    fn memory_middleware_injects_only_a_primed_line() -> Result<(), LuaError> {
        let dir = std::env::temp_dir().join(format!("mancer-lua-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        write_config(
            &dir,
            "mancer.permissions({ preset = \"strict\", fallback = \"me\" })\n",
            include_str!("../../../../examples/config/middleware/memory.lua"),
        )?;
        let store = Arc::new(InMemoryStore::default());
        store.ingest("s", "invoice export is broken");
        let shared: Arc<dyn MemoryStore> = store.clone();
        let runtime = Runtime::open(Some(dir.clone()), shared)?;
        let plain = runtime.prepare_prompt("s", "invoice status", "harn", false)?;
        assert!(plain.aborted.is_none(), "{:?}", plain.aborted);
        assert!(!plain.injected);
        assert_eq!(plain.text, "invoice status");
        store.prime("s", "### Porque memory (retrieved)\nNick");
        let primed = runtime.prepare_prompt("s", "invoice status", "harn", false)?;
        assert!(primed.injected);
        assert!(primed.text.contains("Nick"));
        assert!(primed.text.contains("invoice status"));
        assert!(!primed.text.contains("invoice export is broken"));
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn chief_fails_at_load() -> Result<(), LuaError> {
        let dir = std::env::temp_dir().join(format!("mancer-lua-chief-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).map_err(|source| LuaError::Io {
            path: dir.clone(),
            source,
        })?;
        let config = dir.join("config.lua");
        fs::write(&config, "mancer.permissions({ fallback = \"chief\" })\n").map_err(|source| {
            LuaError::Io {
                path: config,
                source,
            }
        })?;
        let error = Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()));
        let _ = fs::remove_dir_all(&dir);
        match error {
            Err(LuaError::Message(message)) if message.contains("chief") => Ok(()),
            Err(error) => Err(error),
            Ok(_) => Err(LuaError::Message(
                "the chief decider was accepted".to_string(),
            )),
        }
    }

    #[test]
    fn the_example_config_registers_the_hello_service() -> Result<(), LuaError> {
        let config = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/config");
        let runtime = Runtime::open(Some(config), Arc::new(InMemoryStore::default()))?;
        let specs = runtime.services()?;
        let Some(hello) = specs.iter().find(|spec| spec.name == "hello") else {
            return Err(LuaError::Message(
                "the hello service is missing".to_string(),
            ));
        };
        if !hello.run.contains("examples/hello/server.py") {
            return Err(LuaError::Message(hello.run.clone()));
        }
        let mancer_services::Health::Http { url, .. } = &hello.health else {
            return Err(LuaError::Message(
                "the hello health check is not http".to_string(),
            ));
        };
        if !url.contains("${port}") {
            return Err(LuaError::Message(url.clone()));
        }
        Ok(())
    }

    #[test]
    fn a_closed_hook_aborts_and_an_open_loop_keeps_the_prompt() -> Result<(), LuaError> {
        let dir = std::env::temp_dir().join(format!("mancer-lua-loop-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        write_config(
            &dir,
            "mancer.permissions({ preset = \"strict\" })\n",
            r#"
return mancer.middleware({
  name = "loop",
  fail = "open",
  on_prompt = function()
    while true do end
  end,
})
"#,
        )?;
        let runtime = Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()))?;
        let started = Instant::now();
        let effect = runtime.prepare_prompt("s", "keep me", "stub", false)?;
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(effect.text, "keep me");
        assert!(effect.aborted.is_none());
        assert!(!effect.notes.is_empty());
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn loadfile_is_nil_and_a_coroutine_loop_does_not_own_the_next_call() -> Result<(), LuaError> {
        let dir = std::env::temp_dir().join(format!("mancer-lua-seal-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        write_config(
            &dir,
            "assert(loadfile == nil)\nassert(load == nil)\nassert(dofile == nil)\nmancer.permissions({ preset = \"strict\" })\n",
            r#"
return mancer.middleware({
  name = "spin",
  fail = "open",
  on_prompt = function()
    coroutine.wrap(function()
      while true do end
    end)()
  end,
})
"#,
        )?;
        let runtime = Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()))?;
        let started = Instant::now();
        let effect = runtime.prepare_prompt("s", "first", "stub", false)?;
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(effect.aborted.is_none());
        let next = runtime.prepare_prompt("s", "second", "stub", false)?;
        assert_eq!(next.text, "second");
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn a_service_loads_and_a_broken_file_keeps_the_previous_spec() -> Result<(), LuaError> {
        let dir = std::env::temp_dir().join(format!("mancer-lua-svc-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let services = dir.join("services");
        fs::create_dir_all(&services).map_err(|source| LuaError::Io {
            path: services.clone(),
            source,
        })?;
        let project = std::env::temp_dir()
            .canonicalize()
            .map_err(|source| LuaError::Io {
                path: std::env::temp_dir(),
                source,
            })?;
        let source = format!(
            "mancer.service({{ name = \"api\", project = \"{}\", run = \"sleep 30\" }})\n",
            project.display()
        );
        let path = services.join("api.lua");
        fs::write(&path, source).map_err(|source| LuaError::Io {
            path: path.clone(),
            source,
        })?;
        let runtime = Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()))?;
        let specs = runtime.services()?;
        if specs.len() != 1 || specs[0].name != "api" {
            return Err(LuaError::Message("the service did not load".to_string()));
        }
        let broken = services.join("bad.lua");
        fs::write(&broken, "mancer.service({\n").map_err(|source| LuaError::Io {
            path: broken,
            source,
        })?;
        match runtime.reload_if_changed()? {
            Reload::Applied => {}
            other => {
                return Err(LuaError::Message(format!("reload was {other:?}")));
            }
        }
        let specs = runtime.services()?;
        if specs.len() != 1 || specs[0].name != "api" {
            return Err(LuaError::Message(
                "the broken file replaced the service".to_string(),
            ));
        }
        let issues = runtime.diagnostics()?;
        if !issues.iter().any(|issue| issue.contains("bad.lua")) {
            return Err(LuaError::Message(format!("issues were {issues:?}")));
        }
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn a_user_schedule_and_an_agent_trigger_load() -> Result<(), LuaError> {
        let dir = std::env::temp_dir().join(format!("mancer-lua-job-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let automations = dir.join("automations");
        let agent = automations.join("agent");
        fs::create_dir_all(&agent).map_err(|source| LuaError::Io {
            path: agent.clone(),
            source,
        })?;
        let user = automations.join("triage.lua");
        fs::write(
            &user,
            "mancer.every(\"daily 08:00\", { name = \"triage\", catch_up = \"once\" }, function(ctx)\n  ctx:session({ agent = \"mine\", project = \"acme\", prompt = \"Triage\", worktree = true })\nend)\n",
        )
        .map_err(|source| LuaError::Io {
            path: user,
            source,
        })?;
        let owned = agent.join("crash.lua");
        fs::write(
            &owned,
            "-- @mancer created_by harn\n-- @mancer session thread-1\n-- @mancer reason watch crashes\nmancer.on(\"service.crashed\", { name = \"on-crash\" }, function(ctx, ev)\n  ctx:session({ agent = \"claude-code\", project = ev.service.name, prompt = \"Read the logs\" })\nend)\n",
        )
        .map_err(|source| LuaError::Io {
            path: owned,
            source,
        })?;
        let runtime = Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()))?;
        let jobs = runtime.jobs()?;
        if jobs.len() != 2 {
            return Err(LuaError::Message(format!("loaded {} jobs", jobs.len())));
        }
        let fired = runtime.fire_job("triage", "", "")?;
        assert_eq!(fired.agent, "mine");
        assert_eq!(fired.project.as_deref(), Some("acme"));
        if !fired.result.contains("agent=mine") || !fired.emits.is_empty() || !fired.worktree {
            return Err(LuaError::Message(fired.result));
        }
        if !fired.result.contains("worktree=true") {
            return Err(LuaError::Message(fired.result));
        }
        let crashed = runtime.fire_job("on-crash", "service.crashed", "api")?;
        assert_eq!(crashed.agent, "claude-code");
        assert_eq!(crashed.project.as_deref(), Some("api"));
        if !crashed.result.contains("project=api") {
            return Err(LuaError::Message(crashed.result));
        }
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn a_habits_callback_requests_a_review_and_no_session() -> Result<(), LuaError> {
        let dir = std::env::temp_dir().join(format!(
            "mancer-lua-habits-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&dir);
        let automations = dir.join("automations");
        fs::create_dir_all(&automations).map_err(|source| LuaError::Io {
            path: automations.clone(),
            source,
        })?;
        let file = automations.join("habits.lua");
        fs::write(
            &file,
            "-- @mancer managed\nmancer.every(\"daily 08:00\", {\n  name = \"habits\",\n  catch_up = \"skip\",\n  overlap = \"skip\",\n  rate = \"24h\",\n}, function(ctx)\n  ctx:habits()\nend)\n",
        )
        .map_err(|source| LuaError::Io { path: file, source })?;
        let runtime = Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()))?;
        let fired = runtime.fire_job("habits", "", "")?;
        if !fired.habits || !fired.prompt.is_empty() || fired.worktree {
            return Err(LuaError::Message(fired.result));
        }
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn ctx_session_accepts_bot_and_chief_and_rejects_reserved_bot() -> Result<(), LuaError> {
        let dir = std::env::temp_dir().join(format!("mancer-lua-bot-job-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let automations = dir.join("automations");
        fs::create_dir_all(&automations).map_err(|source| LuaError::Io {
            path: automations.clone(),
            source,
        })?;
        let file = automations.join("bots.lua");
        fs::write(
            &file,
            r#"
mancer.every("daily 09:00", { name = "bot-qa" }, function(ctx)
  ctx:session({ agent = "bot:qa-1", project = "/tmp/repo", prompt = "Run smoke" })
end)
mancer.every("daily 10:00", { name = "chief-check" }, function(ctx)
  ctx:session({ agent = "chief", prompt = "Review queue" })
end)
mancer.every("daily 11:00", { name = "bad-bot" }, function(ctx)
  ctx:session({ agent = "bot:owner", prompt = "Nope" })
end)
"#,
        )
        .map_err(|source| LuaError::Io { path: file, source })?;
        let runtime = Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()))?;
        let bot_fire = runtime.fire_job("bot-qa", "", "")?;
        assert_eq!(bot_fire.agent, "bot:qa-1");
        assert_eq!(bot_fire.project.as_deref(), Some("/tmp/repo"));
        let chief_fire = runtime.fire_job("chief-check", "", "")?;
        assert_eq!(chief_fire.agent, "chief");
        assert_eq!(chief_fire.project, None);
        assert!(runtime.fire_job("bad-bot", "", "").is_err());
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[tokio::test]
    async fn async_hooks_isolate_turn_keys_and_do_not_block_tokio() -> Result<(), LuaError> {
        let dir = std::env::temp_dir().join(format!("mancer-lua-async-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let automations = dir.join("automations");
        fs::create_dir_all(&automations).map_err(|source| LuaError::Io {
            path: automations.clone(),
            source,
        })?;
        fs::write(
            automations.join("nightly.lua"),
            "-- @mancer managed\nmancer.every(\"daily 01:00\", { name = \"nightly\" }, function(ctx)\n  ctx:session({ agent = \"bot:nightly\", project = \"/srv/app\", prompt = \"Sweep\", worktree = true })\nend)\n",
        )
        .map_err(|source| LuaError::Io {
            path: automations.join("nightly.lua"),
            source,
        })?;
        write_config(
            &dir,
            "mancer.permissions({ preset = \"balanced\" })\n",
            r#"
return mancer.middleware({
  name = "turn-key-echo",
  fail = "closed",
  on_prompt = function(ctx, prompt)
    local recalled = mancer.memory.recall(ctx.session, prompt.text)
    if recalled ~= "" then
      return "[" .. ctx.session .. ":" .. recalled .. "] " .. prompt.text
    end
    return "[" .. ctx.session .. "] " .. prompt.text
  end,
  on_turn_end = function(ctx, transcript)
    mancer.memory.ingest(ctx.session, ctx.session .. "=" .. transcript)
  end,
})
"#,
        )?;
        let store = Arc::new(InMemoryStore::default());
        store.prime("agent:harn:t-a", "mem-a");
        store.prime("bot:qa-1:t-b", "mem-b");
        let shared: Arc<dyn MemoryStore> = store.clone();
        let runtime = Arc::new(Runtime::open(Some(dir.clone()), shared)?);

        let rt_a = Arc::clone(&runtime);
        let rt_b = Arc::clone(&runtime);
        let (effect_a, effect_b) = tokio::join!(
            rt_a.prepare_prompt_async("agent:harn:t-a", "hello a", "harn", false),
            rt_b.prepare_prompt_async("bot:qa-1:t-b", "hello b", "bot:qa-1", false),
        );
        let effect_a = effect_a?;
        let effect_b = effect_b?;
        assert_eq!(effect_a.text, "[agent:harn:t-a:mem-a] hello a");
        assert_eq!(effect_b.text, "[bot:qa-1:t-b:mem-b] hello b");

        let obs = runtime
            .observe_update_async("agent:harn:t-a", "harn", "assistant", "chunk")
            .await?;
        assert!(obs.aborted.is_none());

        let (end_a, end_b) = tokio::join!(
            runtime.finish_turn_async("agent:harn:t-a", "harn", "done-a", false),
            runtime.finish_turn_async("bot:qa-1:t-b", "bot:qa-1", "done-b", false),
        );
        assert!(end_a?.aborted.is_none());
        assert!(end_b?.aborted.is_none());
        assert_eq!(
            store.lines("agent:harn:t-a"),
            vec!["agent:harn:t-a=done-a".to_string()]
        );
        assert_eq!(
            store.lines("bot:qa-1:t-b"),
            vec!["bot:qa-1:t-b=done-b".to_string()]
        );

        let decision = runtime
            .decide_async(ToolKind::Execute, Some("cargo check"), &[], &dir)
            .await?;
        assert_eq!(decision, Outcome::Allow);

        let jobs = runtime.jobs_async().await?;
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].agent, "bot:nightly");
        assert!(jobs[0].worktree);

        let fired = runtime.fire_job_async("nightly", "", "").await?;
        assert_eq!(fired.agent, "bot:nightly");
        assert_eq!(fired.project.as_deref(), Some("/srv/app"));
        assert!(fired.worktree);

        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn an_agent_stores_its_system_string() -> Result<(), LuaError> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("mancer-lua-system-{}-{nanos}", std::process::id(),));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).map_err(|source| LuaError::Io {
            path: dir.clone(),
            source,
        })?;
        let config = dir.join("config.lua");
        fs::write(
            &config,
            "mancer.agent({ name = \"harn\", argv = { \"harn\", \"acp\" }, system = \"Prefer small diffs.\" })\n",
        )
        .map_err(|source| LuaError::Io {
            path: config.clone(),
            source,
        })?;
        let runtime = Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()))?;
        let agents = runtime.agents()?;
        if agents.len() != 1 || agents[0].system != "Prefer small diffs." {
            return Err(LuaError::Message(format!("system was {agents:?}")));
        }
        fs::write(
            &config,
            "mancer.agent({ name = \"harn\", argv = { \"harn\", \"acp\" } })\n",
        )
        .map_err(|source| LuaError::Io {
            path: config.clone(),
            source,
        })?;
        let runtime = Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()))?;
        let agents = runtime.agents()?;
        if agents.len() != 1 || !agents[0].system.is_empty() {
            return Err(LuaError::Message(format!("empty system was {agents:?}")));
        }
        fs::write(
            &config,
            "mancer.agent({ name = \"harn\", argv = { \"harn\", \"acp\" }, system = \"bad\\0\" })\n",
        )
        .map_err(|source| LuaError::Io {
            path: config,
            source,
        })?;
        let error = Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()));
        let _ = fs::remove_dir_all(&dir);
        match error {
            Err(LuaError::Message(message)) if message.contains("system prompt is invalid") => {
                Ok(())
            }
            Err(error) => Err(error),
            Ok(_) => Err(LuaError::Message(
                "a system prompt with a NUL byte was accepted".to_string(),
            )),
        }
    }

    #[test]
    fn two_agent_calls_append_and_the_catalog_replaces_them() -> Result<(), LuaError> {
        let dir = std::env::temp_dir().join(format!("mancer-lua-agents-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).map_err(|source| LuaError::Io {
            path: dir.clone(),
            source,
        })?;
        let config = dir.join("config.lua");
        fs::write(
            &config,
            "mancer.agent({ argv = { \"harn\", \"acp\" } })\nmancer.agent({ name = \"codex\", argv = { \"codex-acp\" } })\n",
        )
        .map_err(|source| LuaError::Io {
            path: config,
            source,
        })?;
        let runtime = Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()))?;
        let agents = runtime.agents()?;
        if agents.len() != 2 || agents[0].name != "harn" || agents[1].name != "codex" {
            return Err(LuaError::Message(format!("agents were {agents:?}")));
        }
        let catalog = dir.join("agents.lua");
        fs::write(
            &catalog,
            "mancer.agent({ name = \"claude-code\", argv = { \"claude-agent-acp\" } })\n",
        )
        .map_err(|source| LuaError::Io {
            path: catalog,
            source,
        })?;
        let runtime = Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()))?;
        let agents = runtime.agents()?;
        if agents.len() != 1 || agents[0].name != "claude-code" {
            return Err(LuaError::Message(format!("catalog agents were {agents:?}")));
        }
        fs::write(
            dir.join("agents.lua"),
            "mancer.agent({ name = \"harn\", argv = { \"harn\", \"acp\" } })\nmancer.agent({ name = \"harn\", argv = { \"harn\" } })\n",
        )
        .map_err(|source| LuaError::Io {
            path: dir.join("agents.lua"),
            source,
        })?;
        let error = Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()));
        let _ = fs::remove_dir_all(&dir);
        match error {
            Err(LuaError::Message(message)) if message.contains("duplicate agent name") => Ok(()),
            Err(error) => Err(error),
            Ok(_) => Err(LuaError::Message(
                "a duplicate agent name was accepted".to_string(),
            )),
        }
    }

    #[test]
    fn chief_bots_agents_and_scopes_load_and_reload() -> Result<(), LuaError> {
        let dir = std::env::temp_dir().join(format!("mancer-lua-custom-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let bots = dir.join("bots");
        fs::create_dir_all(&bots).map_err(|source| LuaError::Io {
            path: bots.clone(),
            source,
        })?;
        fs::write(
            bots.join("qa.lua"),
            "mancer.bot({ id = \"qa\", name = \"QA\", vm_mode = \"coding\", role_prompt = \"Find bugs\", wake_prompt = \"Check the build\" })\n",
        )
        .map_err(|source| LuaError::Io {
            path: bots.join("qa.lua"),
            source,
        })?;
        write_config(
            &dir,
            r#"
mancer.permissions({ preset = "trusting", fallback = "me" })
mancer.permissions.for_agent("harn", {
  rules = { { kind = "execute", tool = "rm", decide = "deny" } },
})
mancer.chief({
  system = "Stay short",
  system_mode = "replace",
  model = "stub-model",
  max_rounds = 4,
  tools = { "bots_list" },
})
mancer.agent({
  name = "harn",
  argv = { "harn", "acp" },
  model = "stub-model",
  default_folder = "/tmp",
  env = { MANCER_EXTRA = "1" },
  require_review = true,
})
"#,
            "return mancer.middleware({ name = \"noop\" })\n",
        )?;
        let runtime = Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()))?;
        let chief = runtime.chief()?;
        assert_eq!(chief.system.as_deref(), Some("Stay short"));
        assert_eq!(chief.system_mode, crate::SystemMode::Replace);
        assert_eq!(chief.max_rounds, 4);
        assert_eq!(
            chief.tools.as_deref(),
            Some(["bots_list".to_string()].as_slice())
        );
        let bots = runtime.bots()?;
        assert_eq!(bots.len(), 1);
        assert_eq!(bots[0].id, "qa");
        assert_eq!(bots[0].wake_prompt, "Check the build");
        let agents = runtime.agents()?;
        assert!(agents[0].require_review);
        assert_eq!(
            agents[0].env,
            vec![("MANCER_EXTRA".to_string(), "1".to_string())]
        );
        let project = PathBuf::from("/tmp");
        let denied = runtime.decide_query(DecideQuery {
            kind: ToolKind::Execute,
            command: Some("rm -rf .".to_string()),
            paths: Vec::new(),
            project: project.clone(),
            agent: Some("harn".to_string()),
            bot_id: None,
            source: PermissionSource::Manual,
            tool: Some("rm".to_string()),
        })?;
        assert_eq!(denied, Outcome::Deny);
        let allowed = runtime.decide_query(DecideQuery {
            kind: ToolKind::Execute,
            command: Some("ls".to_string()),
            paths: Vec::new(),
            project,
            agent: Some("codex".to_string()),
            bot_id: None,
            source: PermissionSource::Manual,
            tool: Some("ls".to_string()),
        })?;
        assert_eq!(allowed, Outcome::Allow);
        fs::write(
            dir.join("config.lua"),
            "mancer.permissions({ preset = \"strict\" })\nmancer.chief({ max_rounds = 2 })\n",
        )
        .map_err(|source| LuaError::Io {
            path: dir.join("config.lua"),
            source,
        })?;
        assert_eq!(runtime.reload_if_changed()?, Reload::Applied);
        assert_eq!(runtime.chief()?.max_rounds, 2);
        fs::write(
            dir.join("config.lua"),
            "mancer.chief({ tools = { \"nope\" } })\n",
        )
        .map_err(|source| LuaError::Io {
            path: dir.join("config.lua"),
            source,
        })?;
        match Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default())) {
            Err(LuaError::Message(message)) if message.contains("nope") => {}
            Err(error) => return Err(error),
            Ok(_) => {
                return Err(LuaError::Message(
                    "an unknown chief tool was accepted".to_string(),
                ));
            }
        }
        fs::write(
            dir.join("agents.lua"),
            "mancer.agent({ name = \"harn\", argv = { \"harn\" }, env = { LD_PRELOAD = \"x\" } })\n",
        )
        .map_err(|source| LuaError::Io {
            path: dir.join("agents.lua"),
            source,
        })?;
        fs::write(
            dir.join("config.lua"),
            "mancer.permissions({ preset = \"strict\" })\n",
        )
        .map_err(|source| LuaError::Io {
            path: dir.join("config.lua"),
            source,
        })?;
        match Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default())) {
            Err(LuaError::Message(message)) if message.contains("LD_PRELOAD") => {}
            Err(error) => return Err(error),
            Ok(_) => {
                return Err(LuaError::Message(
                    "a loader env key was accepted".to_string(),
                ));
            }
        }
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn hooks_redact_turns_and_kv_survives_reload() -> Result<(), LuaError> {
        let dir = std::env::temp_dir().join(format!("mancer-lua-hook-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        write_config(
            &dir,
            "mancer.permissions({ preset = \"strict\" })\nmancer.config({ prompt_budget_ms = 10 })\n",
            r#"
return mancer.middleware({
  name = "redact",
  fail = "closed",
  subscribe = { "tool" },
  on_update = function(ctx, update)
    if update.tool_id == "t1" then
      return "redacted"
    end
  end,
  on_turn_end = function(ctx, transcript, turn)
    mancer.kv.set("turn", turn.prompt .. "/" .. turn.reply .. "/" .. tostring(turn.ok) .. "/" .. ctx.source)
  end,
  on_prompt = function(ctx, prompt)
    if prompt.text == "store" then
      mancer.kv.set("note", "remembered")
    end
    return prompt
  end,
})
"#,
        )?;
        let automations = dir.join("automations");
        fs::create_dir_all(&automations).map_err(|source| LuaError::Io {
            path: automations.clone(),
            source,
        })?;
        fs::write(
            automations.join("watch.lua"),
            "mancer.on(\"turn.finished\", { name = \"watch\" }, function(ctx, ev)\n  ctx:session({ agent = \"mine\", prompt = ev.agent .. \":\" .. tostring(ev.ok) })\nend)\n",
        )
        .map_err(|source| LuaError::Io {
            path: automations.join("watch.lua"),
            source,
        })?;
        let runtime = Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()))?;
        runtime.prepare_prompt("s", "store", "harn", false)?;
        let scope = HookScope {
            session: "s".to_string(),
            agent: "harn".to_string(),
            native_memory: false,
            source: "agent".to_string(),
            thread_id: "main".to_string(),
            project: "/tmp".to_string(),
            unattended: false,
        };
        let effect = runtime.observe_scoped(UpdateInput {
            scope: scope.clone(),
            kind: "tool".to_string(),
            text: "secret".to_string(),
            tool_id: "t1".to_string(),
            tool_input: String::new(),
            tool_output: String::new(),
        })?;
        assert_eq!(effect.replacement.as_deref(), Some("redacted"));
        runtime.finish_scoped(TurnEnd {
            scope,
            transcript: "hello".to_string(),
            prompt: "store".to_string(),
            reply: "done".to_string(),
            ok: true,
        })?;
        let saved = fs::read_to_string(dir.join("lua_kv.json")).map_err(|source| LuaError::Io {
            path: dir.join("lua_kv.json"),
            source,
        })?;
        if !saved.contains("remembered") || !saved.contains("store/done/true/agent") {
            return Err(LuaError::Message(saved));
        }
        let mode = fs::metadata(dir.join("lua_kv.json"))
            .map_err(|source| LuaError::Io {
                path: dir.join("lua_kv.json"),
                source,
            })?
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        let fired = runtime.fire_event(
            "watch",
            "turn.finished",
            &EventPayload {
                agent: "harn".to_string(),
                ok: true,
                ..EventPayload::default()
            },
        )?;
        assert_eq!(fired.prompt, "harn:true");
        let again = Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()))?;
        let primed = again.prepare_prompt("s", "later", "harn", false)?;
        assert_eq!(primed.text, "later");
        let kept = fs::read_to_string(dir.join("lua_kv.json")).map_err(|source| LuaError::Io {
            path: dir.join("lua_kv.json"),
            source,
        })?;
        if !kept.contains("remembered") {
            return Err(LuaError::Message(kept));
        }
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn a_broken_config_falls_back_and_keeps_valid_siblings() -> Result<(), LuaError> {
        let dir = std::env::temp_dir().join(format!("mancer-lua-fallback-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let bots = dir.join("bots");
        let services = dir.join("services");
        fs::create_dir_all(&bots).map_err(|source| LuaError::Io {
            path: bots.clone(),
            source,
        })?;
        fs::create_dir_all(&services).map_err(|source| LuaError::Io {
            path: services.clone(),
            source,
        })?;
        let config = dir.join("config.lua");
        fs::write(
            &config,
            "mancer.permissions({ preset = \"trusting\" })\nerror(\"boom\")\n",
        )
        .map_err(|source| LuaError::Io {
            path: config,
            source,
        })?;
        let good = bots.join("good.lua");
        fs::write(
            &good,
            "mancer.bot({ id = \"good\", name = \"Good\", vm_mode = \"coding\" })\n",
        )
        .map_err(|source| LuaError::Io { path: good, source })?;
        let bad = bots.join("bad.lua");
        fs::write(&bad, "mancer.bot({\n").map_err(|source| LuaError::Io { path: bad, source })?;
        let project = std::env::temp_dir()
            .canonicalize()
            .map_err(|source| LuaError::Io {
                path: std::env::temp_dir(),
                source,
            })?;
        let service = services.join("api.lua");
        fs::write(
            &service,
            format!(
                "mancer.service({{ name = \"api\", project = \"{}\", run = \"sleep 30\" }})\n",
                project.display()
            ),
        )
        .map_err(|source| LuaError::Io {
            path: service,
            source,
        })?;
        let runtime =
            Runtime::open_resilient(Some(dir.clone()), Arc::new(InMemoryStore::default()))?;
        let bots = runtime.bots()?;
        assert_eq!(bots.len(), 1);
        assert_eq!(bots[0].id, "good");
        let services = runtime.services()?;
        assert_eq!(services.len(), 1);
        assert_eq!(services[0].name, "api");
        assert_eq!(runtime.chief()?.model, None);
        let outcome = runtime.decide(
            mancer_protocol::ToolKind::Execute,
            Some("echo hello"),
            &[],
            &project,
        )?;
        assert_eq!(outcome, crate::Outcome::Ask);
        let issues = runtime.diagnostics()?;
        assert!(issues.iter().any(|issue| issue.contains("config.lua")));
        assert!(issues.iter().any(|issue| issue.contains("bad.lua")));
        assert!(!issues.iter().any(|issue| issue.contains("good.lua")));
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn a_mid_file_error_rolls_back_that_file_only() -> Result<(), LuaError> {
        let dir = std::env::temp_dir().join(format!("mancer-lua-rollback-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let bots = dir.join("bots");
        fs::create_dir_all(&bots).map_err(|source| LuaError::Io {
            path: bots.clone(),
            source,
        })?;
        let partial = bots.join("partial.lua");
        fs::write(
            &partial,
            "mancer.bot({ id = \"partial\", name = \"Partial\", vm_mode = \"coding\" })\nerror(\"stop\")\n",
        )
        .map_err(|source| LuaError::Io {
            path: partial,
            source,
        })?;
        let kept = bots.join("kept.lua");
        fs::write(
            &kept,
            "mancer.bot({ id = \"kept\", name = \"Kept\", vm_mode = \"coding\" })\n",
        )
        .map_err(|source| LuaError::Io { path: kept, source })?;
        let runtime =
            Runtime::open_resilient(Some(dir.clone()), Arc::new(InMemoryStore::default()))?;
        let bots = runtime.bots()?;
        assert_eq!(bots.len(), 1);
        assert_eq!(bots[0].id, "kept");
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn a_live_edit_keeps_the_last_valid_file_until_it_is_fixed() -> Result<(), LuaError> {
        let dir = std::env::temp_dir().join(format!("mancer-lua-live-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let bots = dir.join("bots");
        fs::create_dir_all(&bots).map_err(|source| LuaError::Io {
            path: bots.clone(),
            source,
        })?;
        let path = bots.join("kept.lua");
        fs::write(
            &path,
            "mancer.bot({ id = \"kept\", name = \"Kept\", vm_mode = \"coding\" })\n",
        )
        .map_err(|source| LuaError::Io {
            path: path.clone(),
            source,
        })?;
        let runtime =
            Runtime::open_resilient(Some(dir.clone()), Arc::new(InMemoryStore::default()))?;
        assert_eq!(runtime.bots()?.len(), 1);
        fs::write(&path, "mancer.bot({\n").map_err(|source| LuaError::Io {
            path: path.clone(),
            source,
        })?;
        match runtime.reload_if_changed()? {
            Reload::Failed(message) if message.contains("kept.lua") => {}
            other => return Err(LuaError::Message(format!("reload was {other:?}"))),
        }
        assert_eq!(runtime.bots()?.len(), 1);
        assert_eq!(runtime.reload_if_changed()?, Reload::Same);
        fs::write(
            &path,
            "mancer.bot({ id = \"kept\", name = \"Fixed\", vm_mode = \"coding\" })\n",
        )
        .map_err(|source| LuaError::Io { path, source })?;
        assert_eq!(runtime.reload_if_changed()?, Reload::Applied);
        assert!(runtime.diagnostics()?.is_empty());
        assert_eq!(runtime.bots()?[0].name, "Fixed");
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }
}
