use std::sync::{Arc, Mutex};
use std::time::Instant;

use mlua::{Function, HookTriggers, Lua, Table, UserData, UserDataFields, UserDataMethods, Value};

use mancer_protocol::{agent_name_from_program, valid_agent_name, valid_agent_word};
use mancer_schedule::Spec as JobSpec;
use mancer_services::Spec;

use crate::error::LuaError;
use crate::jobs::{self};
use crate::memory::MemoryStore;
use crate::permissions::{self, Permissions, RawRule};
use crate::services::{self};

use super::*;
use super::{budget_hook, cap, lua_message};

pub(super) struct HostSlots {
    pub(super) permissions: Arc<Mutex<Option<Permissions>>>,
    pub(super) agents: Arc<Mutex<Vec<AgentSpec>>>,
    pub(super) services: Arc<Mutex<Vec<Spec>>>,
    pub(super) jobs: Arc<Mutex<Vec<JobSpec>>>,
}

pub(super) fn install_host(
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
    let hook_budget = Arc::clone(&budget);
    lua.set_hook(
        HookTriggers::new().every_nth_instruction(1_000),
        move |_lua, _debug| budget_hook(&hook_budget),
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
        .set(
            "memory",
            memory_table(lua, recall_memory, recall_session, Arc::clone(&budget))?,
        )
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
    seal_lua(lua, &budget)
}

fn seal_lua(lua: &Lua, budget: &Arc<Mutex<Option<Instant>>>) -> Result<(), LuaError> {
    let hook_budget = Arc::clone(budget);
    let hook = lua
        .create_function(move |_, thread: mlua::Thread| {
            let budget = Arc::clone(&hook_budget);
            thread.set_hook(
                HookTriggers::new().every_nth_instruction(1_000),
                move |_lua, _debug| budget_hook(&budget),
            );
            Ok(())
        })
        .map_err(lua_message)?;
    lua.globals()
        .set("mancer_hook_thread", hook)
        .map_err(lua_message)?;
    lua.load(
        r#"
load = nil
loadfile = nil
dofile = nil
local create = coroutine.create
local resume = coroutine.resume
function coroutine.create(f)
  local thread = create(f)
  mancer_hook_thread(thread)
  return thread
end
function coroutine.wrap(f)
  local thread = coroutine.create(f)
  return function(...)
    local results = {resume(thread, ...)}
    if not results[1] then
      error(results[2], 2)
    end
    return table.unpack(results, 2)
  end
end
local rep = string.rep
function string.rep(text, count, sep)
  if type(count) == "number" and count > 10000 then
    error("string.rep is too large")
  end
  return rep(text, count, sep)
end
mancer_hook_thread = nil
"#,
    )
    .exec()
    .map_err(lua_message)
}

fn memory_table(
    lua: &Lua,
    memory: Arc<dyn MemoryStore>,
    active_session: Arc<Mutex<String>>,
    budget: Arc<Mutex<Option<Instant>>>,
) -> Result<Table, LuaError> {
    let table = lua.create_table().map_err(lua_message)?;
    let recall_memory = Arc::clone(&memory);
    let recall_session = Arc::clone(&active_session);
    let recall_budget = Arc::clone(&budget);
    table
        .set(
            "recall",
            lua.create_function(move |_, (session, text): (String, String)| {
                budget_hook(&recall_budget)?;
                same_session(&recall_session, &session)?;
                Ok(recall_memory.recall(&session, &text))
            })
            .map_err(lua_message)?,
        )
        .map_err(lua_message)?;
    let ingest_budget = budget;
    table
        .set(
            "ingest",
            lua.create_function(move |_, (session, transcript): (String, String)| {
                budget_hook(&ingest_budget)?;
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
    let system = agent_system(spec)?;
    agents.push(AgentSpec { name, argv, system });
    Ok(())
}

const SYSTEM_LIMIT: usize = 8 * 1024;

fn agent_system(spec: &Table) -> mlua::Result<String> {
    let system: Option<String> = spec.get("system")?;
    let system = system.unwrap_or_default();
    if system.as_bytes().contains(&0) || system.len() > SYSTEM_LIMIT {
        return Err(mlua::Error::external("system prompt is invalid"));
    }
    Ok(system.trim().to_string())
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

pub(super) fn context(
    lua: &Lua,
    session: &str,
    agent: &str,
    native_memory: bool,
) -> Result<Table, LuaError> {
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

pub(super) fn applies(spec: &Table, agent: &str) -> Result<bool, LuaError> {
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

pub(super) fn subscribed(spec: &Table, kind: &str) -> Result<bool, LuaError> {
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

pub(super) fn fail_closed(spec: &Table) -> Result<bool, LuaError> {
    let fail: String = spec.get("fail").map_err(lua_message)?;
    match fail.as_str() {
        "open" => Ok(false),
        "closed" => Ok(true),
        other => Err(LuaError::Message(format!(
            "fail must be open or closed, got {other}"
        ))),
    }
}

pub(super) fn prompt_text(value: Value) -> Result<String, LuaError> {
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

pub(super) struct Prompt {
    pub(super) text: String,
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
