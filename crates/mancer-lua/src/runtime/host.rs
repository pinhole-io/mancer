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

fn permissions_table(lua: &Lua, slot: Arc<Mutex<Permissions>>) -> Result<Table, LuaError> {
    let table = lua.create_table().map_err(lua_message)?;
    let global_slot = Arc::clone(&slot);
    let call = lua
        .create_function(move |_lua, (_self, spec): (Table, Table)| {
            store_permissions(&spec, &global_slot, None)
        })
        .map_err(lua_message)?;
    let meta = lua.create_table().map_err(lua_message)?;
    meta.set("__call", call).map_err(lua_message)?;
    table.set_metatable(Some(meta));
    let agent_slot = Arc::clone(&slot);
    table
        .set(
            "for_agent",
            lua.create_function(move |_lua, (name, spec): (String, Table)| {
                if !valid_agent_name(&name) {
                    return Err(mlua::Error::external("invalid agent name"));
                }
                store_permissions(&spec, &agent_slot, Some(ScopeTarget::Agent(name)))
            })
            .map_err(lua_message)?,
        )
        .map_err(lua_message)?;
    let bot_slot = Arc::clone(&slot);
    table
        .set(
            "for_bot",
            lua.create_function(move |_lua, (id, spec): (String, Table)| {
                if !valid_bot_id(&id) {
                    return Err(mlua::Error::external("invalid bot id"));
                }
                store_permissions(&spec, &bot_slot, Some(ScopeTarget::Bot(id)))
            })
            .map_err(lua_message)?,
        )
        .map_err(lua_message)?;
    let source_slot = Arc::clone(&slot);
    table
        .set(
            "for_source",
            lua.create_function(move |_lua, (name, spec): (String, Table)| {
                let source = PermissionSource::parse(&name)
                    .map_err(|error| mlua::Error::external(error.to_string()))?;
                store_permissions(&spec, &source_slot, Some(ScopeTarget::Source(source)))
            })
            .map_err(lua_message)?,
        )
        .map_err(lua_message)?;
    table
        .set(
            "for_project",
            lua.create_function(move |_lua, (path, spec): (String, Table)| {
                if !valid_host_folder(&path) {
                    return Err(mlua::Error::external("invalid project path"));
                }
                store_permissions(
                    &spec,
                    &slot,
                    Some(ScopeTarget::Project(PathBuf::from(path))),
                )
            })
            .map_err(lua_message)?,
        )
        .map_err(lua_message)?;
    Ok(table)
}

fn store_permissions(
    spec: &Table,
    slot: &Mutex<Permissions>,
    target: Option<ScopeTarget>,
) -> mlua::Result<()> {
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
                tool: rule.get("tool")?,
                inside: rule.get("inside")?,
                outside: rule.get("outside")?,
                decide: rule.get("decide")?,
            });
        }
    }
    let defaults = target.is_none();
    let draft = permissions::parse_scope(
        preset.as_deref(),
        fallback.as_deref(),
        timeout.as_deref(),
        unanswered.as_deref(),
        rules,
        defaults,
    )
    .map_err(|error| mlua::Error::external(error.to_string()))?;
    let mut guard = slot.lock().unwrap_or_else(|poison| poison.into_inner());
    guard
        .install(target.unwrap_or(ScopeTarget::Global), draft)
        .map_err(|error| mlua::Error::external(error.to_string()))?;
    Ok(())
}

