use super::*;

#[test]
fn the_desk_allows_its_own_mcp_tool() -> TestResult {
    let rt = build_rt()?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("mancer-own-mcp-{}-{stamp}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
    std::fs::write(
        dir.join("config.lua"),
        "mancer.permissions({ preset = \"strict\", fallback = \"deny\" })\n",
    )
    .map_err(|err| err.to_string())?;
    let runtime = Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()))
        .map_err(|err| err.to_string())?;
    let hub = Arc::new(Hub::new(
        PathBuf::from("/tmp"),
        Arc::new(crate::titles::Titles::open(None)),
    ));
    let project = PathBuf::from("/tmp");
    let source = RequestSource::Agent {
        agent: "harn".to_string(),
        thread_id: "t1".to_string(),
    };
    let owned = decide_permission(
        &runtime,
        &hub,
        rt.handle(),
        source.clone(),
        &project,
        ask("Approve tool call: mancer_services"),
    );
    assert_eq!(owned, Decision::Allow);
    assert!(desk_owns_mcp("mancer_automations"));
    assert!(desk_owns_mcp("mcp__mancer__services"));
    let other = decide_permission(
        &runtime,
        &hub,
        rt.handle(),
        source,
        &project,
        ask("Approve tool call: dispatch"),
    );
    assert_eq!(other, Decision::Deny);
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn jobs_off_does_not_block_an_mcp_prompt() -> TestResult {
    let rt = build_rt()?;
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let lua =
        Runtime::open(None, Arc::new(InMemoryStore::default())).map_err(|err| err.to_string())?;
    let jobs = Arc::new(JobHost::open(&lua, None)?);
    jobs.set_jobs_enabled(false);
    let desk = mcp_desk(&rt, &tmp, jobs)?;
    let err = rt
        .block_on(desk.prompt("", false, false, None))
        .map_or_else(|error| error, |_| panic!("an empty prompt is invalid"));
    assert_eq!(err, "invalid prompt");
    Ok(())
}

#[test]
fn a_global_pause_blocks_an_mcp_prompt() -> TestResult {
    let rt = build_rt()?;
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let lua =
        Runtime::open(None, Arc::new(InMemoryStore::default())).map_err(|err| err.to_string())?;
    let jobs = Arc::new(JobHost::open(&lua, None)?);
    jobs.pause_all();
    let desk = mcp_desk(&rt, &tmp, jobs)?;
    let err = rt
        .block_on(desk.prompt("hello", false, false, None))
        .map_or_else(
            |error| error,
            |_| panic!("a paused desk refuses a delegated prompt"),
        );
    assert_eq!(err, "everything is paused");
    Ok(())
}

#[test]
fn everything_still_asks_for_an_mcp_tool() -> TestResult {
    let rt = build_rt()?;
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let lua = Arc::new(
        Runtime::open(None, Arc::new(InMemoryStore::default())).map_err(|err| err.to_string())?,
    );
    let jobs = Arc::new(JobHost::open(&lua, None)?);
    let hub = Arc::new(Hub::new(
        tmp.path().to_path_buf(),
        Arc::new(crate::titles::Titles::open(None)),
    ));
    let (conn_id, sid, mut rx) = open_desk(&rt, &hub)?;
    let desk = Arc::new(McpSessions {
        roster: Arc::new(Mutex::new(Roster::pending(
            Vec::new(),
            false,
            None,
            tmp.path().to_path_buf(),
            Arc::new(|_, _, _, _| Decision::Deny),
            Arc::new(|_, _, _, _| mancer_protocol::QuestionAnswer::Cancel),
            None,
        ))),
        hub: Arc::clone(&hub),
        lua,
        memory: Arc::new(InMemoryStore::default()),
        porque: None,
        jobs,
        turn_runtime: rt.handle().clone(),
        cancel: CancellationToken::new(),
    });
    let ask_desk = Arc::clone(&desk);
    let pending = rt.spawn(async move {
        ask_desk
            .ask_permission(PermissionAsk {
                title: "services.start: cargo test".to_string(),
                kind: ToolKind::Execute,
                command: Some("services.start: cargo test".to_string()),
                paths: Vec::new(),
                input: String::new(),
                allow_once_id: "allow".to_string(),
                allow_always_id: "allow_always".to_string(),
                deny_id: "deny".to_string(),
            })
            .await
    });
    let _ = wait_for_permission(&rt, &mut rx)?;
    let req_id = hub.list_approvals().approvals[0].id.clone();
    hub.answer(conn_id, 2, &sid, &req_id, Decision::Deny);
    let decision = rt
        .block_on(async { tokio::time::timeout(Duration::from_secs(1), pending).await })
        .map_err(|_| "the MCP ask did not return".to_string())?
        .map_err(|error| error.to_string())?;
    assert_eq!(decision, Decision::Deny);
    Ok(())
}

#[test]
fn a_permission_names_the_tool() -> TestResult {
    let title = permission_title(&ToolAsk {
        tool: "dispatch".to_string(),
        detail: "This tool is not in the default read-only set.".to_string(),
        command: None,
        path: None,
    });
    if title != "dispatch: This tool is not in the default read-only set." {
        return Err(title);
    }
    Ok(())
}

#[test]
fn a_broken_config_starts_and_reports_lua_config_on_start() -> TestResult {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let config_dir = temp.path().join("config");
    std::fs::create_dir_all(&config_dir).map_err(|error| error.to_string())?;
    std::fs::write(config_dir.join("config.lua"), "this is not lua (\n")
        .map_err(|error| error.to_string())?;
    let project = temp.path().join("project");
    std::fs::create_dir_all(&project).map_err(|error| error.to_string())?;
    let settings = crate::Settings::new(project, temp.path().join("mancerd.sock"))
        .with_config_dir(Some(config_dir));
    let daemon = crate::Daemon::spawn(settings).map_err(|error| error.to_string())?;
    let client = mancer_protocol::Client::connect(daemon.socket_path())
        .map_err(|error| error.to_string())?;
    let started = client.session_start().map_err(|error| error.to_string())?;
    if started.project.is_empty() {
        return Err("the session did not name a project".to_string());
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while std::time::Instant::now() < deadline {
        match client
            .wait_event(Duration::from_millis(200))
            .map_err(|error| error.to_string())?
        {
            Some(mancer_protocol::ServerNotice::LuaConfig { issues })
                if issues.iter().any(|issue| issue.contains("config.lua")) =>
            {
                return Ok(());
            }
            Some(_) | None => {}
        }
    }
    Err("the start frame did not send a lua config notice".to_string())
}
