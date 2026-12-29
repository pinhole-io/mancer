use super::*;

#[tokio::test]
async fn sessions_read_returns_one_thread_conversation() -> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    let body = json!({
        "agent": "harn",
        "thread_id": "t1",
        "title": "Whats this project?",
        "lines": [
            {"role": "user", "text": "Whats this project?"},
            {"role": "assistant", "text": "It is Mancer."}
        ]
    });
    let desk = Arc::new(ReadingDesk {
        body: body.clone(),
        seen: Mutex::new((String::new(), None)),
    });
    let mut ctx = test_context(tmp.path()).await?;
    ctx.sessions = Arc::clone(&desk) as Arc<dyn SessionDesk>;
    let registry = ToolRegistry::new();
    register_chief_tools(&registry, None, ctx).await?;
    let read = registry
        .invoke(
            "sessions_read",
            json!({ "thread_id": "t1", "agent": "harn" }),
        )
        .await?;
    assert_eq!(read, body);
    assert_eq!(
        desk.seen
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone(),
        ("t1".to_string(), Some("harn".to_string()))
    );
    Ok(())
}

#[tokio::test]
async fn unchanged_repeated_read_closes_tools_while_changes_and_other_reads_continue()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    let desk = Arc::new(FlippingDesk {
        threads: Mutex::new(json!({ "threads": [] })),
    });
    let mut ctx = test_context(tmp.path()).await?;
    ctx.sessions = Arc::clone(&desk) as Arc<dyn SessionDesk>;
    let registry = ToolRegistry::new();
    register_chief_tools(&registry, None, ctx).await?;

    // First read returns the raw payload.
    let first = registry.invoke("sessions_list", json!({})).await?;
    assert_eq!(first, json!({ "threads": [] }));
    assert!(first.get("close_tools").is_none());

    // A different read tool does not trigger the repeat guard.
    let bots = registry.invoke("bots_list", json!({})).await?;
    assert!(bots.get("close_tools").is_none());

    // Repeating the same read with an identical result closes tools for the next round.
    let repeat = registry.invoke("sessions_list", json!({})).await?;
    assert_eq!(repeat["repeated"], json!(true));
    assert_eq!(repeat["close_tools"], json!(true));
    assert_eq!(repeat["tool"], json!("sessions_list"));
    assert_eq!(repeat["result"], json!({ "threads": [] }));

    // If desk state changes, the next read returns the updated payload without closing tools.
    *desk.threads.lock().unwrap_or_else(|p| p.into_inner()) =
        json!({ "threads": [{ "thread_id": "t1" }] });
    let changed = registry.invoke("sessions_list", json!({})).await?;
    assert_eq!(changed, json!({ "threads": [{ "thread_id": "t1" }] }));
    assert!(changed.get("close_tools").is_none());
    Ok(())
}

#[test]
fn mutation_clears_read_loop_guard_snapshots() {
    let mut guard = ReadLoopGuard::default();
    assert!(!guard.note_read(
        ChiefToolKind::SessionsList,
        &json!({}),
        &json!({ "threads": [] })
    ));
    assert!(guard.note_read(
        ChiefToolKind::SessionsList,
        &json!({}),
        &json!({ "threads": [] })
    ));

    guard.clear();

    assert!(!guard.note_read(
        ChiefToolKind::SessionsList,
        &json!({}),
        &json!({ "threads": [] })
    ));
}

