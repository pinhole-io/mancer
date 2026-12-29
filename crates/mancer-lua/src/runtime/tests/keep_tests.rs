use super::*;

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
    let runtime = Runtime::open_resilient(Some(dir.clone()), Arc::new(InMemoryStore::default()))?;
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
    let runtime = Runtime::open_resilient(Some(dir.clone()), Arc::new(InMemoryStore::default()))?;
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
    let runtime = Runtime::open_resilient(Some(dir.clone()), Arc::new(InMemoryStore::default()))?;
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
