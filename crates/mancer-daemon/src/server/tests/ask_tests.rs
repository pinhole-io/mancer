use super::*;

#[test]
fn an_agent_ask_ignores_the_lua_clock_and_a_deny_returns() -> TestResult {
    let rt = build_rt()?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "mancer-unbounded-ask-{}-{stamp}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
    std::fs::write(
        dir.join("config.lua"),
        "mancer.permissions({ preset = \"strict\", fallback = \"me\", timeout = \"50ms\" })\n",
    )
    .map_err(|err| err.to_string())?;
    let runtime = Arc::new(
        Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()))
            .map_err(|err| err.to_string())?,
    );
    let hub = Arc::new(Hub::new(
        PathBuf::from("/tmp"),
        Arc::new(crate::titles::Titles::open(None)),
    ));
    let (conn_id, sid, mut rx) = open_desk(&rt, &hub)?;
    let project = PathBuf::from("/tmp");
    let lua = Arc::clone(&runtime);
    let ask_hub = Arc::clone(&hub);
    let handle = rt.handle().clone();
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let decision = decide_permission(
            &lua,
            &ask_hub,
            &handle,
            RequestSource::Agent {
                agent: "harn".to_string(),
                thread_id: "t1".to_string(),
            },
            &project,
            ask("Approve tool call: dispatch"),
        );
        let _ = done_tx.send(decision);
    });
    let requested = wait_for_permission(&rt, &mut rx)?;
    if requested.contains("expires_unix") {
        return Err(release_ask(
            &hub,
            conn_id,
            &sid,
            &done_rx,
            format!("the agent card has an expiry: {requested}"),
        ));
    }
    let listed = hub.list_approvals();
    if listed.approvals.len() != 1 {
        return Err(release_ask(
            &hub,
            conn_id,
            &sid,
            &done_rx,
            format!("the agent ask queued {} cards", listed.approvals.len()),
        ));
    }
    let req_id = listed.approvals[0].id.clone();

    let expire_hub = Arc::clone(&hub);
    let expired = rt
        .block_on(async move {
            tokio::time::timeout(
                Duration::from_secs(2),
                expire_hub.request_approval_async(
                    agent_spec("timed"),
                    Some(Duration::from_millis(30)),
                    Decision::Deny,
                ),
            )
            .await
        })
        .map_err(|_| "a timed approval stalled".to_string())?;
    assert_eq!(expired, Decision::Deny);
    rt.block_on(async { tokio::time::sleep(Duration::from_millis(80)).await });
    let still = hub.list_approvals();
    if still.approvals.len() != 1 || still.approvals[0].id != req_id {
        return Err(release_ask(
            &hub,
            conn_id,
            &sid,
            &done_rx,
            format!(
                "the agent ask did not outlive the clock: {} cards left",
                still.approvals.len()
            ),
        ));
    }
    if done_rx.try_recv().is_ok() {
        return Err("the agent ask returned before a decision".to_string());
    }

    hub.answer(conn_id, 2, &sid, &req_id, Decision::Deny);
    let decision = done_rx
        .recv_timeout(Duration::from_secs(1))
        .map_err(|_| "deny did not return".to_string())?;
    assert_eq!(decision, Decision::Deny);
    assert!(hub.list_approvals().approvals.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn an_unknown_tool_ask_has_no_expiry() -> TestResult {
    let rt = build_rt()?;
    let runtime =
        Runtime::open(None, Arc::new(InMemoryStore::default())).map_err(|err| err.to_string())?;
    let hub = Arc::new(Hub::new(
        PathBuf::from("/tmp"),
        Arc::new(crate::titles::Titles::open(None)),
    ));
    let (conn_id, sid, mut rx) = open_desk(&rt, &hub)?;
    let project = PathBuf::from("/tmp");
    let ask_hub = Arc::clone(&hub);
    let handle = rt.handle().clone();
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let answer = tool_decision(
            &runtime,
            &ask_hub,
            &handle,
            RequestSource::Agent {
                agent: "harn".to_string(),
                thread_id: "t1".to_string(),
            },
            &project,
            ToolAsk {
                tool: "dispatch".to_string(),
                detail: String::new(),
                command: None,
                path: None,
            },
        );
        let _ = done_tx.send(answer);
    });
    let requested = wait_for_permission(&rt, &mut rx)?;
    if requested.contains("expires_unix") {
        return Err(release_ask(
            &hub,
            conn_id,
            &sid,
            &done_rx,
            format!("the tool card has an expiry: {requested}"),
        ));
    }
    let listed = hub.list_approvals();
    if listed.approvals.len() != 1 {
        return Err(release_ask(
            &hub,
            conn_id,
            &sid,
            &done_rx,
            format!("the tool ask queued {} cards", listed.approvals.len()),
        ));
    }
    let req_id = listed.approvals[0].id.clone();
    rt.block_on(async { tokio::time::sleep(Duration::from_millis(80)).await });
    if done_rx.try_recv().is_ok() {
        return Err("the tool ask returned before a decision".to_string());
    }
    hub.answer(conn_id, 2, &sid, &req_id, Decision::Deny);
    let answer = done_rx
        .recv_timeout(Duration::from_secs(1))
        .map_err(|_| "deny did not return".to_string())?;
    assert_eq!(answer, ToolAnswer::Deny);
    assert!(hub.list_approvals().approvals.is_empty());
    Ok(())
}

