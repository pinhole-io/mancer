//! End-to-end integration tests across `mancer-stub-agent`, `mancer-daemon`,
//! `mancer-protocol`, `kevin::testing::MockServer`, and `wiremock::MockServer`.

#[path = "../support/mod.rs"]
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

mod socket_tests;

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
