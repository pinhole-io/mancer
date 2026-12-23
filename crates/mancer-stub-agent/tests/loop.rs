//! End-to-end integration tests across `mancer-stub-agent`, `mancer-daemon`,
//! `mancer-protocol`, `kevin::testing::MockServer`, and `wiremock::MockServer`.

mod support;

use std::fs;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use kevin::testing::MockServer as KevinMockServer;
use mancer_daemon::{Daemon, Settings};
use mancer_protocol::{
    BotConfig, BotId, BotVmMode, Client, Decision, LineRole, MemoryMarker, OpenTarget,
    ProtocolError, ServerNotice, TurnSource,
};
use serde_json::json;
use support::{
    TempDir, assistant_for, base_settings, init_git_repo, open_default_agent, run_prompt, spawn,
    sse_text_reply, sse_tool_call, stub_agent, write_file,
};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer as WireMockServer, Request, Respond, ResponseTemplate};

#[test]
fn allow_and_a_second_start_on_same_connection_is_rejected() -> Result<(), String> {
    let temp = TempDir::new("allow").map_err(|error| error.to_string())?;
    let daemon = spawn(
        &temp,
        "mancer.permissions({ preset = \"balanced\", timeout = \"2s\", unanswered = \"deny\", fallback = \"me\" })\n",
        None,
    )?;
    let client = Client::connect(daemon.socket_path()).map_err(|error| error.to_string())?;
    let started = client.session_start().map_err(|error| error.to_string())?;
    assert!(!started.project.is_empty());

    match client.session_start() {
        Err(ProtocolError::Message(message)) if message.contains("already open") => {}
        Ok(_) => return Err("a second start on the same connection succeeded".to_string()),
        Err(error) => return Err(error.to_string()),
    }

    let target = open_default_agent(&client, &started.session_id)?;
    let events = run_prompt(
        &client,
        &started.session_id,
        &target,
        "run the command",
        Some(Decision::AllowAlways),
    )?;
    if assistant_for(&events, &target) != "run the command" {
        return Err(format!(
            "assistant text was {:?}",
            assistant_for(&events, &target)
        ));
    }
    Ok(())
}

#[test]
fn a_stub_agent_has_no_thread_list_before_open() -> Result<(), String> {
    let temp = TempDir::new("threads").map_err(|error| error.to_string())?;
    let daemon = spawn(
        &temp,
        "mancer.permissions({ preset = \"balanced\", fallback = \"me\" })\n",
        None,
    )?;
    let client = Client::connect(daemon.socket_path()).map_err(|error| error.to_string())?;
    let started = client.session_start().map_err(|error| error.to_string())?;
    match client.threads(&started.session_id) {
        Ok(rows) if rows.is_empty() => Ok(()),
        Ok(rows) => Err(format!("the stub returned {rows:?}")),
        Err(error) => Err(error.to_string()),
    }
}

#[test]
fn a_rule_denies_echo_without_asking() -> Result<(), String> {
    let temp = TempDir::new("deny").map_err(|error| error.to_string())?;
    let daemon = spawn(
        &temp,
        r#"
mancer.permissions({
  rules = {
    { kind = "execute", command = "echo hello", decide = "deny" },
  },
  fallback = "me",
})
"#,
        None,
    )?;
    let client = Client::connect(daemon.socket_path()).map_err(|error| error.to_string())?;
    let started = client.session_start().map_err(|error| error.to_string())?;
    let target = open_default_agent(&client, &started.session_id)?;
    let events = run_prompt(&client, &started.session_id, &target, "hello", None)?;
    if events
        .iter()
        .any(|event| matches!(event, ServerNotice::PermissionRequested { .. }))
    {
        return Err("the deny rule asked the client".to_string());
    }
    if assistant_for(&events, &target) != "hello was denied." {
        return Err(format!(
            "assistant text was {:?}",
            assistant_for(&events, &target)
        ));
    }
    Ok(())
}

#[test]
fn a_later_prompt_keeps_the_typed_text() -> Result<(), String> {
    let temp = TempDir::new("memory").map_err(|error| error.to_string())?;
    let daemon = spawn(
        &temp,
        "mancer.permissions({ preset = \"balanced\", timeout = \"2s\", unanswered = \"deny\", fallback = \"me\" })\n",
        Some(
            r#"
return mancer.middleware({
  name = "memory",
  fail = "open",
  on_prompt = function(ctx, prompt)
    if ctx.agent.meta.nativeMemory then
      return prompt
    end
    local recalled = mancer.memory.recall(ctx.session, prompt.text)
    return prompt:prepend_context(recalled)
  end,
  on_turn_end = function(ctx, transcript)
    if ctx.agent.meta.nativeMemory then
      return
    end
    mancer.memory.ingest(ctx.session, transcript)
  end,
})
"#,
        ),
    )?;
    let client = Client::connect(daemon.socket_path()).map_err(|error| error.to_string())?;
    let started = client.session_start().map_err(|error| error.to_string())?;
    let target = open_default_agent(&client, &started.session_id)?;
    let first = run_prompt(
        &client,
        &started.session_id,
        &target,
        "remember the invoice export",
        Some(Decision::Allow),
    )?;
    if !first.iter().any(|event| {
        matches!(
            event,
            ServerNotice::Memory {
                marker: MemoryMarker::Saved,
                ..
            }
        )
    }) {
        return Err(format!("the first turn did not save memory: {first:?}"));
    }
    let second = run_prompt(
        &client,
        &started.session_id,
        &target,
        "what is the invoice export",
        Some(Decision::Allow),
    )?;
    if second.iter().any(|event| {
        matches!(
            event,
            ServerNotice::Memory {
                marker: MemoryMarker::Injected,
                ..
            }
        )
    }) {
        return Err(format!("the second turn injected stored lines: {second:?}"));
    }
    Ok(())
}