#[test]
fn file_changes_allow_a_fetch_and_still_ask_for_an_edit() -> TestResult {
    let rt = build_rt()?;
    let (_dir, runtime) =
        lua_runtime("mancer.permissions({ preset = \"strict\", fallback = \"me\" })\n")?;
    let hub = Arc::new(Hub::new(
        PathBuf::from("/tmp"),
        Arc::new(crate::titles::Titles::open(None)),
    ));
    hub.set_ask_mode(AskMode::Files);
    let (conn_id, sid, mut rx) = open_desk(&rt, &hub)?;
    let fetch = rt.block_on(async {
        tokio::time::timeout(
            Duration::from_secs(1),
            evaluate_approval_async(
                &runtime,
                &hub,
                std::path::Path::new("/tmp"),
                kind_spec(ToolKind::Fetch, "fetch"),
            ),
        )
        .await
    });
    let fetch = fetch.map_err(|_| "a fetch ask stayed open".to_string())?;
    assert_eq!(fetch, Decision::Allow);
    assert!(hub.list_approvals().approvals.is_empty());

    let edit_hub = Arc::clone(&hub);
    let edit_lua = Arc::clone(&runtime);
    let pending = rt.spawn(async move {
        evaluate_approval_async(
            &edit_lua,
            &edit_hub,
            std::path::Path::new("/tmp"),
            kind_spec(ToolKind::Edit, "write"),
        )
        .await
    });
    let _ = wait_for_permission(&rt, &mut rx)?;
    let req_id = hub.list_approvals().approvals[0].id.clone();
    hub.answer(conn_id, 2, &sid, &req_id, Decision::Deny);
    let decision = rt
        .block_on(async { tokio::time::timeout(Duration::from_secs(1), pending).await })
        .map_err(|_| "the edit ask did not return".to_string())?
        .map_err(|error| error.to_string())?;
    assert_eq!(decision, Decision::Deny);
    Ok(())
}

