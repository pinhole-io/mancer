use super::*;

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
        Err(LuaError::Message(message)) if message.contains("system prompt is invalid") => Ok(()),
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