#[tokio::test]
async fn repeated_sessions_delegate_runs_once_and_a_different_prompt_runs_again()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    std::fs::write(
        tmp.path().join("config.lua"),
        "mancer.permissions({ preset = \"trusting\" })\n",
    )?;
    let desk = Arc::new(CountingDesk {
        prompts: Mutex::new(Vec::new()),
    });
    let mut ctx = test_context_in(tmp.path(), Some(tmp.path())).await?;
    ctx.sessions = Arc::clone(&desk) as Arc<dyn SessionDesk>;
    let registry = ToolRegistry::new();
    register_chief_tools(&registry, None, ctx).await?;

    let first = registry
        .invoke(
            "sessions_delegate",
            json!({ "prompt": "Hi What can I help you with?" }),
        )
        .await?;
    assert_eq!(first["thread"], json!("t1"));
    assert!(first.get("close_tools").is_none());

    let listed = registry.invoke("sessions_list", json!({})).await?;
    assert_eq!(listed, json!({ "threads": [] }));
    assert!(listed.get("close_tools").is_none());

    let repeat = registry
        .invoke(
            "sessions_delegate",
            json!({ "prompt": "Hi What can I help you with?" }),
        )
        .await?;
    assert_eq!(repeat["repeated"], json!(true));
    assert_eq!(repeat["close_tools"], json!(true));
    assert_eq!(repeat["tool"], json!("sessions_delegate"));
    assert_eq!(repeat["result"]["thread"], json!("t1"));

    let continued = registry
        .invoke(
            "sessions_delegate",
            json!({
                "prompt": "Hi What can I help you with?",
                "thread_id": "t1"
            }),
        )
        .await?;
    assert_eq!(continued["thread"], json!("t2"));
    assert!(continued.get("close_tools").is_none());

    let other = registry
        .invoke("sessions_delegate", json!({ "prompt": "A different task" }))
        .await?;
    assert_eq!(other["thread"], json!("t3"));
    assert!(other.get("close_tools").is_none());

    let prompts = desk.prompts.lock().unwrap_or_else(|p| p.into_inner());
    assert_eq!(prompts.len(), 3);
    assert_eq!(prompts[0]["fresh"], json!(true));
    assert_eq!(prompts[1]["fresh"], json!(false));
    assert_eq!(prompts[1]["thread_id"], json!("t1"));
    assert_eq!(prompts[2]["text"], json!("A different task"));
    assert_eq!(prompts[0]["agent"], Value::Null);
    Ok(())
}

#[tokio::test]
async fn sessions_delegate_opens_a_new_thread_on_a_named_harness()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    std::fs::write(
        tmp.path().join("config.lua"),
        "mancer.permissions({ preset = \"trusting\" })\n",
    )?;
    let desk = Arc::new(CountingDesk {
        prompts: Mutex::new(Vec::new()),
    });
    let mut ctx = test_context_in(tmp.path(), Some(tmp.path())).await?;
    ctx.sessions = Arc::clone(&desk) as Arc<dyn SessionDesk>;
    let registry = ToolRegistry::new();
    register_chief_tools(&registry, None, ctx).await?;

    let listed = registry.invoke("agents_list", json!({})).await?;
    assert_eq!(listed["agents"][0]["name"], json!("cursor"));
    assert_eq!(listed["agents"][0]["state"], json!("running"));

    let opened = registry
        .invoke(
            "sessions_delegate",
            json!({ "prompt": "Read the logs", "agent": "cursor" }),
        )
        .await?;
    assert_eq!(opened["thread"], json!("t1"));
    {
        let prompts = desk.prompts.lock().unwrap_or_else(|p| p.into_inner());
        assert_eq!(prompts.len(), 1);
        assert_eq!(prompts[0]["agent"], json!("cursor"));
        assert_eq!(prompts[0]["fresh"], json!(true));
    }

    let both = registry
        .invoke(
            "sessions_delegate",
            json!({ "prompt": "Read the logs", "agent": "cursor", "thread_id": "t1" }),
        )
        .await;
    let Err(error) = both else {
        return Err("agent and thread_id were both accepted".into());
    };
    assert!(
        error
            .to_string()
            .contains("agent applies only to a new thread")
    );

    let bad = registry
        .invoke(
            "sessions_delegate",
            json!({ "prompt": "Read the logs", "agent": "Chief" }),
        )
        .await;
    let Err(error) = bad else {
        return Err("an invalid harness name was accepted".into());
    };
    assert!(error.to_string().contains("invalid `agent`"));
    Ok(())
}