#[test]
fn multi_client_sessions_overlap_ids_unicast_replies_and_broadcast_events() -> Result<(), String> {
    let temp = TempDir::new("multi-client").map_err(|error| error.to_string())?;
    let daemon = spawn(
        &temp,
        "mancer.permissions({ preset = \"balanced\", timeout = \"5s\", unanswered = \"deny\", fallback = \"me\" })\n",
        None,
    )?;

    let client_a = Client::connect(daemon.socket_path()).map_err(|error| error.to_string())?;
    let client_b = Client::connect(daemon.socket_path()).map_err(|error| error.to_string())?;

    let started_a = client_a
        .session_start()
        .map_err(|error| error.to_string())?;
    let started_b = client_b
        .session_start()
        .map_err(|error| error.to_string())?;
    assert_ne!(started_a.session_id, started_b.session_id);

    if client_b.threads(&started_a.session_id).is_ok() {
        return Err("client_b used client_a's session_id".to_string());
    }

    let target_a = open_default_agent(&client_a, &started_a.session_id)?;
    let events_a = run_prompt(
        &client_a,
        &started_a.session_id,
        &target_a,
        "broadcast ping",
        Some(Decision::Allow),
    )?;
    assert_eq!(assistant_for(&events_a, &target_a), "broadcast ping");

    let mut saw_assistant = false;
    let mut saw_resolved = false;
    let mut saw_ended = false;
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && !(saw_assistant && saw_resolved && saw_ended) {
        if let Some(ev) = client_b
            .wait_event(Duration::from_millis(100))
            .map_err(|e| e.to_string())?
        {
            match ev {
                ServerNotice::Assistant { source, text }
                    if source == target_a && text == "broadcast ping" =>
                {
                    saw_assistant = true;
                }
                ServerNotice::ApprovalResolved {
                    decision: Decision::Allow,
                    ..
                } => {
                    saw_resolved = true;
                }
                ServerNotice::TurnEnded { source } if source == target_a => {
                    saw_ended = true;
                }
                _ => {}
            }
        }
    }
    if !(saw_assistant && saw_resolved && saw_ended) {
        return Err(format!(
            "client_b missed broadcast notices: assistant={saw_assistant}, resolved={saw_resolved}, ended={saw_ended}"
        ));
    }
    Ok(())
}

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

struct BotWriteResponder {
    calls: Arc<AtomicUsize>,
}

impl Respond for BotWriteResponder {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let body: serde_json::Value = request.body_json().unwrap_or(serde_json::Value::Null);
        let instruction = body
            .pointer("/input/0/content")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let text = if body.get("tools").is_none() {
            let payload = if instruction.starts_with("Return one JSON spec.") {
                json!({
                    "goal": "Write hello.txt in /workspace",
                    "done": "The file exists with the requested content"
                })
            } else if instruction.starts_with("Return one JSON plan.") {
                json!({
                    "tasks": [{
                        "id": "write",
                        "requirements": ["goal"],
                        "verification": "file written",
                        "resources": [],
                        "depends_on": [],
                        "parallel": false
                    }]
                })
            } else {
                json!({
                    "proposed": "light",
                    "facts": {
                        "code_change": false,
                        "side_effect": false,
                        "irreversible": false,
                        "multi_requirement": false,
                        "multi_system": false
                    },
                    "intent": {
                        "goal": true,
                        "constraints": true,
                        "done": true,
                        "out_of_scope": true
                    },
                    "clarify_blocked": false,
                    "unfamiliar": false,
                    "explore_requested": false,
                    "clarify_stalled": false,
                    "spec_approved": true,
                    "plan_approved": true,
                    "user_accepted": true
                })
            };
            sse_text_reply(&payload.to_string())
        } else {
            let round = self.calls.fetch_add(1, Ordering::SeqCst);
            if round == 0 {
                sse_tool_call(
                    "call-1",
                    "vm_write",
                    &json!({
                        "path": "/workspace/hello.txt",
                        "content": "hello from coven bot\n"
                    }),
                )
            } else {
                sse_text_reply("Wrote /workspace/hello.txt inside microVM.")
            }
        };
        ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(text)
    }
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
