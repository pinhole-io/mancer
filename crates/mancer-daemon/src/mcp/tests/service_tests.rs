use super::*;

#[test]
fn services_start_and_sessions_prompt_ask() -> TestResult {
    let rt = build_rt()?;
    let runtime = mancer_lua::Runtime::open(None, Arc::new(InMemoryStore::default()))
        .map_err(|err| err.to_string())?;
    let project = std::env::temp_dir();
    let desk = Prompt::deny();
    rt.block_on(async {
        let s = require_allow(
            &desk,
            &runtime,
            &project,
            ToolKind::Execute,
            Some("sleep 1"),
            &[],
        )
        .await;
        assert!(s.is_err());
        let p = require_allow(
            &desk,
            &runtime,
            &project,
            ToolKind::Execute,
            Some("sessions.prompt"),
            &[],
        )
        .await;
        assert!(p.is_err());
        let o = require_allow(
            &desk,
            &runtime,
            &project,
            ToolKind::Execute,
            Some("reviews.open"),
            &[],
        )
        .await;
        assert!(o.is_err());
    });
    assert_eq!(desk.asks.load(Ordering::SeqCst), 3);
    Ok(())
}

#[test]
fn stop_pause_resume_and_service_start_ask() -> TestResult {
    let rt = build_rt()?;
    let lua = mancer_lua::Runtime::open(None, Arc::new(InMemoryStore::default()))
        .map_err(|err| err.to_string())?;
    let jobs = Arc::new(JobHost::open(&lua, None)?);
    let services = rt.block_on(async { ServiceHost::new(Supervisor::attach(), None) });
    let desk = Arc::new(Prompt::deny());
    let project = std::env::temp_dir();
    let parts = McpParts {
        jobs,
        services,
        lua: Arc::new(lua),
        sessions: desk.clone(),
        project: project.clone(),
    };
    rt.block_on(async {
        assert!(
            service_action(
                &parts,
                &serde_json::json!({ "action": "stop", "id": "svc" })
            )
            .await
            .is_err()
        );
        assert!(
            service_action(
                &parts,
                &serde_json::json!({ "action": "delete", "id": "svc" })
            )
            .await
            .is_err()
        );
        assert!(
            automation_action(&parts, &serde_json::json!({ "action": "pause" }))
                .await
                .is_err()
        );
        assert!(
            automation_action(&parts, &serde_json::json!({ "action": "resume" }))
                .await
                .is_err()
        );
        assert!(
            service_action(
                &parts,
                &serde_json::json!({
                    "action": "start",
                    "name": "hello",
                    "project": project.display().to_string(),
                    "run": "cargo test"
                }),
            )
            .await
            .is_err()
        );
    });
    assert_eq!(desk.asks.load(Ordering::SeqCst), 5);
    assert_eq!(
        desk.shown
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_str(),
        "services.start: cargo test"
    );
    desk.allow.store(true, Ordering::SeqCst);
    let before = desk.asks.load(Ordering::SeqCst);
    rt.block_on(async {
        let blocked = service_action(
            &parts,
            &serde_json::json!({
                "action": "start",
                "name": "hello",
                "project": project.display().to_string(),
                "run": "rm -rf /tmp/mancer-nope"
            }),
        )
        .await;
        assert!(blocked.is_err());
    });
    assert_eq!(desk.asks.load(Ordering::SeqCst), before);
    Ok(())
}

#[test]
fn start_returns_the_state_after_the_service_is_up() -> TestResult {
    let _guard = service_start_lock();
    let rt = build_rt()?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("mancer-mcp-ready-{}-{stamp}", std::process::id()));
    let thread = dir.join("thread");
    std::fs::create_dir_all(&thread).map_err(|err| err.to_string())?;
    let script = thread.join("hold");
    std::fs::write(&script, "#!/bin/sh\nsleep 30\n").map_err(|err| err.to_string())?;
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
    let state = body
        .get("state")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("start reply had no state: {reply}"))?;
    if state != "running" {
        return Err(format!("start returned {state}: {reply}"));
    }
    if body.get("listening").and_then(Value::as_bool).is_none() {
        return Err(format!("start did not report listening: {reply}"));
    }
    Ok(())
}

#[test]
fn delete_removes_the_service_record() -> TestResult {
    let _guard = service_start_lock();
    let rt = build_rt()?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let dir =
        std::env::temp_dir().join(format!("mancer-mcp-delete-{}-{stamp}", std::process::id()));
    let thread = dir.join("thread");
    std::fs::create_dir_all(&thread).map_err(|err| err.to_string())?;
    let script = thread.join("hold");
    std::fs::write(&script, "#!/bin/sh\nsleep 30\n").map_err(|err| err.to_string())?;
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
    let deleted = started.as_ref().ok().map(|_| {
        call_service(
            &socket,
            &thread,
            r#"{"action":"delete","id":"local/folder-job"}"#,
        )
    });
    let listed = call_service(&socket, &thread, r#"{"action":"status"}"#);
    let kept = services
        .supervisor
        .list()
        .iter()
        .any(|status| status.id == "local/folder-job");
    rt.block_on(services.supervisor.shutdown());
    cancel.cancel();
    let _ = rt.block_on(handle);
    let _ = std::fs::remove_dir_all(&dir);
    let start_reply = started?;
    let start = start_body(&start_reply)?;
    if start.get("state").and_then(Value::as_str) != Some("running") {
        return Err(format!("start was not running: {start_reply}"));
    }
    let delete_reply = deleted.ok_or_else(|| "delete was not called".to_string())??;
    let deleted = start_body(&delete_reply)?;
    let empty = deleted
        .get("services")
        .and_then(Value::as_array)
        .is_some_and(|rows| rows.is_empty());
    if !empty {
        return Err(format!("delete left a record: {delete_reply}"));
    }
    let status_reply = listed?;
    let status = start_body(&status_reply)?;
    let gone = status
        .get("services")
        .and_then(Value::as_array)
        .is_some_and(|rows| rows.is_empty());
    if !gone || kept {
        return Err(format!("status still lists the service: {status_reply}"));
    }
    Ok(())
}
