use super::*;

#[test]
fn a_session_request_carries_the_system_prompt_when_asked() -> Result<(), String> {
    let text = compose_system("Prefer small diffs.");
    assert!(text.contains("The desk is the Mancer window this chat is in."));
    assert!(text.contains("retrieved reference"));
    assert!(text.contains("`mancer_services`"));
    assert!(text.contains("`mancer_reviews`"));
    assert!(text.contains("These tools stay on the coordinating agent."));
    assert!(text.contains("A child does not have them."));
    assert!(text.contains(
        "Start, stop, restart, delete, status, and logs for a desk service use `mancer_services`."
    ));
    assert!(text.contains("The run command must listen on ${port}."));
    assert!(text.contains("Delete stops the service and removes the record."));
    assert!(text.contains("Prefer small diffs."));
    assert!(!compose_system("  ").contains("Prefer small diffs."));
    let Some(prompt) = system_prompt(Some(&text)) else {
        return Err("missing system prompt".to_string());
    };
    assert_eq!(
        prompt.mode,
        agent_client_protocol::v1::schema::SystemPromptMode::Append
    );
    let ContentBlock::Text(block) = &prompt.content[0] else {
        return Err("the block is not text".to_string());
    };
    assert!(block.text.contains("Prefer small diffs."));
    let created = new_session_request(std::path::Path::new("/work"), None, Some(&text));
    let loaded = load_session_request("thread", std::path::Path::new("/work"), None, Some(&text));
    assert!(created.system_prompt.is_some());
    assert!(loaded.system_prompt.is_some());
    assert!(system_prompt(None).is_none());
    assert!(system_prompt(Some("  ")).is_none());
    assert!(!offers_system_prompt(&AgentCapabilities::new()));
    let advertised =
        AgentCapabilities::new().session_capabilities(SessionCapabilities::new().system_prompt(
            agent_client_protocol::v1::schema::SessionSystemPromptCapabilities::new(),
        ));
    assert!(offers_system_prompt(&advertised));
    Ok(())
}

#[test]
fn a_method_not_found_stays_local() {
    assert!(unsupported_method(
        &agent_client_protocol::Error::method_not_found()
    ));
    assert!(!unsupported_method(
        &agent_client_protocol::Error::internal_error()
    ));
}

#[test]
fn permission_ask_retains_allow_once_and_allow_always_with_fallback() {
    let call = ToolCallUpdate::new(
        "call-1",
        ToolCallUpdateFields::new()
            .title("Run command")
            .raw_input(serde_json::json!({ "command": "cargo test" })),
    );
    let full = RequestPermissionRequest::new(
        "s-1",
        call.clone(),
        vec![
            PermissionOption::new("opt-once", "Allow once", PermissionOptionKind::AllowOnce),
            PermissionOption::new(
                "opt-always",
                "Allow always",
                PermissionOptionKind::AllowAlways,
            ),
            PermissionOption::new("opt-deny", "Deny", PermissionOptionKind::RejectOnce),
        ],
    );
    let ask = permission_ask(&full);
    assert_eq!(ask.allow_once_id, "opt-once");
    assert_eq!(ask.allow_always_id, "opt-always");
    assert_eq!(ask.deny_id, "opt-deny");
    assert_eq!(ask.command.as_deref(), Some("cargo test"));
    assert!(ask.input.contains("cargo test"));
    assert_eq!(ask.select_option(Decision::Allow), "opt-once");
    assert_eq!(ask.select_option(Decision::AllowAlways), "opt-always");
    assert_eq!(ask.select_option(Decision::Deny), "opt-deny");

    let once_only = RequestPermissionRequest::new(
        "s-1",
        call,
        vec![
            PermissionOption::new("opt-once", "Allow once", PermissionOptionKind::AllowOnce),
            PermissionOption::new("opt-deny", "Deny", PermissionOptionKind::RejectOnce),
        ],
    );
    let fallback_ask = permission_ask(&once_only);
    assert_eq!(fallback_ask.allow_once_id, "opt-once");
    assert!(fallback_ask.allow_always_id.is_empty());
    assert_eq!(
        fallback_ask.select_option(Decision::AllowAlways),
        "opt-once"
    );
    assert!(choice_question_ask(&full).is_none());
    assert!(choice_question_ask(&once_only).is_none());
}

#[test]
fn a_select_permission_becomes_a_choice_question() {
    let call = ToolCallUpdate::new(
        "call-2",
        ToolCallUpdateFields::new().title("Which plan action adds a task?"),
    );
    let request = RequestPermissionRequest::new(
        "s-1",
        call,
        vec![
            PermissionOption::new(
                "add_task",
                "Create a new task in the plan",
                PermissionOptionKind::AllowOnce,
            ),
            PermissionOption::new(
                "update",
                "Overwrite the whole plan",
                PermissionOptionKind::AllowOnce,
            ),
        ],
    );
    let Some(ask) = choice_question_ask(&request) else {
        panic!("choice question");
    };
    assert_eq!(ask.prompt, "Which plan action adds a task?");
    assert_eq!(ask.choices.len(), 2);
    assert_eq!(ask.choices[0].value, "add_task");
    assert_eq!(ask.choices[0].label, "Create a new task in the plan");
}

