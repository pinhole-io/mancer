use super::*;

pub(super) fn store_permissions(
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

pub(super) fn store_worktrees(spec: &Table, slot: &Mutex<WorktreeConfig>) -> mlua::Result<()> {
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

pub(super) fn valid_worktree_prefix(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 40
        && !text.starts_with('-')
        && text
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
}

pub(super) fn store_config(spec: &Table, slot: &Mutex<HookBudget>) -> mlua::Result<()> {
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

pub(super) fn clamp_budget(ms: u64) -> Duration {
    Duration::from_millis(ms.clamp(10, 2_000))
}

pub(super) fn store_chief(spec: &Table, slot: &Mutex<ChiefSpec>) -> mlua::Result<()> {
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

pub(super) fn store_bot(spec: &Table, slot: &Mutex<Vec<BotSpec>>) -> mlua::Result<()> {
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

pub(super) fn store_agent(spec: &Table, slot: &Mutex<Vec<AgentSpec>>) -> mlua::Result<()> {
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

pub(super) fn optional_line(spec: &Table, key: &str) -> mlua::Result<Option<String>> {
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

pub(super) const SYSTEM_LIMIT: usize = 8 * 1024;

pub(super) fn agent_system(spec: &Table) -> mlua::Result<String> {
    let system: Option<String> = spec.get("system")?;
    let system = system.unwrap_or_default();
    if system.as_bytes().contains(&0) || system.len() > SYSTEM_LIMIT {
        return Err(mlua::Error::external("system prompt is invalid"));
    }
    Ok(system.trim().to_string())
}

pub(super) fn same_session(active: &Mutex<String>, session: &str) -> mlua::Result<()> {
    let current = active.lock().unwrap_or_else(|poison| poison.into_inner());
    if current.as_str() != session {
        return Err(mlua::Error::external(
            "the session does not match this turn",
        ));
    }
    Ok(())
}

pub(in super::super) fn applies(spec: &Table, agent: &str) -> Result<bool, LuaError> {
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

pub(in super::super) fn fail_closed(spec: &Table) -> Result<bool, LuaError> {
    let fail: String = spec.get("fail").map_err(lua_message)?;
    match fail.as_str() {
        "open" => Ok(false),
        "closed" => Ok(true),
        other => Err(LuaError::Message(format!(
            "fail must be open or closed, got {other}"
        ))),
    }
}