fn store_worktrees(spec: &Table, slot: &Mutex<WorktreeConfig>) -> mlua::Result<()> {
    let mut config = WorktreeConfig::default();
    if let Some(mode) = spec.get::<Option<String>>("default")? {
        if mode != "folder" && mode != "branch" {
            return Err(mlua::Error::external(
                "worktree default must be folder or branch",
            ));
        }
        config.default_mode = mode;
    }
    if let Some(dir) = spec.get::<Option<String>>("dir")? {
        if !dir.is_empty() {
            let path = PathBuf::from(&dir);
            if !path.is_absolute() || path.parent().is_none() || path == std::path::Path::new("/") {
                return Err(mlua::Error::external(
                    "the worktree location must be an absolute folder",
                ));
            }
        }
        config.dir = dir;
    }
    if let Some(prefix) = spec.get::<Option<String>>("prefix")? {
        if !valid_worktree_prefix(&prefix) {
            return Err(mlua::Error::external("invalid worktree prefix"));
        }
        config.prefix = prefix;
    }
    if let Some(list) = spec.get::<Option<Table>>("on_create")? {
        let mut argv = Vec::new();
        for value in list.sequence_values::<String>() {
            let arg = value?;
            if arg.is_empty() || arg.len() > 256 || arg.contains('\0') || argv.len() >= 16 {
                return Err(mlua::Error::external("invalid on_create command"));
            }
            argv.push(arg);
        }
        config.on_create = argv;
    }
    if let Some(flag) = spec.get::<Option<bool>>("allow_project_scripts")? {
        config.allow_project_scripts = flag;
    }
    if let Some(mode) = spec.get::<Option<String>>("submodules")? {
        if mode != "init" && mode != "skip" {
            return Err(mlua::Error::external(
                "worktree submodules must be init or skip",
            ));
        }
        config.submodules = mode;
    }
    if let Some(flag) = spec.get::<Option<bool>>("delete_with_thread")? {
        config.delete_with_thread = flag;
    }
    if let Some(flag) = spec.get::<Option<bool>>("delete_merged")? {
        config.delete_merged = flag;
    }
    if let Some(days) = spec.get::<Option<u32>>("idle_days")? {
        config.idle_days = days.min(3650);
    }
    if let Some(days) = spec.get::<Option<u32>>("settle_days")? {
        config.settle_days = days.min(3650);
    }
    if let Some(flag) = spec.get::<Option<bool>>("delete_unchanged")? {
        config.delete_unchanged = flag;
    }
    if let Some(flag) = spec.get::<Option<bool>>("keep_dirty")? {
        config.keep_dirty = flag;
    }
    *slot.lock().unwrap_or_else(|poison| poison.into_inner()) = config;
    Ok(())
}

fn valid_worktree_prefix(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 40
        && !text.starts_with('-')
        && text
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
}

fn store_config(spec: &Table, slot: &Mutex<HookBudget>) -> mlua::Result<()> {
    let mut budget = HookBudget::default();
    if let Some(ms) = spec.get::<Option<u64>>("prompt_budget_ms")? {
        budget.prompt = clamp_budget(ms);
    }
    if let Some(ms) = spec.get::<Option<u64>>("update_budget_ms")? {
        budget.update = clamp_budget(ms);
    }
    if let Some(ms) = spec.get::<Option<u64>>("turn_budget_ms")? {
        budget.turn = clamp_budget(ms);
    }
    *slot.lock().unwrap_or_else(|poison| poison.into_inner()) = budget;
    Ok(())
}

fn clamp_budget(ms: u64) -> Duration {
    Duration::from_millis(ms.clamp(10, 2_000))
}

fn store_chief(spec: &Table, slot: &Mutex<ChiefSpec>) -> mlua::Result<()> {
    let tools = match spec.get::<Option<Table>>("tools")? {
        None => None,
        Some(list) => {
            let mut names = Vec::new();
            for value in list.sequence_values::<String>() {
                names.push(value?);
            }
            Some(names)
        }
    };
    let draft = ChiefDraft {
        system: spec.get("system")?,
        system_mode: spec.get("system_mode")?,
        model: spec.get("model")?,
        thinking: spec.get("thinking")?,
        max_rounds: spec.get("max_rounds")?,
        tools,
    };
    let parsed =
        ChiefSpec::from_draft(draft).map_err(|error| mlua::Error::external(error.to_string()))?;
    *slot.lock().unwrap_or_else(|poison| poison.into_inner()) = parsed;
    Ok(())
}

