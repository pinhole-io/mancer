use super::*;

#[test]
fn allow_and_deny_skip_the_dialog() -> TestResult {
    let rt = build_rt()?;
    let project = std::env::temp_dir();
    let desk = Prompt::deny();
    let allow = lua_with(
        "mancer.permissions({ preset = \"trusting\", fallback = \"deny\" })\n",
        "allow",
    )?;
    rt.block_on(require_allow(
        &desk,
        &allow.runtime,
        &project,
        ToolKind::Execute,
        Some("reviews.open"),
        &[],
    ))?;
    assert_eq!(desk.asks.load(Ordering::SeqCst), 0);
    let deny = lua_with("mancer.permissions({ fallback = \"deny\" })\n", "deny")?;
    let denied = rt.block_on(require_allow(
        &desk,
        &deny.runtime,
        &project,
        ToolKind::Execute,
        Some("reviews.open"),
        &[],
    ));
    assert!(denied.is_err());
    assert_eq!(desk.asks.load(Ordering::SeqCst), 0);
    let _ = std::fs::remove_dir_all(&allow.dir);
    let _ = std::fs::remove_dir_all(&deny.dir);
    Ok(())
}

#[test]
fn a_relative_project_starts_in_the_thread_folder() -> TestResult {
    let _guard = service_start_lock();
    let rt = build_rt()?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let dir =
        std::env::temp_dir().join(format!("mancer-mcp-folder-{}-{stamp}", std::process::id()));
    let thread = dir.join("thread");
    let daemon = dir.join("daemon");
    std::fs::create_dir_all(&thread).map_err(|err| err.to_string())?;
    std::fs::create_dir_all(&daemon).map_err(|err| err.to_string())?;
    std::fs::write(thread.join("marker"), b"here").map_err(|err| err.to_string())?;
    let script = thread.join("hold");
    std::fs::write(
        &script,
        "#!/bin/sh\nif [ -f marker ]; then echo started; fi\nsleep 30\n",
    )
    .map_err(|err| err.to_string())?;
    let mut permissions = std::fs::metadata(&script)
        .map_err(|err| err.to_string())?
        .permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o700);
    std::fs::set_permissions(&script, permissions).map_err(|err| err.to_string())?;
    let config = dir.join("config");
    std::fs::create_dir_all(&config).map_err(|err| err.to_string())?;
    std::fs::write(
        config.join("config.lua"),
        "mancer.permissions({\n  rules = {\n    { kind = \"execute\", decide = \"allow\" },\n  },\n  fallback = \"deny\",\n})\n",
    )
    .map_err(|err| err.to_string())?;
    let lua = mancer_lua::Runtime::open(Some(config), Arc::new(InMemoryStore::default()))
        .map_err(|err| err.to_string())?;
    let jobs = Arc::new(JobHost::open(&lua, None)?);
    let services = rt.block_on(async { ServiceHost::new(Supervisor::attach(), None) });
    let socket = dir.join("mcp.sock");
    let cancel = CancellationToken::new();
    let desk = Arc::new(Prompt::deny());
    desk.allow.store(true, Ordering::SeqCst);
    let handle = start(
        socket.clone(),
        cancel.clone(),
        rt.handle(),
        McpParts {
            jobs,
            services: services.clone(),
            lua: Arc::new(lua),
            sessions: desk,
            project: daemon,
        },
    )
    .map_err(|err| err.to_string())?;
    let thread = std::fs::canonicalize(&thread).map_err(|err| err.to_string())?;
    let script = std::fs::canonicalize(&script).map_err(|err| err.to_string())?;
    let started = call_start(&socket, &thread, &script);
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut logs = String::new();
    let mut state = String::from("missing");
    while Instant::now() < deadline {
        logs = services
            .supervisor
            .logs("local/folder-job")
            .unwrap_or_default();
        state = services
            .supervisor
            .list()
            .into_iter()
            .find(|status| status.id == "local/folder-job")
            .map(|status| status.state.as_str().to_string())
            .unwrap_or_else(|| "missing".to_string());
        if state == "running" && logs.contains("started") {
            break;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    let _ = services.supervisor.stop("local/folder-job");
    rt.block_on(services.supervisor.shutdown());
    cancel.cancel();
    let _ = rt.block_on(handle);
    let _ = std::fs::remove_dir_all(&dir);
    let reply = started?;
    if !reply.contains("folder-job") {
        return Err(reply);
    }
    if state != "running" || !logs.contains("started") {
        return Err(format!("state {state}, logs {logs}"));
    }
    Ok(())
}

#[test]
fn start_reports_listening_when_the_command_binds_the_assigned_port() -> TestResult {
    let _guard = service_start_lock();
    let rt = build_rt()?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let dir =
        std::env::temp_dir().join(format!("mancer-mcp-listen-{}-{stamp}", std::process::id()));
    let thread = dir.join("thread");
    std::fs::create_dir_all(&thread).map_err(|err| err.to_string())?;
    let script = thread.join("listen");
    std::fs::write(
        &script,
        "#!/bin/sh\npython3 -c 'import os,socket,time\ns=socket.socket()\ns.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)\ns.bind((\"127.0.0.1\", int(os.environ[\"PORT\"])))\ns.listen()\ntime.sleep(30)'\n",
    )
    .map_err(|err| err.to_string())?;
    let mut permissions = std::fs::metadata(&script)
        .map_err(|err| err.to_string())?
        .permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o700);
    std::fs::set_permissions(&script, permissions).map_err(|err| err.to_string())?;
    let config = dir.join("config");
    std::fs::create_dir_all(&config).map_err(|err| err.to_string())?;
    std::fs::write(
        config.join("config.lua"),
        "mancer.permissions({\n  rules = {\n    { kind = \"execute\", decide = \"allow\" },\n  },\n  fallback = \"deny\",\n})\n",
    )
    .map_err(|err| err.to_string())?;
    let lua = mancer_lua::Runtime::open(Some(config), Arc::new(InMemoryStore::default()))
        .map_err(|err| err.to_string())?;
    let jobs = Arc::new(JobHost::open(&lua, None)?);
    let services = rt.block_on(async { ServiceHost::new(Supervisor::attach(), None) });
    let socket = dir.join("mcp.sock");
    let cancel = CancellationToken::new();
    let desk = Arc::new(Prompt::deny());
    desk.allow.store(true, Ordering::SeqCst);
    let handle = start(
        socket.clone(),
        cancel.clone(),
        rt.handle(),
        McpParts {
            jobs,
            services: services.clone(),
            lua: Arc::new(lua),
            sessions: desk,
            project: thread.clone(),
        },
    )
    .map_err(|err| err.to_string())?;
    let thread = std::fs::canonicalize(&thread).map_err(|err| err.to_string())?;
    let script = std::fs::canonicalize(&script).map_err(|err| err.to_string())?;
    let started = call_start(&socket, &thread, &script);
    let _ = services.supervisor.stop("local/folder-job");
    rt.block_on(services.supervisor.shutdown());
    cancel.cancel();
    let _ = rt.block_on(handle);
    let _ = std::fs::remove_dir_all(&dir);
    let reply = started?;
    let body = start_body(&reply)?;
    if body.get("state").and_then(Value::as_str) != Some("running") {
        return Err(format!("start was not running: {reply}"));
    }
    if body.get("listening") != Some(&Value::Bool(true)) {
        return Err(format!("start did not report the open port: {reply}"));
    }
    Ok(())
}

