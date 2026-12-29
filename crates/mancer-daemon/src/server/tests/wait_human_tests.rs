use super::*;

#[test]
fn dropping_an_unbounded_wait_clears_the_card() -> TestResult {
    let rt = build_rt()?;
    let hub = Arc::new(Hub::new(
        PathBuf::from("/tmp"),
        Arc::new(crate::titles::Titles::open(None)),
    ));
    let (_conn_id, _sid, mut rx) = open_desk(&rt, &hub)?;
    let ask_hub = Arc::clone(&hub);
    let pending = rt.spawn(async move {
        ask_hub
            .request_approval_unbounded(agent_spec("shell"))
            .await
    });
    let _ = wait_for_permission(&rt, &mut rx)?;
    assert_eq!(hub.list_approvals().approvals.len(), 1);
    pending.abort();
    let joined = rt.block_on(pending);
    if joined.is_ok() {
        return Err("the wait finished instead of dropping".to_string());
    }
    if !hub.list_approvals().approvals.is_empty() {
        return Err("the card stayed after the wait dropped".to_string());
    }
    let frame = rt
        .block_on(async { tokio::time::timeout(Duration::from_secs(1), rx.recv()).await })
        .map_err(|_| "the card did not clear".to_string())?
        .ok_or_else(|| "the approval channel closed".to_string())?;
    let text = String::from_utf8_lossy(&frame);
    if !text.contains("approval_resolved") || !text.contains("deny") {
        return Err(format!("the clear frame was {text}"));
    }
    Ok(())
}

#[test]
fn a_human_lock_still_asks_when_everything_is_allowed() -> TestResult {
    let rt = build_rt()?;
    let (_dir, runtime) =
        lua_runtime("mancer.permissions({ preset = \"trusting\", fallback = \"me\" })\n")?;
    let hub = Arc::new(Hub::new(
        PathBuf::from("/tmp"),
        Arc::new(crate::titles::Titles::open(None)),
    ));
    hub.set_ask_mode(AskMode::AllowAll);
    let (conn_id, sid, mut rx) = open_desk(&rt, &hub)?;
    let mut spec = kind_spec(ToolKind::Execute, "Inject credential");
    spec.requires_human = true;
    spec.resource = Some("credential://github".to_string());
    let ask_hub = Arc::clone(&hub);
    let ask_lua = Arc::clone(&runtime);
    let pending = rt.spawn(async move {
        evaluate_approval_async(&ask_lua, &ask_hub, std::path::Path::new("/tmp"), spec).await
    });
    let _ = wait_for_permission(&rt, &mut rx)?;
    let req_id = hub.list_approvals().approvals[0].id.clone();
    hub.answer(conn_id, 2, &sid, &req_id, Decision::Deny);
    let decision = rt
        .block_on(async { tokio::time::timeout(Duration::from_secs(1), pending).await })
        .map_err(|_| "the human lock did not return".to_string())?
        .map_err(|error| error.to_string())?;
    assert_eq!(decision, Decision::Deny);
    Ok(())
}

