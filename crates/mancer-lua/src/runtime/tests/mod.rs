use super::*;
use crate::memory::InMemoryStore;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::time::Instant;

mod agent_tests;
mod keep_tests;
mod turn_tests;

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
        include_str!("../../../../../examples/config/middleware/memory.lua"),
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