#[tokio::test]
async fn plans_save_replaces_the_chief_plan() -> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    let ctx = test_context(tmp.path()).await?;
    let registry = ToolRegistry::new();
    register_chief_tools(&registry, None, ctx).await?;

    let empty = registry
        .invoke("plans_save", json!({ "body": "   ", "steps": [] }))
        .await;
    let Err(error) = empty else {
        return Err("an empty plan was stored".into());
    };
    assert!(error.to_string().contains("plan is empty"));

    let saved = registry
        .invoke(
            "plans_save",
            json!({
                "title": "Ship the route",
                "body": "# Ship the route\n\nAdd the handler.",
                "steps": [
                    { "content": "Add the handler", "priority": "high", "status": "pending" },
                    { "content": "   " }
                ]
            }),
        )
        .await?;
    assert_eq!(saved["title"], json!("Ship the route"));
    assert_eq!(saved["steps"].as_array().map(Vec::len), Some(1));
    assert_eq!(saved["steps"][0]["status"], json!("pending"));

    let read = registry.invoke("plans_read", json!({})).await?;
    assert_eq!(read["body"], saved["body"]);
    assert_eq!(read["steps"], saved["steps"]);
    Ok(())
}

#[tokio::test]
async fn research_rejects_an_empty_query_before_approval() -> Result<(), Box<dyn std::error::Error>>
{
    let tmp = tempfile::tempdir()?;
    let message = research_message(tmp.path(), json!({ "query": "" })).await?;
    assert!(
        message.contains("invalid `query`"),
        "empty query should fail validation, got {message}"
    );
    assert!(
        !message.contains("permission required"),
        "empty query must fail before approval, got {message}"
    );
    Ok(())
}

#[tokio::test]
async fn research_rejects_an_unknown_level_before_approval()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    let message = research_message(
        tmp.path(),
        json!({ "query": "What is the Rust release cadence?", "level": "ultra" }),
    )
    .await?;
    assert!(
        message.contains("invalid `level`"),
        "an unknown level should fail validation, got {message}"
    );
    assert!(
        !message.contains("permission required"),
        "an unknown level must fail before approval, got {message}"
    );
    Ok(())
}

#[tokio::test]
async fn research_rejects_an_oversized_query_before_approval()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    let query = "a".repeat(8_001);
    let message = research_message(tmp.path(), json!({ "query": query })).await?;
    assert!(
        message.contains("query exceeds 8000 characters"),
        "oversized query should fail validation, got {message}"
    );
    assert!(
        !message.contains("permission required"),
        "oversized query must fail before approval, got {message}"
    );
    Ok(())
}

#[tokio::test]
async fn research_stops_when_fetch_is_denied() -> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    let message = research_message(
        tmp.path(),
        json!({ "query": "What is the Rust release cadence?" }),
    )
    .await?;
    assert!(
        message.contains("permission required"),
        "a denied fetch must stop research, got {message}"
    );
    assert!(
        !message.contains("OPENAI_API_KEY"),
        "a deny must not reach the graph, got {message}"
    );
    Ok(())
}

#[tokio::test]
async fn background_ideas_start_requires_saved_lua_rule() -> Result<(), Box<dyn std::error::Error>>
{
    let tmp = tempfile::tempdir()?;
    let mut ctx = test_context(tmp.path()).await?;
    ctx.thread_id = "job-42".to_string();
    let registry = ToolRegistry::new();
    register_chief_tools(&registry, None, ctx).await?;

    let Err(err) = registry
        .invoke("ideas_start", json!({ "background": true }))
        .await
    else {
        return Err("background ideas_start without saved rule must stop".into());
    };
    assert!(
        err.to_string().contains("saved approval rule"),
        "unexpected error: {err}"
    );

    let dir_with_rule = tempfile::tempdir()?;
    std::fs::write(
        dir_with_rule.path().join("config.lua"),
        "mancer.permissions({ preset = \"balanced\" })\nmancer.permissions.for_source(\"schedule\", {\n  rules = { { kind = \"execute\", command = \"^chief%.ideas%.start$\", decide = \"allow\" } },\n})\n",
    )?;
    let mut ctx_allowed = test_context_in(tmp.path(), Some(dir_with_rule.path())).await?;
    ctx_allowed.thread_id = "job-42".to_string();
    let registry_allowed = ToolRegistry::new();
    register_chief_tools(&registry_allowed, None, ctx_allowed).await?;

    let Err(err) = registry_allowed
        .invoke("ideas_start", json!({ "background": true }))
        .await
    else {
        return Err("porque is None so it reaches porque availability check".into());
    };
    assert!(
        err.to_string().contains("porque"),
        "saved rule should allow past approval gate into porque check, got: {err}"
    );
    Ok(())
}
