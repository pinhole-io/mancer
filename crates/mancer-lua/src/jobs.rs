//! `mancer.every` and `mancer.on` record a job. Rust decides when it runs.

use std::path::Path;
use std::sync::Mutex;

use mlua::{Function, Lua, Table, UserData, UserDataMethods, Value};

use mancer_protocol::valid_job_target;
use mancer_schedule::{
    CatchUp, Origin, Overlap, Owner, Policy, Spec, event_spec, parse_catch_up, parse_overlap,
    parse_rate, parse_when, read_header, schedule_spec,
};

/// Fields a lifecycle event passes to `mancer.on`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EventPayload {
    pub service: String,
    pub source: String,
    pub agent: String,
    pub bot_id: String,
    pub thread_id: String,
    pub review_id: String,
    pub job: String,
    pub error: String,
    pub ok: bool,
}

pub struct FireReport {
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

struct FireState {
    session: Mutex<Option<SessionAsk>>,
    emits: Mutex<Vec<String>>,
    notes: Mutex<Vec<String>>,
    habits: Mutex<bool>,
}

struct SessionAsk {
    agent: String,
    project: String,
    prompt: String,
    worktree: bool,
}

impl UserData for FireState {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("session", |_lua, this, spec: Table| {
            if *this
                .habits
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
            {
                return Err(mlua::Error::external("a job records one review"));
            }
            if this
                .session
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .is_some()
            {
                return Err(mlua::Error::external("a job records one session"));
            }
            let raw_agent = bounded(
                spec.get::<Option<String>>("agent")?.unwrap_or_default(),
                128,
            )?;
            let agent = if raw_agent.is_empty() {
                "mine".to_string()
            } else {
                raw_agent
            };
            if !valid_job_target(&agent) {
                return Err(mlua::Error::external("invalid session agent"));
            }
            let project = bounded(
                spec.get::<Option<String>>("project")?.unwrap_or_default(),
                4_096,
            )?;
            let prompt = bounded(
                spec.get::<Option<String>>("prompt")?.unwrap_or_default(),
                4_096,
            )?;
            let worktree = spec.get::<Option<bool>>("worktree")?.unwrap_or(false);
            if project.contains(['\0', '\n', '\r']) || prompt.contains('\0') {
                return Err(mlua::Error::external("invalid session field"));
            }
            *this
                .session
                .lock()
                .unwrap_or_else(|poison| poison.into_inner()) = Some(SessionAsk {
                agent,
                project,
                prompt,
                worktree,
            });
            Ok(())
        });
        methods.add_method("habits", |_lua, this, (): ()| {
            if this
                .session
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .is_some()
            {
                return Err(mlua::Error::external("a job records one session"));
            }
            let mut habits = this
                .habits
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            if *habits {
                return Err(mlua::Error::external("a job records one review"));
            }
            *habits = true;
            Ok(())
        });
    }
}

pub fn store_every(
    lua: &Lua,
    expr: &str,
    opts: &Table,
    func: Function,
    slot: &Mutex<Vec<Spec>>,
) -> mlua::Result<()> {
    let schedule = parse_when(expr).map_err(external)?;
    let Opts {
        name,
        catch_up,
        overlap,
        rate,
        owner,
        created_by,
        session,
        reason,
    } = read_opts(lua, opts)?;
    let spec = schedule_spec(
        name.clone(),
        schedule,
        Policy {
            catch_up,
            overlap,
            rate_secs: rate,
        },
        Origin {
            owner,
            created_by,
            session,
            reason,
        },
    )
    .map_err(external)?;
    push(lua, slot, spec, func)
}

pub fn store_on(
    lua: &Lua,
    event: &str,
    second: Value,
    third: Option<Function>,
    slot: &Mutex<Vec<Spec>>,
) -> mlua::Result<()> {
    let (opts, func) = match (second, third) {
        (Value::Function(func), None) => (None, func),
        (Value::Table(opts), Some(func)) => (Some(opts), func),
        _ => return Err(mlua::Error::external("on takes an event and a function")),
    };
    let mut opts = match &opts {
        Some(opts) => read_opts(lua, opts)?,
        None => Opts {
            name: String::new(),
            catch_up: CatchUp::Skip,
            overlap: Overlap::Skip,
            rate: 60,
            owner: owner_of(lua)?,
            created_by: created_by_of(lua)?,
            session: text_of(lua, "mancer_job_session")?,
            reason: text_of(lua, "mancer_job_reason")?,
        },
    };
    let Opts {
        name,
        overlap,
        rate,
        owner,
        created_by,
        session,
        reason,
        ..
    } = &mut opts;
    if name.is_empty() {
        *name = event.replace('.', "-");
    }
    let spec = event_spec(
        name.clone(),
        event.to_string(),
        Policy {
            catch_up: CatchUp::Skip,
            overlap: *overlap,
            rate_secs: *rate,
        },
        Origin {
            owner: *owner,
            created_by: created_by.clone(),
            session: session.clone(),
            reason: reason.clone(),
        },
    )
    .map_err(external)?;
    push(lua, slot, spec, func)
}