#[test]
fn requires_human_never_auto_allows_or_persists_allow_always() -> TestResult {
    let rt = build_rt()?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir =
        std::env::temp_dir().join(format!("mancer-human-gate-{}-{stamp}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
    std::fs::write(
        dir.join("config.lua"),
        "mancer.permissions({ preset = \"trusting\", fallback = \"me\" })\n",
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

    let (tx, mut rx) = mpsc::channel(64);
    let conn_id = hub.attach_conn(tx, CancellationToken::new());
    hub.start_session(conn_id, 1);
    let started_frame = rt
        .block_on(rx.recv())
        .ok_or_else(|| "missing SessionStarted".to_string())?;
    let started_json: serde_json::Value =
        serde_json::from_slice(&started_frame).map_err(|e| e.to_string())?;
    let sid = SessionId::new(
        started_json["result"]["session_id"]
            .as_str()
            .unwrap_or("")
            .to_string(),
    )
    .map_err(|e| e.to_string())?;

    let bot_id = BotId::new("sec-bot").map_err(|e| e.to_string())?;
    let eval_hub = Arc::clone(&hub);
    let eval_lua = Arc::clone(&runtime);
    let decision_task = rt.spawn(async move {
        evaluate_approval_async(
            &eval_lua,
            &eval_hub,
            std::path::Path::new("/tmp"),
            ApprovalSpec {
                source: RequestSource::Bot {
                    bot_id,
                    thread_id: "main".to_string(),
                },
                kind: ToolKind::Execute,
                title: "Inject credential".to_string(),
                command: None,
                path: None,
                project: Some("/tmp".to_string()),
                resource: Some("credential://github".to_string()),
                input: "{}".to_string(),
                requires_human: true,
            },
        )
        .await
    });

    // Wait until `PermissionRequested` arrives despite `preset = "trusting"`!
    let perm_frame = rt
        .block_on(rx.recv())
        .ok_or_else(|| "missing PermissionRequested".to_string())?;
    let perm_text = String::from_utf8_lossy(&perm_frame);
    assert!(perm_text.contains("permission_requested"), "{perm_text}");
    let listed = hub.list_approvals();
    assert_eq!(listed.approvals.len(), 1);
    let req_id = listed.approvals[0].id.clone();

    // Answer with `AllowAlways` and verify it downgrades to `Decision::Allow`!
    hub.answer(conn_id, 2, &sid, &req_id, Decision::AllowAlways);
    let resolved = rt.block_on(decision_task).map_err(|e| e.to_string())?;
    assert_eq!(resolved, Decision::Allow);

    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn a_text_question_waits_until_the_user_answers() -> TestResult {
    let rt = build_rt()?;
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let hub = Arc::new(Hub::new(
        tmp.path().to_path_buf(),
        Arc::new(crate::titles::Titles::open(None)),
    ));
    let (conn_id, sid, mut rx) = open_desk(&rt, &hub)?;
    let ask_hub = Arc::clone(&hub);
    let pending = rt.spawn(async move {
        ask_hub
            .request_question_async(
                RequestSource::Agent {
                    agent: "harn".to_string(),
                    thread_id: "t1".to_string(),
                },
                mancer_acp::QuestionAsk {
                    prompt: "What is your favorite color?".to_string(),
                    choices: Vec::new(),
                },
            )
            .await
    });
    let frame = rt
        .block_on(async { tokio::time::timeout(Duration::from_secs(2), rx.recv()).await })
        .map_err(|_| "the question card did not arrive".to_string())?
        .ok_or_else(|| "the question channel closed".to_string())?;
    let text = String::from_utf8_lossy(&frame);
    if !text.contains("question_requested") {
        return Err(format!("expected a question card, got {text}"));
    }
    let listed = hub.list_questions();
    if listed.questions.len() != 1 {
        return Err(format!("queued {} questions", listed.questions.len()));
    }
    let req_id = listed.questions[0].id.clone();
    hub.answer_question(
        conn_id,
        2,
        &sid,
        &req_id,
        mancer_protocol::QuestionAnswer::Text("blue".to_string()),
    );
    let answer = rt
        .block_on(async { tokio::time::timeout(Duration::from_secs(1), pending).await })
        .map_err(|_| "the question did not return".to_string())?
        .map_err(|error| error.to_string())?;
    assert_eq!(
        answer,
        mancer_protocol::QuestionAnswer::Text("blue".to_string())
    );
    assert!(hub.list_questions().questions.is_empty());
    Ok(())
}

#[test]
fn a_choice_question_waits_until_the_user_picks() -> TestResult {
    let rt = build_rt()?;
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let hub = Arc::new(Hub::new(
        tmp.path().to_path_buf(),
        Arc::new(crate::titles::Titles::open(None)),
    ));
    hub.set_ask_mode(AskMode::AllowAll);
    let (conn_id, sid, mut rx) = open_desk(&rt, &hub)?;
    let ask_hub = Arc::clone(&hub);
    let pending = rt.spawn(async move {
        ask_hub
            .request_question_async(
                RequestSource::Agent {
                    agent: "harn".to_string(),
                    thread_id: "t1".to_string(),
                },
                mancer_acp::QuestionAsk {
                    prompt: "Which plan action adds a task?".to_string(),
                    choices: vec![
                        mancer_protocol::QuestionChoice {
                            value: "add_task".to_string(),
                            label: "Create a new task in the plan".to_string(),
                        },
                        mancer_protocol::QuestionChoice {
                            value: "update".to_string(),
                            label: "Overwrite the whole plan".to_string(),
                        },
                    ],
                },
            )
            .await
    });
    let frame = rt
        .block_on(async { tokio::time::timeout(Duration::from_secs(2), rx.recv()).await })
        .map_err(|_| "the choice card did not arrive".to_string())?
        .ok_or_else(|| "the question channel closed".to_string())?;
    let text = String::from_utf8_lossy(&frame);
    if !text.contains("question_requested") || !text.contains("add_task") {
        return Err(format!("expected a choice card, got {text}"));
    }
    let listed = hub.list_questions();
    if listed.questions.len() != 1 {
        return Err(format!("queued {} questions", listed.questions.len()));
    }
    let req_id = listed.questions[0].id.clone();
    hub.answer_question(
        conn_id,
        2,
        &sid,
        &req_id,
        mancer_protocol::QuestionAnswer::Text("nope".to_string()),
    );
    if hub.list_questions().questions.len() != 1 {
        return Err("an unknown choice closed the card".to_string());
    }
    hub.answer_question(
        conn_id,
        3,
        &sid,
        &req_id,
        mancer_protocol::QuestionAnswer::Text("update".to_string()),
    );
    let answer = rt
        .block_on(async { tokio::time::timeout(Duration::from_secs(1), pending).await })
        .map_err(|_| "the choice did not return".to_string())?
        .map_err(|error| error.to_string())?;
    assert_eq!(
        answer,
        mancer_protocol::QuestionAnswer::Text("update".to_string())
    );
    assert!(hub.list_questions().questions.is_empty());
    Ok(())
}
