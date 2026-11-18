use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use mlua::{
    Function, HookTriggers, Lua, LuaOptions, StdLib, Table, UserData, UserDataFields,
    UserDataMethods, Value, VmState,
};

use mancer_protocol::{
    Decision, ToolKind, agent_name_from_program, valid_agent_name, valid_agent_word,
};
use mancer_schedule::Spec as JobSpec;
use mancer_services::Spec;

use crate::error::LuaError;
use crate::jobs::{self, FireReport, is_user_automation};
use crate::memory::MemoryStore;
use crate::permissions::{self, Outcome, Permissions, Query, RawRule};
use crate::services::{self, is_service_source};
use crate::{PROMPT_BUDGET, TURN_BUDGET, UPDATE_BUDGET};

/// One configured agent. An empty `argv` is not stored here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentSpec {
    pub name: String,
    pub argv: Vec<String>,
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
    pub emits: Vec<String>,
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
}

impl Runtime {
    pub fn open(
        config_dir: Option<PathBuf>,
        memory: Arc<dyn MemoryStore>,
    ) -> Result<Self, LuaError> {
        let (tx, rx) = mpsc::channel();
        let ready_tx = tx.clone();
        drop(tx);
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

    pub fn services(&self) -> Result<Vec<Spec>, LuaError> {
        match self.call(JobKind::Services)? {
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

    pub fn fire_job(&self, name: &str, event: &str, service: &str) -> Result<JobFire, LuaError> {
        match self.call(JobKind::Fire {
            name: name.to_string(),
            event: event.to_string(),
            service: service.to_string(),
        })? {
            JobReply::Fire(report) => Ok(JobFire {
                result: report.result,
                message: report.message,
                prompt: report.prompt,
                emits: report.emits,
            }),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub fn agents(&self) -> Result<Vec<AgentSpec>, LuaError> {
        match self.call(JobKind::Agents)? {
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

    pub fn decide(
        &self,
        kind: ToolKind,
        command: Option<&str>,
        path: Option<&Path>,
        project: &Path,
    ) -> Result<Outcome, LuaError> {
        match self.call(JobKind::Decide {
            kind,
            command: command.map(str::to_string),
            path: path.map(Path::to_path_buf),
            project: project.to_path_buf(),
        })? {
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

    fn call(&self, kind: JobKind) -> Result<JobReply, LuaError> {
        let (reply_tx, reply_rx) = mpsc::channel();
        let guard = self.tx.lock().unwrap_or_else(|poison| poison.into_inner());
        let tx = guard.as_ref().ok_or(LuaError::Stopped)?;
        tx.send(Job {
            kind,
            reply: reply_tx,
        })
        .map_err(|_| LuaError::Stopped)?;
        drop(guard);
        reply_rx.recv().map_err(|_| LuaError::Stopped)?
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
        path: Option<PathBuf>,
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

struct Job {
    kind: JobKind,
    reply: Sender<Result<JobReply, LuaError>>,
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
                let _ = job.reply.send(Err(LuaError::Message(error.to_string())));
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
        let _ = job.reply.send(reply);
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
                path,
                project,
            } => {
                let outcome = self.loaded.permissions.decide(&Query {
                    kind,
                    command: command.as_deref(),
                    path: path.as_deref(),
                    project: &project,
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
        let fresh = match Loaded::open(self.config_dir.as_deref(), Arc::clone(&self.memory)) {
            Ok(loaded) => loaded,
            Err(error) => return Reload::Failed(error.to_string()),
        };
        if fresh.files == self.loaded.files {
            return Reload::Same;
        }
        self.loaded = fresh;
        Reload::Applied
    }
}

impl Loaded {
    fn open(config_dir: Option<&Path>, memory: Arc<dyn MemoryStore>) -> Result<Self, LuaError> {
        let files = read_files(config_dir)?;
        let libs = StdLib::COROUTINE | StdLib::TABLE | StdLib::STRING | StdLib::UTF8 | StdLib::MATH;
        let lua = Lua::new_with(libs, LuaOptions::default()).map_err(lua_message)?;
        let budget = Arc::new(Mutex::new(None));
        let active_session = Arc::new(Mutex::new(String::new()));
        let permissions_slot: Arc<Mutex<Option<Permissions>>> = Arc::new(Mutex::new(None));
        let agents_slot: Arc<Mutex<Vec<AgentSpec>>> = Arc::new(Mutex::new(Vec::new()));
        let services_slot: Arc<Mutex<Vec<Spec>>> = Arc::new(Mutex::new(Vec::new()));
        let jobs_slot: Arc<Mutex<Vec<JobSpec>>> = Arc::new(Mutex::new(Vec::new()));
        install_host(
            &lua,
            Arc::clone(&memory),
            Arc::clone(&active_session),
            HostSlots {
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
            lua.load(text)
                .set_name(path.display().to_string())
                .exec()
                .map_err(lua_message)?;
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
            if !applies(&spec, agent)? {
                continue;
            }
            let Some(function) = spec
                .get::<Option<Function>>("on_prompt")
                .map_err(lua_message)?
            else {
                continue;
            };
            let fail_closed = fail_closed(&spec)?;
            let ctx = context(&self.lua, session, agent, native_memory)?;
            let prompt = Prompt {
                text: current.clone(),
            };
            let result = with_budget(&self.budget, PROMPT_BUDGET, || {
                function.call::<Value>((ctx, prompt)).map_err(lua_message)
            });
            match result {
                Ok(value) => current = prompt_text(value)?,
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
            if !subscribed(spec, kind)? {
                return Ok(());
            }
            let Some(function) = spec
                .get::<Option<Function>>("on_update")
                .map_err(lua_message)?
            else {
                return Ok(());
            };
            let ctx = context(lua, session, agent, false)?;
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
            let ctx = context(lua, session, agent, native_memory)?;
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
            if !applies(&spec, agent)? {
                continue;
            }
            let fail_closed = fail_closed(&spec)?;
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

struct HostSlots {
    permissions: Arc<Mutex<Option<Permissions>>>,
    agents: Arc<Mutex<Vec<AgentSpec>>>,
    services: Arc<Mutex<Vec<Spec>>>,
    jobs: Arc<Mutex<Vec<JobSpec>>>,
}

fn install_host(
    lua: &Lua,
    memory: Arc<dyn MemoryStore>,
    active_session: Arc<Mutex<String>>,
    slots: HostSlots,
    budget: Arc<Mutex<Option<Instant>>>,
) -> Result<(), LuaError> {
    let HostSlots {
        permissions: permissions_slot,
        agents: agents_slot,
        services: services_slot,
        jobs: jobs_slot,
    } = slots;
    lua.set_hook(
        HookTriggers::new().every_nth_instruction(1_000),
        move |_lua, _debug| {
            let deadline = budget.lock().unwrap_or_else(|poison| poison.into_inner());
            if let Some(deadline) = *deadline
                && Instant::now() >= deadline
            {
                return Err(mlua::Error::external("the hook exceeded its time budget"));
            }
            Ok(VmState::Continue)
        },
    );
    let kv = lua.create_table().map_err(lua_message)?;
    lua.set_named_registry_value("mancer_kv", kv)
        .map_err(lua_message)?;
    let job_fns = lua.create_table().map_err(lua_message)?;
    lua.set_named_registry_value("mancer_job_fns", job_fns)
        .map_err(lua_message)?;
    let mancer = lua.create_table().map_err(lua_message)?;

    let recall_memory = Arc::clone(&memory);
    let recall_session = Arc::clone(&active_session);
    mancer
        .set("memory", memory_table(lua, recall_memory, recall_session)?)
        .map_err(lua_message)?;
    mancer
        .set(
            "log",
            lua.create_function(|_, message: String| {
                tracing::info!(target: "mancer_lua", "{}", cap(&message));
                Ok(())
            })
            .map_err(lua_message)?,
        )
        .map_err(lua_message)?;
    mancer.set("kv", kv_table(lua)?).map_err(lua_message)?;
    let permissions_fn = lua
        .create_function(move |_lua, spec: Table| store_permissions(&spec, &permissions_slot))
        .map_err(lua_message)?;
    mancer
        .set("permissions", permissions_fn)
        .map_err(lua_message)?;
    let agent_fn = lua
        .create_function(move |_lua, spec: Table| store_agent(&spec, &agents_slot))
        .map_err(lua_message)?;
    mancer.set("agent", agent_fn).map_err(lua_message)?;
    let service_fn = lua
        .create_function(move |_lua, spec: Table| services::store_service(&spec, &services_slot))
        .map_err(lua_message)?;
    mancer.set("service", service_fn).map_err(lua_message)?;
    let every_slot = Arc::clone(&jobs_slot);
    let every_fn = lua
        .create_function(move |lua, (expr, opts, func): (String, Table, Function)| {
            jobs::store_every(lua, &expr, &opts, func, &every_slot)
        })
        .map_err(lua_message)?;
    mancer.set("every", every_fn).map_err(lua_message)?;
    let on_slot = Arc::clone(&jobs_slot);
    let on_fn = lua
        .create_function(
            move |lua, (event, second, third): (String, Value, Option<Function>)| {
                jobs::store_on(lua, &event, second, third, &on_slot)
            },
        )
        .map_err(lua_message)?;
    mancer.set("on", on_fn).map_err(lua_message)?;
    let notify = lua.create_table().map_err(lua_message)?;
    notify
        .set(
            "whatsapp",
            lua.create_function(|lua, text: String| jobs::note_whatsapp(lua, &text))
                .map_err(lua_message)?,
        )
        .map_err(lua_message)?;
    mancer.set("notify", notify).map_err(lua_message)?;
    mancer
        .set(
            "emit",
            lua.create_function(|lua, event: String| jobs::note_emit(lua, &event))
                .map_err(lua_message)?,
        )
        .map_err(lua_message)?;
    let middleware_fn = lua
        .create_function(|_, spec: Table| Ok(spec))
        .map_err(lua_message)?;
    mancer
        .set("middleware", middleware_fn)
        .map_err(lua_message)?;
    lua.globals().set("mancer", mancer).map_err(lua_message)?;
    Ok(())
}

fn memory_table(
    lua: &Lua,
    memory: Arc<dyn MemoryStore>,
    active_session: Arc<Mutex<String>>,
) -> Result<Table, LuaError> {
    let table = lua.create_table().map_err(lua_message)?;
    let recall_memory = Arc::clone(&memory);
    let recall_session = Arc::clone(&active_session);
    table
        .set(
            "recall",
            lua.create_function(move |_, (session, text): (String, String)| {
                same_session(&recall_session, &session)?;
                Ok(recall_memory.recall(&session, &text))
            })
            .map_err(lua_message)?,
        )
        .map_err(lua_message)?;
    table
        .set(
            "ingest",
            lua.create_function(move |_, (session, transcript): (String, String)| {
                same_session(&active_session, &session)?;
                memory.ingest(&session, &transcript);
                Ok(())
            })
            .map_err(lua_message)?,
        )
        .map_err(lua_message)?;
    Ok(table)
}

fn kv_table(lua: &Lua) -> Result<Table, LuaError> {
    let table = lua.create_table().map_err(lua_message)?;
    table
        .set(
            "set",
            lua.create_function(|lua, (key, value): (String, String)| {
                if key.len() > 256 || value.len() > 4096 {
                    return Err(mlua::Error::external("kv entry is too large"));
                }
                let kv: Table = lua.named_registry_value("mancer_kv")?;
                if kv.raw_len() >= 128 && kv.get::<Option<String>>(key.as_str())?.is_none() {
                    return Err(mlua::Error::external("kv is full"));
                }
                kv.set(key, value)?;
                Ok(())
            })
            .map_err(lua_message)?,
        )
        .map_err(lua_message)?;
    table
        .set(
            "get",
            lua.create_function(|lua, key: String| {
                let kv: Table = lua.named_registry_value("mancer_kv")?;
                let value: Option<String> = kv.get(key)?;
                Ok(value.unwrap_or_default())
            })
            .map_err(lua_message)?,
        )
        .map_err(lua_message)?;
    Ok(table)
}

fn store_permissions(spec: &Table, slot: &Mutex<Option<Permissions>>) -> mlua::Result<()> {
    let preset: Option<String> = spec.get("preset")?;
    let fallback: Option<String> = spec.get("fallback")?;
    let timeout: Option<String> = spec.get("timeout")?;
    let unanswered: Option<String> = spec.get("unanswered")?;
    let mut rules = Vec::new();
    if let Some(list) = spec.get::<Option<Table>>("rules")? {
        for value in list.sequence_values::<Table>() {
            let rule = value?;
            rules.push(RawRule {
                kind: rule.get("kind")?,
                command: rule.get("command")?,
                inside: rule.get("inside")?,
                outside: rule.get("outside")?,
                decide: rule.get("decide")?,
            });
        }
    }
    let parsed = permissions::parse_spec(
        preset.as_deref(),
        fallback.as_deref(),
        timeout.as_deref(),
        unanswered.as_deref(),
        rules,
    )
    .map_err(|error| mlua::Error::external(error.to_string()))?;
    *slot.lock().unwrap_or_else(|poison| poison.into_inner()) = Some(parsed);
    Ok(())
}

fn store_agent(spec: &Table, slot: &Mutex<Vec<AgentSpec>>) -> mlua::Result<()> {
    let list: Table = spec.get("argv")?;
    let mut argv = Vec::new();
    for value in list.sequence_values::<String>() {
        let word = value?;
        if !valid_agent_word(&word) {
            return Err(mlua::Error::external("invalid agent argument"));
        }
        argv.push(word);
    }
    if argv.is_empty() {
        return Err(mlua::Error::external("agent argv is empty"));
    }
    let given: Option<String> = spec.get("name")?;
    let name = match given.filter(|name| !name.is_empty()) {
        Some(name) => name,
        None => agent_name_from_program(&argv[0])
            .ok_or_else(|| mlua::Error::external("agent name is missing"))?,
    };
    if !valid_agent_name(&name) {
        return Err(mlua::Error::external("invalid agent name"));
    }
    let mut agents = slot.lock().unwrap_or_else(|poison| poison.into_inner());
    if agents.iter().any(|agent| agent.name == name) {
        return Err(mlua::Error::external("duplicate agent name"));
    }
    agents.push(AgentSpec { name, argv });
    Ok(())
}

fn same_session(active: &Mutex<String>, session: &str) -> mlua::Result<()> {
    let current = active.lock().unwrap_or_else(|poison| poison.into_inner());
    if current.as_str() != session {
        return Err(mlua::Error::external(
            "the session does not match this turn",
        ));
    }
    Ok(())
}

fn context(lua: &Lua, session: &str, agent: &str, native_memory: bool) -> Result<Table, LuaError> {
    let meta = lua.create_table().map_err(lua_message)?;
    meta.set("nativeMemory", native_memory)
        .map_err(lua_message)?;
    let agent_table = lua.create_table().map_err(lua_message)?;
    agent_table.set("name", agent).map_err(lua_message)?;
    agent_table.set("meta", meta).map_err(lua_message)?;
    let ctx = lua.create_table().map_err(lua_message)?;
    ctx.set("session", session).map_err(lua_message)?;
    ctx.set("agent", agent_table).map_err(lua_message)?;
    Ok(ctx)
}

fn applies(spec: &Table, agent: &str) -> Result<bool, LuaError> {
    let Some(list) = spec.get::<Option<Table>>("agents").map_err(lua_message)? else {
        return Ok(true);
    };
    for value in list.sequence_values::<String>() {
        if value.map_err(lua_message)? == agent {
            return Ok(true);
        }
    }
    Ok(false)
}

fn subscribed(spec: &Table, kind: &str) -> Result<bool, LuaError> {
    let Some(list) = spec
        .get::<Option<Table>>("subscribe")
        .map_err(lua_message)?
    else {
        return Ok(false);
    };
    for value in list.sequence_values::<String>() {
        if value.map_err(lua_message)? == kind {
            return Ok(true);
        }
    }
    Ok(false)
}

fn fail_closed(spec: &Table) -> Result<bool, LuaError> {
    let fail: String = spec.get("fail").map_err(lua_message)?;
    match fail.as_str() {
        "open" => Ok(false),
        "closed" => Ok(true),
        other => Err(LuaError::Message(format!(
            "fail must be open or closed, got {other}"
        ))),
    }
}

fn prompt_text(value: Value) -> Result<String, LuaError> {
    match value {
        Value::String(text) => Ok(text.to_str().map_err(lua_message)?.to_string()),
        Value::UserData(data) => {
            let prompt = data.borrow::<Prompt>().map_err(lua_message)?;
            Ok(prompt.text.clone())
        }
        _ => Err(LuaError::Message(
            "on_prompt must return a prompt or a string".to_string(),
        )),
    }
}

struct Prompt {
    text: String,
}

impl UserData for Prompt {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("prepend_context", |_lua, this, recalled: String| {
            let text = if recalled.is_empty() {
                this.text.clone()
            } else {
                format!("{recalled}\n\n{}", this.text)
            };
            Ok(Prompt { text })
        });
    }

    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_field_method_get("text", |_lua, this| Ok(this.text.clone()));
    }
}

fn read_files(config_dir: Option<&Path>) -> Result<Vec<(PathBuf, String)>, LuaError> {
    let Some(dir) = config_dir else {
        return Ok(Vec::new());
    };
    if !dir.is_dir() {
        return Err(LuaError::Message(format!(
            "{} is not a config directory",
            dir.display()
        )));
    }
    let mut files = Vec::new();
    let config = dir.join("config.lua");
    if config.is_file() {
        files.push(read_source(&config)?);
    }
    let catalog = dir.join("agents.lua");
    if catalog.is_file() {
        files.push(read_source(&catalog)?);
    }
    let middleware = dir.join("middleware");
    if middleware.is_dir() {
        let mut paths = Vec::new();
        for entry in fs::read_dir(&middleware).map_err(|source| LuaError::Io {
            path: middleware.clone(),
            source,
        })? {
            let entry = entry.map_err(|source| LuaError::Io {
                path: middleware.clone(),
                source,
            })?;
            let path = entry.path();
            if path.extension().is_some_and(|ext| ext == "lua") {
                paths.push(path);
            }
        }
        paths.sort();
        for path in paths {
            files.push(read_source(&path)?);
        }
    }
    let automations = dir.join("automations");
    if automations.is_dir() {
        let mut paths = Vec::new();
        for entry in fs::read_dir(&automations).map_err(|source| LuaError::Io {
            path: automations.clone(),
            source,
        })? {
            let entry = entry.map_err(|source| LuaError::Io {
                path: automations.clone(),
                source,
            })?;
            let path = entry.path();
            if path.extension().is_some_and(|ext| ext == "lua") {
                paths.push(path);
            }
        }
        paths.sort();
        for path in paths {
            files.push(read_source(&path)?);
        }
    }
    for relative in ["services", "automations/agent"] {
        let dir = dir.join(relative);
        if !dir.is_dir() {
            continue;
        }
        let mut paths = Vec::new();
        for entry in fs::read_dir(&dir).map_err(|source| LuaError::Io {
            path: dir.clone(),
            source,
        })? {
            let entry = entry.map_err(|source| LuaError::Io {
                path: dir.clone(),
                source,
            })?;
            let path = entry.path();
            if path.extension().is_some_and(|ext| ext == "lua") {
                paths.push(path);
            }
        }
        paths.sort();
        for path in paths {
            files.push(read_source(&path)?);
        }
    }
    Ok(files)
}

fn read_source(path: &Path) -> Result<(PathBuf, String), LuaError> {
    let text = fs::read_to_string(path).map_err(|source| LuaError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    if text.len() > 64 * 1024 {
        return Err(LuaError::Message(format!(
            "{} is larger than 64 KiB",
            path.display()
        )));
    }
    Ok((path.to_path_buf(), text))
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
            include_str!("../../../examples/config/middleware/memory.lua"),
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
            "mancer.every(\"daily 08:00\", { name = \"triage\", catch_up = \"once\" }, function(ctx)\n  ctx:session({ agent = \"mine\", project = \"acme\", prompt = \"Triage\" })\nend)\n",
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
        if !fired.result.contains("agent=mine") || !fired.emits.is_empty() {
            return Err(LuaError::Message(fired.result));
        }
        let crashed = runtime.fire_job("on-crash", "service.crashed", "api")?;
        if !crashed.result.contains("project=api") {
            return Err(LuaError::Message(crashed.result));
        }
        let _ = fs::remove_dir_all(&dir);
        Ok(())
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