#[test]
fn delegate_forwards_the_worktree_flag() -> TestResult {
    let rt = build_rt()?;
    let (parts, recall, dir) = allowed_parts("delegate", &rt)?;
    let missing = rt.block_on(session_action(
        &parts,
        &serde_json::json!({ "action": "delegate", "prompt": "fix the export" }),
    ))?;
    assert_eq!(missing["ok"], true);
    assert!(recall.fresh.load(Ordering::SeqCst));
    assert!(!recall.worktree.load(Ordering::SeqCst));
    rt.block_on(session_action(
        &parts,
        &serde_json::json!({
            "action": "delegate",
            "prompt": "fix the export",
            "worktree": true
        }),
    ))?;
    assert!(recall.worktree.load(Ordering::SeqCst));
    rt.block_on(session_action(
        &parts,
        &serde_json::json!({
            "action": "delegate",
            "prompt": "status",
            "thread_id": "18ec87abab4ea211"
        }),
    ))?;
    assert!(!recall.fresh.load(Ordering::SeqCst));
    assert_eq!(
        recall
            .thread_id
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_str(),
        "18ec87abab4ea211"
    );
    let mixed = rt.block_on(session_action(
        &parts,
        &serde_json::json!({
            "action": "delegate",
            "prompt": "status",
            "thread_id": "18ec87abab4ea211",
            "worktree": true
        }),
    ));
    assert!(mixed.is_err());
    let bad = rt.block_on(session_action(
        &parts,
        &serde_json::json!({
            "action": "delegate",
            "prompt": "fix the export",
            "worktree": "yes"
        }),
    ));
    assert!(bad.is_err());
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&parts.project);
    Ok(())
}

#[test]
fn reviews_open_audits_and_notifies() -> TestResult {
    let rt = build_rt()?;
    let (parts, recall, dir) = allowed_parts("reviews", &rt)?;
    let denied = rt.block_on(review_action(
        &McpParts {
            lua: Arc::new(
                mancer_lua::Runtime::open(None, Arc::new(InMemoryStore::default()))
                    .map_err(|err| err.to_string())?,
            ),
            ..parts.clone()
        },
        &serde_json::json!({ "action": "open" }),
    ));
    assert!(denied.is_err());
    let opened = rt.block_on(review_action(
        &parts,
        &serde_json::json!({ "action": "open" }),
    ))?;
    let id = opened["id"]
        .as_str()
        .ok_or_else(|| "missing id".to_string())?;
    assert!(!id.is_empty());
    assert_eq!(opened["branch"], "mancer/task");
    assert_eq!(
        recall
            .review
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_str(),
        id
    );
    let audit = std::fs::read_to_string(dir.join("automations").join("audit.log"))
        .map_err(|err| err.to_string())?;
    assert!(audit.contains("reviews.open"));
    assert!(audit.contains(id));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&parts.project);
    Ok(())
}
