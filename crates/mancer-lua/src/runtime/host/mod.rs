use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mlua::{Function, HookTriggers, Lua, Table, UserData, UserDataFields, UserDataMethods, Value};

use mancer_protocol::{
    WorktreeConfig, agent_name_from_program, valid_agent_name, valid_agent_word, valid_bot_id,
    valid_host_folder,
};
use mancer_schedule::Spec as JobSpec;
use mancer_services::Spec;

use crate::bots::{self, BotDraft, BotSpec};
use crate::chief::{ChiefDraft, ChiefSpec};
use crate::env::checked_env;
use crate::error::LuaError;
use crate::jobs::{self};
use crate::memory::MemoryStore;
use crate::permissions::{self, PermissionSource, Permissions, RawRule, ScopeTarget};
use crate::services::{self};

use super::*;
use super::{budget_hook, cap, lua_message};

mod prompt;
mod store;

use prompt::permissions_table;
pub(super) use prompt::{context, prompt_text, subscribed};
pub(super) use store::{applies, fail_closed};
use store::{same_session, store_agent, store_bot, store_chief, store_config, store_worktrees};

pub(super) struct HostSlots {
    pub(super) permissions: Arc<Mutex<Permissions>>,
    pub(super) agents: Arc<Mutex<Vec<AgentSpec>>>,
    pub(super) services: Arc<Mutex<Vec<Spec>>>,
    pub(super) jobs: Arc<Mutex<Vec<JobSpec>>>,
    pub(super) chief: Arc<Mutex<ChiefSpec>>,
    pub(super) bots: Arc<Mutex<Vec<BotSpec>>>,
    pub(super) budgets: Arc<Mutex<HookBudget>>,
    pub(super) worktrees: Arc<Mutex<WorktreeConfig>>,
    pub(super) kv_path: Option<PathBuf>,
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
        chief: chief_slot,
        bots: bots_slot,
        budgets: budgets_slot,
        worktrees: worktrees_slot,
        kv_path,
    } = slots;
    let hook_budget = Arc::clone(&budget);
    lua.set_hook(
        HookTriggers::new().every_nth_instruction(1_000),
        move |_lua, _debug| budget_hook(&hook_budget),
    );
    let kv = lua.create_table().map_err(lua_message)?;
    if let Some(path) = kv_path.as_ref() {
        super::kv::load(&kv, path)?;
    }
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
    mancer
        .set("kv", kv_table(lua, kv_path)?)
        .map_err(lua_message)?;
    mancer
        .set("permissions", permissions_table(lua, permissions_slot)?)
        .map_err(lua_message)?;
    mancer
        .set(
            "config",
            lua.create_function(move |_lua, spec: Table| store_config(&spec, &budgets_slot))
                .map_err(lua_message)?,
        )
        .map_err(lua_message)?;
    mancer
        .set(
            "worktrees",
            lua.create_function(move |_lua, spec: Table| store_worktrees(&spec, &worktrees_slot))
                .map_err(lua_message)?,
        )
        .map_err(lua_message)?;
    mancer
        .set(
            "chief",
            lua.create_function(move |_lua, spec: Table| store_chief(&spec, &chief_slot))
                .map_err(lua_message)?,
        )
        .map_err(lua_message)?;
    mancer
        .set(
            "bot",
            lua.create_function(move |_lua, spec: Table| store_bot(&spec, &bots_slot))
                .map_err(lua_message)?,
        )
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

fn kv_table(lua: &Lua, path: Option<PathBuf>) -> Result<Table, LuaError> {
    let table = lua.create_table().map_err(lua_message)?;
    table
        .set(
            "set",
            lua.create_function(move |lua, (key, value): (String, String)| {
                if key.len() > 256
                    || value.len() > 4096
                    || key.contains('\0')
                    || value.contains('\0')
                {
                    return Err(mlua::Error::external("kv entry is too large"));
                }
                let kv: Table = lua.named_registry_value("mancer_kv")?;
                let occupied = kv.get::<Option<String>>(key.as_str())?.is_some();
                if !occupied && kv_len(&kv)? >= 128 {
                    return Err(mlua::Error::external("kv is full"));
                }
                kv.set(key.clone(), value)?;
                if let Some(path) = path.as_ref() {
                    super::kv::save(&kv, path)
                        .map_err(|error| mlua::Error::external(error.to_string()))?;
                }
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

fn kv_len(table: &Table) -> mlua::Result<usize> {
    let mut count = 0usize;
    for pair in table.pairs::<String, Value>() {
        pair?;
        count += 1;
    }
    Ok(count)
}

pub(super) struct Prompt {
    pub(super) text: String,
}