pub fn finish(slot: &Mutex<Vec<Spec>>) -> mlua::Result<Vec<Spec>> {
    let specs = slot
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .clone();
    Ok(specs)
}

pub fn fire(
    lua: &Lua,
    name: &str,
    event: &str,
    payload: &EventPayload,
) -> mlua::Result<FireReport> {
    let funcs: Table = lua.named_registry_value("mancer_job_fns")?;
    let func: Function = funcs
        .get(name)
        .map_err(|_| mlua::Error::external("job function is missing"))?;
    let state = lua.create_userdata(FireState {
        session: Mutex::new(None),
        emits: Mutex::new(Vec::new()),
        notes: Mutex::new(Vec::new()),
        habits: Mutex::new(false),
    })?;
    lua.set_named_registry_value("mancer_fire", state.clone())?;
    let event_table = lua.create_table()?;
    if !payload.service.is_empty() {
        let service_table = lua.create_table()?;
        service_table.set("name", payload.service.clone())?;
        event_table.set("service", service_table)?;
    }
    if !event.is_empty() {
        event_table.set("name", event)?;
    }
    event_table.set("source", payload.source.clone())?;
    event_table.set("agent", payload.agent.clone())?;
    event_table.set("bot_id", payload.bot_id.clone())?;
    event_table.set("thread_id", payload.thread_id.clone())?;
    event_table.set("review_id", payload.review_id.clone())?;
    event_table.set("job", payload.job.clone())?;
    event_table.set("error", payload.error.clone())?;
    event_table.set("ok", payload.ok)?;
    let payload = event_table;
    let called = func.call::<()>((state.clone(), payload));
    lua.set_named_registry_value("mancer_fire", Value::Nil)?;
    called?;
    let state = state.borrow::<FireState>()?;
    let session = state
        .session
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .take();
    let notes = state
        .notes
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .clone();
    let emits = state
        .emits
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .clone();
    let prompt = session
        .as_ref()
        .map(|session| session.prompt.clone())
        .unwrap_or_default();
    let agent = session
        .as_ref()
        .map(|session| session.agent.clone())
        .unwrap_or_default();
    let project = session
        .as_ref()
        .and_then(|session| (!session.project.is_empty()).then(|| session.project.clone()));
    let worktree = session.as_ref().is_some_and(|session| session.worktree);
    let habits = *state
        .habits
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    Ok(FireReport {
        result: result_text(session.as_ref(), &notes),
        message: message_text(session.as_ref(), &notes),
        prompt,
        agent,
        project,
        emits,
        worktree,
        habits,
    })
}

pub fn note_whatsapp(lua: &Lua, text: &str) -> mlua::Result<()> {
    let state: mlua::AnyUserData = lua
        .named_registry_value("mancer_fire")
        .map_err(|_| mlua::Error::external("notify is only valid inside a job"))?;
    let state = state.borrow::<FireState>()?;
    let mut notes = state
        .notes
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    if notes.len() >= 4 {
        return Err(mlua::Error::external("too many notices"));
    }
    notes.push(bounded(text.to_string(), 180)?);
    Ok(())
}

pub fn note_emit(lua: &Lua, event: &str) -> mlua::Result<()> {
    if !mancer_schedule::valid_event_name(event) {
        return Err(mlua::Error::external("invalid event name"));
    }
    let state: mlua::AnyUserData = lua
        .named_registry_value("mancer_fire")
        .map_err(|_| mlua::Error::external("emit is only valid inside a job"))?;
    let state = state.borrow::<FireState>()?;
    let mut emits = state
        .emits
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    if emits.len() >= 8 {
        return Err(mlua::Error::external("too many events"));
    }
    emits.push(event.to_string());
    Ok(())
}

pub fn is_user_automation(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "lua")
        && path
            .parent()
            .and_then(|parent| parent.file_name())
            .is_some_and(|name| name == "automations")
}

pub fn is_agent_automation(path: &Path) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };
    parent.file_name().is_some_and(|name| name == "agent")
        && parent
            .parent()
            .and_then(|path| path.file_name())
            .is_some_and(|name| name == "automations")
}

pub fn apply_origin(lua: &Lua, path: &Path, text: &str) -> mlua::Result<()> {
    let header = read_header(text);
    let owner = if is_agent_automation(path) {
        "agent"
    } else {
        "user"
    };
    let created_by = if header.created_by.is_empty() && owner == "agent" {
        "agent".to_string()
    } else {
        header.created_by
    };
    lua.set_named_registry_value("mancer_job_owner", owner)?;
    lua.set_named_registry_value("mancer_job_by", created_by)?;
    lua.set_named_registry_value("mancer_job_session", header.session)?;
    lua.set_named_registry_value("mancer_job_reason", header.reason)?;
    Ok(())
}

