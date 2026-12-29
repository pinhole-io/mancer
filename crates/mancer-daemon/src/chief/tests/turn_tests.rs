use super::*;

#[tokio::test]
async fn a_failed_turn_keeps_the_user_message() -> Result<(), Box<dyn std::error::Error>> {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [{ "id": "openai:gpt-6-luna" }]
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/responses"))
        .respond_with(ResponseTemplate::new(400).set_body_string("rejected"))
        .mount(&server)
        .await;

    let tmp = tempfile::tempdir()?;
    let lua = Arc::new(Runtime::open(None, Arc::new(InMemoryStore::default()))?);
    let hub = Arc::new(Hub::new(
        tmp.path().to_path_buf(),
        Arc::new(Titles::open(None)),
    ));
    let mut settings = Settings::new(tmp.path().to_path_buf(), tmp.path().join("mancer.sock"))
        .with_config_dir(Some(tmp.path().to_path_buf()));
    settings.model_base_url = Some(server.uri());
    settings.model_api_key = Some("test-key".to_string());

    let bots = BotHost::open(
        &settings,
        Arc::clone(&lua),
        Arc::clone(&hub),
        None,
        CancellationToken::new(),
    )
    .await?;
    let jobs = Arc::new(JobHost::open(&lua, None)?);
    let supervisor = open_services(&lua, true)?;
    let services = ServiceHost::new(supervisor, None);
    let chief = ChiefHost::open(
        &settings,
        ChiefDeps {
            hub,
            lua,
            bots,
            jobs,
            services,
            sessions: Arc::new(EmptyDesk),
            porque: None,
        },
    )?;

    let prompt = "Do a deep search on arxiv";
    let err = chief
        .run_prompt("main", prompt, None, false, None, CancellationToken::new())
        .await
        .map_or_else(|error| error, |_| panic!("the model call must fail"));
    let opened = chief.open_thread(None, None);
    assert_eq!(opened.lines.len(), 2);
    assert_eq!(opened.lines[0].text, prompt);
    assert_eq!(opened.lines[1].text, err);

    let saved = std::fs::read_to_string(tmp.path().join("chief/state.json"))?;
    assert!(saved.contains(prompt));
    assert!(saved.contains(&err));
    Ok(())
}

#[tokio::test]
async fn resume_user_saves_cut_transcript_before_the_model_call()
-> Result<(), Box<dyn std::error::Error>> {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [{ "id": "openai:gpt-6-luna" }]
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/responses"))
        .respond_with(ResponseTemplate::new(400).set_body_string("rejected"))
        .mount(&server)
        .await;

    let tmp = tempfile::tempdir()?;
    let lua = Arc::new(Runtime::open(None, Arc::new(InMemoryStore::default()))?);
    let hub = Arc::new(Hub::new(
        tmp.path().to_path_buf(),
        Arc::new(Titles::open(None)),
    ));
    let mut settings = Settings::new(tmp.path().to_path_buf(), tmp.path().join("mancer.sock"))
        .with_config_dir(Some(tmp.path().to_path_buf()));
    settings.model_base_url = Some(server.uri());
    settings.model_api_key = Some("test-key".to_string());
    let bots = BotHost::open(
        &settings,
        Arc::clone(&lua),
        Arc::clone(&hub),
        None,
        CancellationToken::new(),
    )
    .await?;
    let jobs = Arc::new(JobHost::open(&lua, None)?);
    let supervisor = open_services(&lua, true)?;
    let services = ServiceHost::new(supervisor, None);
    let chief = ChiefHost::open(
        &settings,
        ChiefDeps {
            hub,
            lua,
            bots,
            jobs,
            services,
            sessions: Arc::new(EmptyDesk),
            porque: None,
        },
    )?;

    assert!(
        chief
            .run_prompt(
                "main",
                "first ask",
                None,
                false,
                None,
                CancellationToken::new(),
            )
            .await
            .is_err(),
        "turn 0 fails"
    );
    assert!(
        chief
            .run_prompt(
                "main",
                "try again",
                None,
                false,
                None,
                CancellationToken::new(),
            )
            .await
            .is_err(),
        "turn 1 fails"
    );
    assert_eq!(chief.open_thread(None, None).lines.len(), 4);

    assert!(
        chief
            .run_prompt(
                "main",
                "first ask",
                None,
                false,
                Some(0),
                CancellationToken::new(),
            )
            .await
            .is_err(),
        "retry also fails at model"
    );

    let opened = chief.open_thread(None, None);
    assert_eq!(opened.lines.len(), 2);
    assert_eq!(opened.lines[0].text, "first ask");

    let saved = std::fs::read_to_string(tmp.path().join("chief/state.json"))?;
    assert!(!saved.contains("try again"));
    Ok(())
}

