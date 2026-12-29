use super::*;

#[test]
fn concurrent_turns_and_reconnect_safe_pending_approvals() -> Result<(), String> {
    let temp = TempDir::new("reconnect-approvals").map_err(|error| error.to_string())?;
    let stub = stub_agent()?;
    let config = format!(
        r#"
mancer.agent({{ name = "alpha", argv = {{ {stub:?} }} }})
mancer.agent({{ name = "beta", argv = {{ {stub:?} }} }})
mancer.permissions({{ preset = "strict", timeout = "30s", unanswered = "deny", fallback = "me" }})
"#
    );
    let config_dir = temp.path.join("config");
    write_file(&config_dir.join("config.lua"), &config).map_err(|e| e.to_string())?;
    let project = temp.path.join("project");
    fs::create_dir_all(&project).map_err(|e| e.to_string())?;
    let daemon = Daemon::spawn(
        Settings::new(project, temp.path.join("mancerd.sock")).with_config_dir(Some(config_dir)),
    )
    .map_err(|e| e.to_string())?;

    let client_1 = Client::connect(daemon.socket_path()).map_err(|error| error.to_string())?;
    let started_1 = client_1
        .session_start()
        .map_err(|error| error.to_string())?;
    let target_alpha = client_1
        .open_thread(
            &started_1.session_id,
            &OpenTarget::Agent {
                agent: Some("alpha".to_string()),
                thread_id: None,
            },
            None,
        )
        .map_err(|e| e.to_string())?
        .target;
    let target_beta = client_1
        .open_thread(
            &started_1.session_id,
            &OpenTarget::Agent {
                agent: Some("beta".to_string()),
                thread_id: None,
            },
            None,
        )
        .map_err(|e| e.to_string())?
        .target;

    // Launch TWO concurrent turns at once (`alpha` on `client_1`, `beta` on `client_b`), both pausing on strict approval!
    let sock_path = daemon.socket_path().to_path_buf();
    let alpha_for_t1 = target_alpha.clone();
    let sid_1 = started_1.session_id.clone();
    let handle_alpha = std::thread::spawn(move || {
        let _ = client_1.prompt(&sid_1, &alpha_for_t1, "alpha turn");
    });

    let client_b = Client::connect(&sock_path).map_err(|e| e.to_string())?;
    let started_b = client_b.session_start().map_err(|e| e.to_string())?;
    let beta_for_tb = target_beta.clone();
    let sid_b = started_b.session_id.clone();
    let handle_beta = std::thread::spawn(move || {
        let _ = client_b.prompt(&sid_b, &beta_for_tb, "beta turn");
    });

    // Connect a third reconnected client and wait until BOTH concurrent approvals appear in `approval/list`.
    let client_3 = Client::connect(&sock_path).map_err(|error| error.to_string())?;
    let started_3 = client_3
        .session_start()
        .map_err(|error| error.to_string())?;

    let wait_deadline = Instant::now() + Duration::from_secs(6);
    let mut pending = Vec::new();
    while Instant::now() < wait_deadline {
        pending = client_3
            .approvals(&started_3.session_id)
            .map_err(|error| error.to_string())?;
        if pending.len() == 2 {
            break;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    if pending.len() != 2 {
        return Err(format!("expected 2 concurrent approvals, got {pending:?}"));
    }

    // Both prompting clients can disconnect or finish; approvals stay alive until resolved!
    std::thread::sleep(Duration::from_millis(60));
    for req in &pending {
        client_3
            .decide(&started_3.session_id, &req.id, Decision::Allow)
            .map_err(|error| error.to_string())?;
    }

    let _ = handle_alpha.join();
    let _ = handle_beta.join();

    let mut reply_alpha = String::new();
    let mut reply_beta = String::new();
    let mut ended_alpha = false;
    let mut ended_beta = false;
    let finish_deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < finish_deadline && !(ended_alpha && ended_beta) {
        if let Some(ev) = client_3
            .wait_event(Duration::from_millis(100))
            .map_err(|e| e.to_string())?
        {
            match ev {
                ServerNotice::Assistant { source, text } if source == target_alpha => {
                    reply_alpha.push_str(&text);
                }
                ServerNotice::Assistant { source, text } if source == target_beta => {
                    reply_beta.push_str(&text);
                }
                ServerNotice::TurnEnded { source } if source == target_alpha => {
                    ended_alpha = true;
                }
                ServerNotice::TurnEnded { source } if source == target_beta => {
                    ended_beta = true;
                }
                _ => {}
            }
        }
    }
    assert_eq!(reply_alpha, "alpha turn");
    assert_eq!(reply_beta, "beta turn");
    assert!(
        client_3
            .approvals(&started_3.session_id)
            .map_err(|e| e.to_string())?
            .is_empty()
    );
    Ok(())
}

#[test]
fn review_toss_discards_unmerged_worktree_over_socket() -> Result<(), String> {
    let temp = TempDir::new("review-toss").map_err(|error| error.to_string())?;
    let repo = init_git_repo(&temp.path.join("repo"))?;

    let wt_dir = repo.join(".mancer").join("worktrees").join("unmerged01");
    if let Some(parent) = wt_dir.parent() {
        fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    let status = Command::new("git")
        .arg("-C")
        .arg(&repo)
        .args([
            "worktree",
            "add",
            "-b",
            "mancer/unmerged01",
            &wt_dir.display().to_string(),
            "HEAD",
        ])
        .status()
        .map_err(|err| err.to_string())?;
    assert!(status.success());

    fs::write(wt_dir.join("feature.txt"), "draft change\n").map_err(|err| err.to_string())?;
    for args in [
        &["add", "."][..],
        &["-c", "commit.gpgsign=false", "commit", "-q", "-m", "draft"][..],
    ] {
        let st = Command::new("git")
            .arg("-C")
            .arg(&wt_dir)
            .args(args)
            .status()
            .map_err(|err| err.to_string())?;
        assert!(st.success());
    }

    let config_dir = temp.path.join("config");
    write_file(
        &config_dir.join("config.lua"),
        "mancer.permissions({ preset = \"balanced\", fallback = \"me\" })\n",
    )
    .map_err(|e| e.to_string())?;
    let settings = Settings::new(repo.clone(), temp.path.join("mancerd.sock"))
        .with_agent(vec![stub_agent()?])
        .with_config_dir(Some(config_dir));
    let daemon = Daemon::spawn(settings).map_err(|e| e.to_string())?;

    let client = Client::connect(daemon.socket_path()).map_err(|e| e.to_string())?;
    let started = client.session_start().map_err(|e| e.to_string())?;
    let folder = repo.display().to_string();

    let listed = client
        .reviews(&started.session_id, &folder)
        .map_err(|e| e.to_string())?;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, "unmerged01");

    let diff = client
        .review_diff(&started.session_id, &folder, "unmerged01")
        .map_err(|e| e.to_string())?;
    assert!(diff.contains("draft change"), "{diff}");

    client
        .review_toss(&started.session_id, &folder, "unmerged01")
        .map_err(|e| e.to_string())?;

    let after = client
        .reviews(&started.session_id, &folder)
        .map_err(|e| e.to_string())?;
    assert!(after.is_empty());
    assert!(!wt_dir.exists());
    Ok(())
}

#[test]
fn end_to_end_bot_save_open_prompt_and_live_view_over_socket() -> Result<(), String> {
    let mock_rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|err| err.to_string())?;

    let (kevin_mock, openai_mock) = mock_rt.block_on(async {
        let kevin_mock = KevinMockServer::start().await;
        let openai_mock = WireMockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "object": "list",
                "data": [
                    { "id": "openai:gpt-6-luna" },
                    { "id": "anthropic:claude-opus-4-6" },
                    { "id": "openrouter:deepseek/deepseek-v4.1-flash" },
                    { "id": "openai:text-embedding-3-small" }
                ]
            })))
            .mount(&openai_mock)
            .await;

        Mock::given(method("POST"))
            .and(path("/v1/responses"))
            .respond_with(BotWriteResponder {
                calls: Arc::new(AtomicUsize::new(0)),
            })
            .mount(&openai_mock)
            .await;

        (kevin_mock, openai_mock)
    });

    let temp = TempDir::new("bot-e2e").map_err(|e| e.to_string())?;
    let settings = base_settings(
        &temp,
        "mancer.permissions({ preset = \"trusting\", fallback = \"me\" })\n",
        None,
    )?
    .with_kevin_client(kevin_mock.client())
    .with_model_base_url(openai_mock.uri())
    .with_model_api_key("sk-test-bot-e2e");

    let daemon = Daemon::spawn(settings).map_err(|e| e.to_string())?;
    let client = Client::connect(daemon.socket_path()).map_err(|e| e.to_string())?;
    let started = client.session_start().map_err(|e| e.to_string())?;

    let bot_id = BotId::new("scout-1").map_err(|e| e.to_string())?;
    let saved = client
        .bot_save(
            &started.session_id,
            &BotConfig {
                id: bot_id.clone(),
                name: "Scout One".to_string(),
                role_prompt: "Inspect and write files in /workspace.".to_string(),
                vm_mode: BotVmMode::Hybrid,
                model: "gpt-5.4-mini".to_string(),
                thinking: "none".to_string(),
                profile_id: None,
                credential_aliases: Vec::new(),
                project: Some(started.project.clone()),
            },
        )
        .map_err(|e| e.to_string())?;
    assert_eq!(saved.config.id, bot_id);
    assert_eq!(saved.config.name, "Scout One");

    let bots = client
        .bots(&started.session_id)
        .map_err(|e| e.to_string())?;
    assert_eq!(bots.len(), 1);
    assert_eq!(bots[0].config.id, bot_id);

    let opened = client
        .open_thread(
            &started.session_id,
            &OpenTarget::Bot {
                bot_id: bot_id.clone(),
                thread_id: None,
            },
            None,
        )
        .map_err(|e| e.to_string())?;
    let bot_target = opened.target.clone();
    assert_eq!(
        bot_target,
        TurnSource::Bot {
            bot_id: bot_id.clone(),
            thread_id: "main".to_string(),
        }
    );
    assert!(opened.models.contains(&"openai:gpt-6-luna".to_string()));
    assert!(
        opened
            .models
            .contains(&"anthropic:claude-opus-4-6".to_string())
    );
    assert!(
        !opened
            .models
            .contains(&"openai:text-embedding-3-small".to_string())
    );

    let chief_opened = client
        .open_thread(
            &started.session_id,
            &OpenTarget::Chief { thread_id: None },
            None,
        )
        .map_err(|e| e.to_string())?;
    assert!(
        chief_opened
            .models
            .contains(&"openai:gpt-6-luna".to_string())
    );
    assert!(
        chief_opened
            .models
            .contains(&"openrouter:deepseek/deepseek-v4.1-flash".to_string())
    );
    assert!(
        !chief_opened
            .models
            .contains(&"openai:text-embedding-3-small".to_string())
    );

    let events = run_prompt(
        &client,
        &started.session_id,
        &bot_target,
        "write hello.txt in /workspace",
        None,
    )?;
    assert_eq!(
        assistant_for(&events, &bot_target),
        "Wrote /workspace/hello.txt inside microVM."
    );
    assert!(events.iter().any(|ev| matches!(
        ev,
        ServerNotice::Tool { source, text, .. } if source == &bot_target && text == "vm_write"
    )));

    let reopened = client
        .open_thread(
            &started.session_id,
            &OpenTarget::Bot {
                bot_id: bot_id.clone(),
                thread_id: Some("main".to_string()),
            },
            None,
        )
        .map_err(|e| e.to_string())?;
    assert!(
        reopened
            .lines
            .iter()
            .any(|l| l.role == LineRole::User && l.text == "write hello.txt in /workspace")
    );
    assert!(reopened.lines.iter().any(|l| {
        l.role == LineRole::Assistant && l.text == "Wrote /workspace/hello.txt inside microVM."
    }));

    let live_view = client
        .bot_live_view(&started.session_id, &bot_id, true)
        .map_err(|e| e.to_string())?;
    assert!(live_view.interactive);
    assert!(!live_view.ws_url.is_empty());
    assert!(!live_view.view_url.is_empty());

    client
        .bot_release_takeover(&started.session_id, &bot_id)
        .map_err(|e| e.to_string())?;

    drop(daemon);
    drop(mock_rt);
    Ok(())
}