pub fn fill_loaded(slot: &Mutex<Vec<Spec>>, text: &str, from: usize) {
    if !text.starts_with("-- @mancer managed\n") {
        return;
    }
    let agent = quoted_field(text, "agent = ").unwrap_or_else(|| "mine".to_string());
    let project = quoted_field(text, "project = ").unwrap_or_default();
    let prompt = quoted_field(text, "prompt = ").unwrap_or_default();
    let worktree = bool_field(text, "worktree = ").unwrap_or(false);
    let mut specs = slot.lock().unwrap_or_else(|poison| poison.into_inner());
    for spec in specs.iter_mut().skip(from) {
        spec.agent.clone_from(&agent);
        spec.project.clone_from(&project);
        spec.prompt.clone_from(&prompt);
        spec.worktree = worktree;
    }
}

fn bool_field(text: &str, key: &str) -> Option<bool> {
    let rest = text.get(text.find(key)? + key.len()..)?.trim_start();
    if rest.starts_with("true") {
        Some(true)
    } else if rest.starts_with("false") {
        Some(false)
    } else {
        None
    }
}

fn quoted_field(text: &str, key: &str) -> Option<String> {
    let rest = text.get(text.find(key)? + key.len()..)?;
    let mut chars = rest.strip_prefix('"')?.chars();
    let mut out = String::new();
    while let Some(ch) = chars.next() {
        if ch == '"' {
            return Some(out);
        }
        if ch == '\\' {
            match chars.next()? {
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                '\\' => out.push('\\'),
                '"' => out.push('"'),
                _ => return None,
            }
        } else {
            out.push(ch);
        }
    }
    None
}

fn push(lua: &Lua, slot: &Mutex<Vec<Spec>>, spec: Spec, func: Function) -> mlua::Result<()> {
    let mut slot = slot.lock().unwrap_or_else(|poison| poison.into_inner());
    if slot.len() >= 64 {
        return Err(mlua::Error::external("too many jobs"));
    }
    if slot.iter().any(|current| current.name == spec.name) {
        return Err(mlua::Error::external(format!(
            "duplicate job {}",
            spec.name
        )));
    }
    let funcs: Table = lua.named_registry_value("mancer_job_fns")?;
    funcs.set(spec.name.clone(), func)?;
    slot.push(spec);
    Ok(())
}

struct Opts {
    name: String,
    catch_up: CatchUp,
    overlap: Overlap,
    rate: u64,
    owner: Owner,
    created_by: String,
    session: String,
    reason: String,
}

fn read_opts(lua: &Lua, opts: &Table) -> mlua::Result<Opts> {
    let name = opts.get::<Option<String>>("name")?.unwrap_or_default();
    let catch_up = parse_catch_up(&opts.get::<Option<String>>("catch_up")?.unwrap_or_default())
        .map_err(external)?;
    let overlap = parse_overlap(&opts.get::<Option<String>>("overlap")?.unwrap_or_default())
        .map_err(external)?;
    let rate = match opts.get::<Value>("rate")? {
        Value::Nil => 60,
        Value::Integer(value) => {
            let value = u64::try_from(value).map_err(|_| mlua::Error::external("invalid rate"))?;
            parse_rate(&value.to_string()).map_err(external)?
        }
        Value::String(text) => parse_rate(&text.to_str()?).map_err(external)?,
        _ => return Err(mlua::Error::external("invalid rate")),
    };
    Ok(Opts {
        name,
        catch_up,
        overlap,
        rate,
        owner: owner_of(lua)?,
        created_by: created_by_of(lua)?,
        session: text_of(lua, "mancer_job_session")?,
        reason: text_of(lua, "mancer_job_reason")?,
    })
}

fn owner_of(lua: &Lua) -> mlua::Result<Owner> {
    let text = text_of(lua, "mancer_job_owner")?;
    match text.as_str() {
        "agent" => Ok(Owner::Agent),
        _ => Ok(Owner::User),
    }
}

fn created_by_of(lua: &Lua) -> mlua::Result<String> {
    text_of(lua, "mancer_job_by")
}

fn text_of(lua: &Lua, key: &str) -> mlua::Result<String> {
    let value: Option<String> = lua.named_registry_value(key)?;
    Ok(value.unwrap_or_default())
}

fn message_text(session: Option<&SessionAsk>, notes: &[String]) -> String {
    let mut lines = Vec::new();
    if let Some(session) = session
        && !session.prompt.is_empty()
    {
        lines.push(session.prompt.chars().take(500).collect::<String>());
    }
    for note in notes {
        lines.push(note.chars().take(180).collect());
    }
    if lines.is_empty() {
        "ok".to_string()
    } else {
        lines.join("\n")
    }
}

fn result_text(session: Option<&SessionAsk>, notes: &[String]) -> String {
    let mut text = match session {
        Some(session) => format!(
            "session agent={} project={} worktree={} prompt={}",
            session.agent,
            session.project,
            session.worktree,
            session.prompt.chars().take(80).collect::<String>()
        ),
        None => "ok".to_string(),
    };
    for note in notes {
        text.push_str(" notify=");
        text.push_str(note);
    }
    text.chars().take(180).collect()
}

fn bounded(text: String, max: usize) -> mlua::Result<String> {
    if text.chars().count() > max {
        return Err(mlua::Error::external("job field is too long"));
    }
    Ok(text)
}

fn external(error: impl ToString) -> mlua::Error {
    mlua::Error::external(error.to_string())
}