#[test]
fn chief_state_persists_used_tokens_and_resets_on_clear() -> Result<(), Box<dyn std::error::Error>>
{
    let tmp = tempfile::tempdir()?;
    let state_path = tmp.path().join("state.json");
    let mut entry = super::super::new_chief_thread("main".to_string(), None);
    entry.used_tokens = 14_250;
    entry.prompt_tokens = Some(14_250);
    entry.cached_tokens = Some(12_000);
    let mut state = super::super::PersistedChiefState {
        model: "openai:gpt-6-luna".to_string(),
        thinking: "none".to_string(),
        threads: std::collections::BTreeMap::new(),
    };
    state.threads.insert("main".to_string(), entry);
    super::super::save_state(&state_path, &state);

    let loaded = super::super::load_state(&state_path);
    assert_eq!(
        loaded.threads.get("main").map(|t| t.used_tokens),
        Some(14_250)
    );
    assert_eq!(
        loaded.threads.get("main").and_then(|t| t.cached_tokens),
        Some(12_000)
    );
    let usage = super::super::context_usage(&loaded.model, 14_250);
    assert!(usage.is_some_and(|u| u.used == 14_250 && u.size > 14_250));

    let mut truncated = loaded
        .threads
        .get("main")
        .cloned()
        .ok_or("missing main thread")?;
    super::super::truncate_chief_entry_before_user(&mut truncated, 0);
    assert_eq!(truncated.used_tokens, 0);
    assert_eq!(truncated.cached_tokens, None);
    Ok(())
}

#[tokio::test]
async fn cache_eval_consecutive_chief_turns_reuse_the_prefix()
-> Result<(), Box<dyn std::error::Error>> {
    use jig::cache_eval::{CaptureServer, Reply, check_turns};

    let server = CaptureServer::start(|_, call| {
        let start = call.current_user_index().unwrap_or(0);
        if call.has_tools() && !call.history[start..].iter().any(|s| s.tool_result) {
            Reply::tool("sessions_list", json!({}))
        } else {
            Reply::text("The desk has no threads.")
        }
    })
    .await?;
    let tmp = tempfile::tempdir()?;
    let chief = cache_eval_chief(tmp.path(), Some(server.url())).await?;
    let mut turns = Vec::new();
    for text in ["List the threads.", "List them again.", "Check once more."] {
        let reply = chief
            .run_prompt("main", text, None, false, None, CancellationToken::new())
            .await?;
        assert_eq!(reply, "The desk has no threads.");
        turns.push(server.take());
    }
    check_turns("mancer chief", &turns, 6)?;
    assert!(chief_called(&chief, "sessions_list"));
    assert!(!turns[2][0].earlier_history().is_empty());
    Ok(())
}

#[tokio::test]
#[ignore = "calls live providers"]
async fn cache_eval_live_chief_turns() -> Result<(), Box<dyn std::error::Error>> {
    use jig::cache_eval::{RECALL_FACT, UsageLog, check_context_followed, check_recall};

    let tmp = tempfile::tempdir()?;
    let chief = cache_eval_chief(tmp.path(), None).await?;
    let provider = superglue::providers::parse_model_ref(coven::DEFAULT_MODEL).provider;
    if !crate::models::provider_credentials(&chief.settings).has_key(provider) {
        return Err(format!("set {}", provider.env_var_for_key()).into());
    }
    let log = UsageLog::attach_live(&chief.completer);
    let prompts = [
        format!("Remember this dock code: {RECALL_FACT}. Reply briefly."),
        "What dock code did I give you? Include that code in a short reply.".to_string(),
        "Call the sessions_list tool and tell me what it returns.".to_string(),
        "Say goodbye.".to_string(),
    ];
    for (index, prompt) in prompts.iter().enumerate() {
        log.label(format!("turn {}", index + 1));
        let reply = chief
            .run_prompt("main", prompt, None, false, None, CancellationToken::new())
            .await?;
        if index == 1 {
            check_recall(&reply)?;
        }
        if index == 2 {
            assert!(chief_called(&chief, "sessions_list"), "{reply}");
        }
        check_context_followed(&reply)?;
    }
    log.finish("mancer chief")?;
    Ok(())
}