fn store_bot(spec: &Table, slot: &Mutex<Vec<BotSpec>>) -> mlua::Result<()> {
    let credentials = match spec.get::<Option<Table>>("credentials")? {
        None => Vec::new(),
        Some(list) => {
            let mut aliases = Vec::new();
            for value in list.sequence_values::<String>() {
                aliases.push(value?);
            }
            aliases
        }
    };
    let vm_mode: String = spec.get("vm_mode")?;
    let draft = BotDraft {
        id: spec.get("id")?,
        name: spec.get("name")?,
        vm_mode,
        role_prompt: spec.get("role_prompt")?,
        wake_prompt: spec.get("wake_prompt")?,
        model: spec.get("model")?,
        thinking: spec.get("thinking")?,
        project: spec.get("project")?,
        profile_id: spec.get("profile_id")?,
        credentials,
    };
    let parsed =
        BotSpec::from_draft(draft).map_err(|error| mlua::Error::external(error.to_string()))?;
    let mut bots = slot.lock().unwrap_or_else(|poison| poison.into_inner());
    if bots.len() >= bots::BOT_CAP {
        return Err(mlua::Error::external("too many bots"));
    }
    if bots.iter().any(|bot| bot.id == parsed.id) {
        return Err(mlua::Error::external("duplicate bot id"));
    }
    bots.push(parsed);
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
    let model = optional_line(spec, "model")?;
    let thinking = optional_line(spec, "thinking")?;
    let default_folder = match spec.get::<Option<String>>("default_folder")? {
        Some(folder) if !folder.trim().is_empty() => {
            if !valid_host_folder(folder.trim()) {
                return Err(mlua::Error::external("invalid default_folder"));
            }
            Some(folder.trim().to_string())
        }
        _ => None,
    };
    let env = match spec.get::<Option<Table>>("env")? {
        None => Vec::new(),
        Some(table) => {
            let mut pairs = Vec::new();
            for pair in table.pairs::<String, String>() {
                pairs.push(pair?);
            }
            checked_env(pairs).map_err(|error| mlua::Error::external(error.to_string()))?
        }
    };
    let require_review = spec.get::<Option<bool>>("require_review")?.unwrap_or(false);
    let mut agent = AgentSpec::new(name, argv);
    agent.system = system;
    agent.model = model;
    agent.thinking = thinking;
    agent.default_folder = default_folder;
    agent.env = env;
    agent.require_review = require_review;
    agents.push(agent);
    Ok(())
}

fn optional_line(spec: &Table, key: &str) -> mlua::Result<Option<String>> {
    let value: Option<String> = spec.get(key)?;
    let Some(value) = value else {
        return Ok(None);
    };
    let value = value.trim().to_string();
    if value.is_empty() {
        return Ok(None);
    }
    if value.contains(['\0', '\n', '\r']) || value.len() > 128 {
        return Err(mlua::Error::external(format!("invalid {key}")));
    }
    Ok(Some(value))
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

pub(super) fn context(lua: &Lua, scope: &HookScope) -> Result<Table, LuaError> {
    let meta = lua.create_table().map_err(lua_message)?;
    meta.set("nativeMemory", scope.native_memory)
        .map_err(lua_message)?;
    let agent_table = lua.create_table().map_err(lua_message)?;
    agent_table
        .set("name", scope.agent.as_str())
        .map_err(lua_message)?;
    agent_table.set("meta", meta).map_err(lua_message)?;
    let ctx = lua.create_table().map_err(lua_message)?;
    ctx.set("session", scope.session.as_str())
        .map_err(lua_message)?;
    ctx.set("agent", agent_table).map_err(lua_message)?;
    ctx.set("source", scope.source.as_str())
        .map_err(lua_message)?;
    ctx.set("thread_id", scope.thread_id.as_str())
        .map_err(lua_message)?;
    ctx.set("project", scope.project.as_str())
        .map_err(lua_message)?;
    ctx.set("unattended", scope.unattended)
        .map_err(lua_message)?;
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