#[test]
fn allow_all_allows_an_ask_and_a_lua_deny_still_denies() -> TestResult {
    let rt = build_rt()?;
    let (_dir, runtime) =
        lua_runtime("mancer.permissions({ preset = \"strict\", fallback = \"me\" })\n")?;
    let hub = Arc::new(Hub::new(
        PathBuf::from("/tmp"),
        Arc::new(crate::titles::Titles::open(None)),
    ));
    hub.set_ask_mode(AskMode::AllowAll);
    let allowed = rt
        .block_on(async {
            tokio::time::timeout(
                Duration::from_secs(1),
                evaluate_approval_async(
                    &runtime,
                    &hub,
                    std::path::Path::new("/tmp"),
                    kind_spec(ToolKind::Execute, "shell"),
                ),
            )
            .await
        })
        .map_err(|_| "allow all still asked".to_string())?;
    assert_eq!(allowed, Decision::Allow);

    let (_deny_dir, deny_runtime) = lua_runtime(
        "mancer.permissions({ rules = { { kind = \"execute\", decide = \"deny\" } } })\n",
    )?;
    let denied = rt.block_on(evaluate_approval_async(
        &deny_runtime,
        &hub,
        std::path::Path::new("/tmp"),
        kind_spec(ToolKind::Execute, "shell"),
    ));
    assert_eq!(denied, Decision::Deny);
    Ok(())
}

#[test]
fn an_unknown_tool_follows_the_ask_mode() -> TestResult {
    let rt = build_rt()?;
    let runtime = Runtime::open(None, Arc::new(InMemoryStore::default()))
        .map_err(|error| error.to_string())?;
    let hub = Arc::new(Hub::new(
        PathBuf::from("/tmp"),
        Arc::new(crate::titles::Titles::open(None)),
    ));
    hub.set_ask_mode(AskMode::AllowAll);
    let project = PathBuf::from("/tmp");
    let allowed = tool_decision(
        &runtime,
        &hub,
        rt.handle(),
        RequestSource::Agent {
            agent: "harn".to_string(),
            thread_id: "t1".to_string(),
        },
        &project,
        ToolAsk {
            tool: "dispatch".to_string(),
            detail: String::new(),
            command: None,
            path: None,
        },
    );
    assert_eq!(allowed, ToolAnswer::Allow);
    assert!(hub.list_approvals().approvals.is_empty());

    hub.set_ask_mode(AskMode::Everything);
    let (conn_id, sid, mut rx) = open_desk(&rt, &hub)?;
    let ask_hub = Arc::clone(&hub);
    let handle = rt.handle().clone();
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let answer = tool_decision(
            &runtime,
            &ask_hub,
            &handle,
            RequestSource::Agent {
                agent: "harn".to_string(),
                thread_id: "t1".to_string(),
            },
            &project,
            ToolAsk {
                tool: "dispatch".to_string(),
                detail: String::new(),
                command: None,
                path: None,
            },
        );
        let _ = done_tx.send(answer);
    });
    let _ = wait_for_permission(&rt, &mut rx)?;
    let req_id = hub.list_approvals().approvals[0].id.clone();
    hub.answer(conn_id, 2, &sid, &req_id, Decision::Deny);
    let answer = done_rx
        .recv_timeout(Duration::from_secs(1))
        .map_err(|_| "the unknown tool ask did not return".to_string())?;
    assert_eq!(answer, ToolAnswer::Deny);
    Ok(())
}

#[test]
fn an_oversized_mcp_ask_is_denied() -> TestResult {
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
    let desk = McpSessions {
        roster: Arc::new(Mutex::new(Roster::pending(
            Vec::new(),
            false,
            None,
            tmp.path().to_path_buf(),
            Arc::new(|_, _, _, _| Decision::Deny),
            Arc::new(|_, _, _, _| mancer_protocol::QuestionAnswer::Cancel),
            None,
        ))),
        hub,
        lua,
        memory: Arc::new(InMemoryStore::default()),
        porque: None,
        jobs,
        turn_runtime: rt.handle().clone(),
        cancel: CancellationToken::new(),
    };
    let decision = rt.block_on(desk.ask_permission(PermissionAsk {
        title: "x".repeat(MAX_FRAME_BYTES + 1),
        kind: ToolKind::Execute,
        command: Some("reviews.open".to_string()),
        paths: Vec::new(),
        input: String::new(),
        allow_once_id: "allow".to_string(),
        allow_always_id: "allow_always".to_string(),
        deny_id: "deny".to_string(),
    }));
    assert_eq!(decision, Decision::Deny);
    Ok(())
}