#[test]
fn a_text_question_keeps_the_prompt() {
    use agent_client_protocol::v1::schema::{
        ElicitationFormMode, ElicitationSchema, ElicitationSessionScope,
    };
    let request = CreateElicitationRequest::new(
        ElicitationFormMode::new(
            ElicitationSessionScope::new("s-1"),
            ElicitationSchema::new().string("answer", true),
        ),
        "What is your favorite color?",
    );
    let Some(ask) = question_ask(&request) else {
        panic!("text form");
    };
    assert_eq!(ask.prompt, "What is your favorite color?");

    let other = CreateElicitationRequest::new(
        ElicitationFormMode::new(
            ElicitationSessionScope::new("s-1"),
            ElicitationSchema::new().boolean("ok", true),
        ),
        "Continue?",
    );
    assert!(question_ask(&other).is_none());
}

#[tokio::test]
async fn cancel_turn_sends_cancel_notification_while_prompt_is_in_flight() -> Result<(), AcpError> {
    let prompt_started = Arc::new(Notify::new());
    let cancelled = Arc::new(Notify::new());
    let cancelled_session = Arc::new(Mutex::new(String::new()));

    let agent = Agent
        .v1()
        .on_receive_request(
            async |init: InitializeRequest, responder, _cx| {
                responder.respond(InitializeResponse::new(init.protocol_version))
            },
            on_receive_request!(),
        )
        .on_receive_request(
            async |_req: NewSessionRequest, responder, _cx| {
                responder.respond(NewSessionResponse::new("thread-live"))
            },
            on_receive_request!(),
        )
        .on_receive_notification(
            {
                let cancelled = Arc::clone(&cancelled);
                let cancelled_session = Arc::clone(&cancelled_session);
                async move |note: CancelNotification, _cx| {
                    *lock(&cancelled_session) = note.session_id.0.to_string();
                    cancelled.notify_waiters();
                    Ok(())
                }
            },
            on_receive_notification!(),
        )
        .on_receive_request(
            {
                let prompt_started = Arc::clone(&prompt_started);
                let cancelled = Arc::clone(&cancelled);
                async move |req: PromptRequest, responder, cx| {
                    let prompt_started = Arc::clone(&prompt_started);
                    let cancelled = Arc::clone(&cancelled);
                    let inner_cx = cx.clone();
                    cx.spawn(async move {
                        let ask = RequestPermissionRequest::new(
                            req.session_id.clone(),
                            ToolCallUpdate::new(
                                "tc-1",
                                ToolCallUpdateFields::new().title("Run check"),
                            ),
                            vec![
                                PermissionOption::new(
                                    "once",
                                    "Once",
                                    PermissionOptionKind::AllowOnce,
                                ),
                                PermissionOption::new(
                                    "always",
                                    "Always",
                                    PermissionOptionKind::AllowAlways,
                                ),
                                PermissionOption::new(
                                    "deny",
                                    "Deny",
                                    PermissionOptionKind::RejectOnce,
                                ),
                            ],
                        );
                        let perm = inner_cx.send_request(ask).block_task().await?;
                        if perm.outcome
                            != RequestPermissionOutcome::Selected(
                                agent_client_protocol::v1::schema::SelectedPermissionOutcome::new(
                                    "always",
                                ),
                            )
                        {
                            return Err(agent_client_protocol::Error::internal_error());
                        }
                        let waiter = cancelled.notified();
                        prompt_started.notify_waiters();
                        waiter.await;
                        responder.respond(PromptResponse::new(StopReason::Cancelled))
                    })
                }
            },
            on_receive_request!(),
        );

    let handle = AgentHandle::launch_transport(
        agent,
        PathBuf::from("/tmp"),
        None,
        String::new(),
        |_ask| Decision::AllowAlways,
        |_ask| QuestionAnswer::Cancel,
    )
    .await?;

    let started_waiter = prompt_started.notified();
    let prompt_handle = handle.clone();
    let prompt_task =
        tokio::spawn(async move { prompt_handle.prompt_async("hold open", |_u| {}).await });

    started_waiter.await;
    handle.cancel_turn(Some("thread-live")).await?;
    let out = prompt_task
        .await
        .map_err(|error| AcpError::Message(error.to_string()))??;
    assert!(out.assistant.is_empty());
    assert_eq!(lock(&cancelled_session).as_str(), "thread-live");
    Ok(())
}

#[test]
fn usage_update_maps_context_window_and_skips_zero_size() {
    let note = SessionNotification::new(
        "s",
        SessionUpdate::UsageUpdate(agent_client_protocol::v1::schema::UsageUpdate::new(
            68_000, 200_000,
        )),
    );
    let mapped = note_to_update(&note);
    assert_eq!(mapped, Some(crate::AgentUpdate::usage(68_000, 200_000)));
    assert_eq!(crate::UpdateKind::Usage.as_str(), "usage");

    let mut meta = serde_json::Map::new();
    meta.insert(
        "harn".to_string(),
        serde_json::json!({
            "promptTokens": 16_950,
            "cachedTokens": 15_104,
        }),
    );
    let cached = SessionNotification::new(
        "s",
        SessionUpdate::UsageUpdate(
            agent_client_protocol::v1::schema::UsageUpdate::new(16_950, 1_000_000).meta(meta),
        ),
    );
    assert_eq!(
        note_to_update(&cached),
        Some(crate::AgentUpdate::usage_with_cache(
            16_950,
            1_000_000,
            Some(16_950),
            Some(15_104),
        ))
    );

    let empty = SessionNotification::new(
        "s",
        SessionUpdate::UsageUpdate(agent_client_protocol::v1::schema::UsageUpdate::new(
            1_000, 0,
        )),
    );
    assert_eq!(note_to_update(&empty), None);
}
