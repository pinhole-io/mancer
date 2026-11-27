use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use mlua::{Function, Lua, LuaOptions, StdLib, Table, Value, VmState};
use tokio::sync::oneshot;

use mancer_protocol::{Decision, ToolKind};
use mancer_schedule::Spec as JobSpec;
use mancer_services::Spec;

use crate::error::LuaError;
use crate::jobs::{self, FireReport, is_user_automation};
use crate::memory::MemoryStore;
use crate::permissions::{Outcome, Permissions, Query};
use crate::services::{self, is_service_source};
use crate::{PROMPT_BUDGET, TURN_BUDGET, UPDATE_BUDGET};

mod host;
mod load;

/// One configured agent. An empty `argv` is not stored here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentSpec {
    pub name: String,
    pub argv: Vec<String>,
    /// Standing instructions for this agent. Empty when the config omits `system`.
    pub system: String,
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
}

pub struct Runtime {
    tx: Mutex<Option<Sender<Job>>>,
    thread: Mutex<Option<JoinHandle<()>>>,
    config_dir: Option<PathBuf>,
    memory: Arc<dyn MemoryStore>,
}

impl Runtime {
    pub fn open(
        config_dir: Option<PathBuf>,
        memory: Arc<dyn MemoryStore>,
    ) -> Result<Self, LuaError> {
        let (tx, rx) = mpsc::channel();
        let ready_tx = tx.clone();
        drop(tx);
        let kept_dir = config_dir.clone();
        let kept_memory = Arc::clone(&memory);
        let thread = std::thread::Builder::new()
            .name("mancer-lua".to_string())
            .spawn(move || thread_main(rx, config_dir, memory))
            .map_err(|source| LuaError::Io {
                path: PathBuf::from("mancer-lua"),
                source,
            })?;
        let runtime = Self {
            tx: Mutex::new(Some(ready_tx)),
            thread: Mutex::new(Some(thread)),
            config_dir: kept_dir,
            memory: kept_memory,
        };
        runtime.call(JobKind::Ping)?;
        Ok(runtime)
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
        match self.call(JobKind::Fire {
            name: name.to_string(),
            event: event.to_string(),
            service: service.to_string(),
        })? {
            JobReply::Fire(report) => Ok(JobFire::from(report)),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub async fn fire_job_async(
        &self,
        name: &str,
        event: &str,
        service: &str,
    ) -> Result<JobFire, LuaError> {
        match self
            .call_async(JobKind::Fire {
                name: name.to_string(),
                event: event.to_string(),
                service: service.to_string(),
            })
            .await?
        {
            JobReply::Fire(report) => Ok(JobFire::from(report)),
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

    pub fn prepare_prompt(
        &self,
        session: &str,
        text: &str,
        agent: &str,
        native_memory: bool,
    ) -> Result<PromptEffect, LuaError> {
        match self.call(JobKind::Prompt {
            session: session.to_string(),
            text: text.to_string(),
            agent: agent.to_string(),
            native_memory,
        })? {
            JobReply::Prompt(effect) => Ok(effect),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub async fn prepare_prompt_async(
        &self,
        session: &str,
        text: &str,
        agent: &str,
        native_memory: bool,
    ) -> Result<PromptEffect, LuaError> {
        match self
            .call_async(JobKind::Prompt {
                session: session.to_string(),
                text: text.to_string(),
                agent: agent.to_string(),
                native_memory,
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
        match self.call(JobKind::Update {
            session: session.to_string(),
            agent: agent.to_string(),
            kind: kind.to_string(),
            text: text.to_string(),
        })? {
            JobReply::Update(effect) => Ok(effect),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub async fn observe_update_async(
        &self,
        session: &str,
        agent: &str,
        kind: &str,
        text: &str,
    ) -> Result<UpdateEffect, LuaError> {
        match self
            .call_async(JobKind::Update {
                session: session.to_string(),
                agent: agent.to_string(),
                kind: kind.to_string(),
                text: text.to_string(),
            })
            .await?
        {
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
        match self.call(JobKind::Turn {
            session: session.to_string(),
            agent: agent.to_string(),
            transcript: transcript.to_string(),
            native_memory,
        })? {
            JobReply::Update(effect) => Ok(effect),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub async fn finish_turn_async(
        &self,
        session: &str,
        agent: &str,
        transcript: &str,
        native_memory: bool,
    ) -> Result<UpdateEffect, LuaError> {
        match self
            .call_async(JobKind::Turn {
                session: session.to_string(),
                agent: agent.to_string(),
                transcript: transcript.to_string(),
                native_memory,
            })
            .await?
        {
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
        match self.call(JobKind::Decide {
            kind,
            command: command.map(str::to_string),
            paths: paths.to_vec(),
            project: project.to_path_buf(),
        })? {
            JobReply::Decide(outcome) => Ok(outcome),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub async fn decide_async(
        &self,
        kind: ToolKind,
        command: Option<&str>,
        paths: &[PathBuf],
        project: &Path,
    ) -> Result<Outcome, LuaError> {
        match self
            .call_async(JobKind::Decide {
                kind,
                command: command.map(str::to_string),
                paths: paths.to_vec(),
                project: project.to_path_buf(),
            })
            .await?
        {
            JobReply::Decide(outcome) => Ok(outcome),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub fn permission_wait(&self) -> Result<(Duration, Decision), LuaError> {
        match self.call(JobKind::Wait)? {
            JobReply::Wait {
                timeout,
                unanswered,
            } => Ok((timeout, unanswered)),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub async fn permission_wait_async(&self) -> Result<(Duration, Decision), LuaError> {
        match self.call_async(JobKind::Wait).await? {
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
        match reply_rx.recv_timeout(Duration::from_secs(2)) {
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
        match tokio::time::timeout(Duration::from_secs(2), reply_rx).await {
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
        let thread = std::thread::Builder::new()
            .name("mancer-lua".to_string())
            .spawn(move || thread_main(rx, config_dir, memory))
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
        session: String,
        text: String,
        agent: String,
        native_memory: bool,
    },
    Update {
        session: String,
        agent: String,
        kind: String,
        text: String,
    },
    Turn {
        session: String,
        agent: String,
        transcript: String,
        native_memory: bool,
    },
    Decide {
        kind: ToolKind,
        command: Option<String>,
        paths: Vec<PathBuf>,
        project: PathBuf,
    },
    Agents,
    Wait,
    Jobs,
    Fire {
        name: String,
        event: String,
        service: String,
    },
}

enum JobReply {
    Pong,
    Reload(Reload),
    Services(Vec<Spec>),
    Agents(Vec<AgentSpec>),
    Prompt(PromptEffect),
    Update(UpdateEffect),
    Decide(Outcome),
    Wait {
        timeout: Duration,
        unanswered: Decision,
    },
    Jobs(Vec<JobSpec>),
    Fire(FireReport),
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
}

struct Loaded {
    lua: Lua,
    budget: Arc<Mutex<Option<Instant>>>,
    active_session: Arc<Mutex<String>>,
    permissions: Permissions,
    agents: Vec<AgentSpec>,
    services: Vec<Spec>,
    jobs: Vec<JobSpec>,
    files: Vec<(PathBuf, String)>,
}

fn thread_main(rx: Receiver<Job>, config_dir: Option<PathBuf>, memory: Arc<dyn MemoryStore>) {
    let loaded = match Loaded::open(config_dir.as_deref(), Arc::clone(&memory)) {
        Ok(loaded) => loaded,
        Err(error) => {
            while let Ok(job) = rx.recv() {
                job.reply.send(Err(LuaError::Message(error.to_string())));
            }
            return;
        }
    };
    let mut engine = Engine {
        config_dir,
        memory,
        loaded,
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
            JobKind::Fire {
                name,
                event,
                service,
            } => {
                let report = with_budget(&self.loaded.budget, crate::TURN_BUDGET, || {
                    jobs::fire(&self.loaded.lua, &name, &event, &service).map_err(lua_message)
                })?;
                Ok(JobReply::Fire(report))
            }
            JobKind::Agents => Ok(JobReply::Agents(self.loaded.agents.clone())),
            JobKind::Prompt {
                session,
                text,
                agent,
                native_memory,
            } => Ok(JobReply::Prompt(self.loaded.prepare(
                &session,
                &text,
                &agent,
                native_memory,
            )?)),
            JobKind::Update {
                session,
                agent,
                kind,
                text,
            } => Ok(JobReply::Update(
                self.loaded.observe(&session, &agent, &kind, &text)?,
            )),
            JobKind::Turn {
                session,
                agent,
                transcript,
                native_memory,
            } => Ok(JobReply::Update(self.loaded.finish(
                &session,
                &agent,
                &transcript,
                native_memory,
            )?)),
            JobKind::Decide {
                kind,
                command,
                paths,
                project,
            } => {
                let outcome = self.loaded.permissions.decide(&Query {
                    kind,
                    command: command.as_deref(),
                    paths: &paths,
                    project: &project,
                    config: self.config_dir.as_deref(),
                });
                Ok(JobReply::Decide(outcome))
            }
            JobKind::Wait => Ok(JobReply::Wait {
                timeout: self.loaded.permissions.timeout(),
                unanswered: self.loaded.permissions.unanswered(),
            }),
        }
    }

    fn reload(&mut self) -> Reload {
        let files = match load::read_files(self.config_dir.as_deref()) {
            Ok(files) => files,
            Err(error) => return Reload::Failed(error.to_string()),
        };
        if files == self.loaded.files {
            return Reload::Same;
        }
        match Loaded::open(self.config_dir.as_deref(), Arc::clone(&self.memory)) {
            Ok(loaded) => {
                self.loaded = loaded;
                Reload::Applied
            }
            Err(error) => Reload::Failed(error.to_string()),
        }
    }
}

impl Loaded {
    fn open(config_dir: Option<&Path>, memory: Arc<dyn MemoryStore>) -> Result<Self, LuaError> {
        let files = load::read_files(config_dir)?;
        let libs = StdLib::COROUTINE | StdLib::TABLE | StdLib::STRING | StdLib::UTF8 | StdLib::MATH;
        let lua = Lua::new_with(libs, LuaOptions::default()).map_err(lua_message)?;
        let budget = Arc::new(Mutex::new(None));
        let active_session = Arc::new(Mutex::new(String::new()));
        let permissions_slot: Arc<Mutex<Option<Permissions>>> = Arc::new(Mutex::new(None));
        let agents_slot: Arc<Mutex<Vec<AgentSpec>>> = Arc::new(Mutex::new(Vec::new()));
        let services_slot: Arc<Mutex<Vec<Spec>>> = Arc::new(Mutex::new(Vec::new()));
        let jobs_slot: Arc<Mutex<Vec<JobSpec>>> = Arc::new(Mutex::new(Vec::new()));
        host::install_host(
            &lua,
            Arc::clone(&memory),
            Arc::clone(&active_session),
            host::HostSlots {
                permissions: Arc::clone(&permissions_slot),
                agents: Arc::clone(&agents_slot),
                services: Arc::clone(&services_slot),
                jobs: Arc::clone(&jobs_slot),
            },
            Arc::clone(&budget),
        )?;
        let catalog = config_dir.map(|dir| dir.join("agents.lua"));
        let config = files.iter().find(|(path, _)| path.ends_with("config.lua"));
        if let Some((path, text)) = config {
            lua.load(text)
                .set_name(path.display().to_string())
                .exec()
                .map_err(lua_message)?;
        }
        if let Some(path) = catalog.as_ref().filter(|path| path.is_file()) {
            let text = files
                .iter()
                .find(|(candidate, _)| candidate == path)
                .map(|(_, text)| text.as_str());
            if let Some(text) = text {
                *agents_slot
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner()) = Vec::new();
                lua.load(text)
                    .set_name(path.display().to_string())
                    .exec()
                    .map_err(lua_message)?;
            }
        }
        for (path, text) in files
            .iter()
            .filter(|(path, _)| is_service_source(path) || is_user_automation(path))
        {
            jobs::apply_origin(&lua, path, text).map_err(lua_message)?;
            let loaded = jobs_slot
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .len();
            lua.load(text)
                .set_name(path.display().to_string())
                .exec()
                .map_err(lua_message)?;
            jobs::fill_loaded(&jobs_slot, text, loaded);
        }
        let service_specs = services::finish(&services_slot).map_err(lua_message)?;
        let job_specs = jobs::finish(&jobs_slot).map_err(lua_message)?;
        let list = lua.create_table().map_err(lua_message)?;
        for (path, text) in files.iter().filter(|(path, _)| {
            path.extension().is_some_and(|ext| ext == "lua")
                && !path.ends_with("config.lua")
                && catalog.as_ref() != Some(path)
                && !is_service_source(path)
                && !is_user_automation(path)
        }) {
            let table: Table = lua
                .load(text)
                .set_name(path.display().to_string())
                .eval()
                .map_err(lua_message)?;
            let len = list.raw_len();
            list.raw_set(len + 1, table).map_err(lua_message)?;
        }
        lua.set_named_registry_value("mancer_middleware", list)
            .map_err(lua_message)?;
        let permissions = {
            let slot = permissions_slot
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            match slot.as_ref() {
                Some(permissions) => permissions.clone(),
                None => Permissions::balanced()?,
            }
        };
        let agents = agents_slot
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
            files,
        })
    }

    fn prepare(
        &self,
        session: &str,
        text: &str,
        agent: &str,
        native_memory: bool,
    ) -> Result<PromptEffect, LuaError> {
        self.set_session(session);
        let mut current = text.to_string();
        let mut notes = Vec::new();
        let mut aborted = None;
        let list: Table = self
            .lua
            .named_registry_value("mancer_middleware")
            .map_err(lua_message)?;
        for value in list.sequence_values::<Table>() {
            let spec = value.map_err(lua_message)?;
            if !host::applies(&spec, agent)? {
                continue;
            }
            let Some(function) = spec
                .get::<Option<Function>>("on_prompt")
                .map_err(lua_message)?
            else {
                continue;
            };
            let fail_closed = host::fail_closed(&spec)?;
            let ctx = host::context(&self.lua, session, agent, native_memory)?;
            let prompt = host::Prompt {
                text: current.clone(),
            };
            let result = with_budget(&self.budget, PROMPT_BUDGET, || {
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

    fn observe(
        &self,
        session: &str,
        agent: &str,
        kind: &str,
        text: &str,
    ) -> Result<UpdateEffect, LuaError> {
        self.run_hook(session, agent, UPDATE_BUDGET, |spec, lua| {
            if !host::subscribed(spec, kind)? {
                return Ok(());
            }
            let Some(function) = spec
                .get::<Option<Function>>("on_update")
                .map_err(lua_message)?
            else {
                return Ok(());
            };
            let ctx = host::context(lua, session, agent, false)?;
            let update = lua.create_table().map_err(lua_message)?;
            update.set("type", kind).map_err(lua_message)?;
            update.set("text", text).map_err(lua_message)?;
            function.call::<()>((ctx, update)).map_err(lua_message)
        })
    }

    fn finish(
        &self,
        session: &str,
        agent: &str,
        transcript: &str,
        native_memory: bool,
    ) -> Result<UpdateEffect, LuaError> {
        self.run_hook(session, agent, TURN_BUDGET, |spec, lua| {
            let Some(function) = spec
                .get::<Option<Function>>("on_turn_end")
                .map_err(lua_message)?
            else {
                return Ok(());
            };
            let ctx = host::context(lua, session, agent, native_memory)?;
            function.call::<()>((ctx, transcript)).map_err(lua_message)
        })
    }

    fn run_hook(
        &self,
        session: &str,
        agent: &str,
        budget: Duration,
        hook: impl Fn(&Table, &Lua) -> Result<(), LuaError>,
    ) -> Result<UpdateEffect, LuaError> {
        self.set_session(session);
        let mut notes = Vec::new();
        let mut aborted = None;
        let list: Table = self
            .lua
            .named_registry_value("mancer_middleware")
            .map_err(lua_message)?;
        for value in list.sequence_values::<Table>() {
            let spec = value.map_err(lua_message)?;
            if !host::applies(&spec, agent)? {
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
        Ok(UpdateEffect { notes, aborted })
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

fn lua_message(error: mlua::Error) -> LuaError {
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
            Reload::Failed(message) if !message.is_empty() => {}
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
}
