use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use mancer_lua::{InMemoryStore, Runtime};
use mancer_protocol::Decision;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

use super::{ChiefDeps, ChiefHost, resolve_chief_thread_id};
use crate::Settings;
use crate::bots::BotHost;
use crate::jobs::JobHost;
use crate::mcp::{BoxDeskFuture, SessionDesk};
use crate::server::Hub;
use crate::services::{ServiceHost, open as open_services};
use crate::titles::Titles;

mod turn_tests;

#[test]
fn a_replaced_chief_prompt_starts_empty() {
    assert_eq!(super::CHIEF_BLANK_SPEC.prompt, "");
}

#[test]
fn chief_uses_single_main_chat_unless_opening_job_run() {
    assert_eq!(resolve_chief_thread_id(None), "main");
    assert_eq!(resolve_chief_thread_id(Some("")), "main");
    assert_eq!(resolve_chief_thread_id(Some("ct1")), "main");
    assert_eq!(resolve_chief_thread_id(Some("main")), "main");
    assert_eq!(resolve_chief_thread_id(Some("job-42")), "job-42");
}

struct EmptyDesk;

impl SessionDesk for EmptyDesk {
    fn list_threads(&self) -> BoxDeskFuture<'_, Result<Value, String>> {
        Box::pin(async { Ok(json!({ "threads": [] })) })
    }

    fn open_thread(&self, _id: Option<String>) -> BoxDeskFuture<'_, Result<Value, String>> {
        Box::pin(async { Ok(json!({})) })
    }

    fn prompt<'a>(
        &'a self,
        _text: &'a str,
        _fresh: bool,
        _worktree: bool,
        _thread_id: Option<&'a str>,
    ) -> BoxDeskFuture<'a, Result<Value, String>> {
        Box::pin(async { Ok(json!({})) })
    }

    fn notify_review(&self, _id: &str) {}

    fn ask_permission(&self, _ask: mancer_acp::PermissionAsk) -> BoxDeskFuture<'_, Decision> {
        Box::pin(async { Decision::Deny })
    }
}

struct LoopingSessionsResponder {
    calls: Arc<AtomicUsize>,
}

impl Respond for LoopingSessionsResponder {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let round = self.calls.fetch_add(1, Ordering::SeqCst);
        let body: Value = request.body_json().unwrap_or(Value::Null);
        let has_tools = body.get("tools").is_some();

        let sse = if has_tools {
            let call_id = format!("call_repeat_{round}");
            let events = [
                json!({"type":"response.created","response":{"id": format!("resp_{round}")}}),
                json!({
                    "type":"response.function_call_arguments.done",
                    "call_id": call_id,
                    "name":"sessions_list",
                    "arguments":"{}"
                }),
                json!({
                    "type":"response.completed",
                    "response":{
                        "id": format!("resp_{round}"),
                        "usage":{"input_tokens":5,"output_tokens":2,"total_tokens":7},
                        "output":[{
                            "type":"function_call",
                            "call_id": call_id,
                            "name":"sessions_list",
                            "arguments":"{}"
                        }]
                    }
                }),
            ];
            events
                .into_iter()
                .map(|event| format!("data: {event}\n\n"))
                .collect::<String>()
        } else {
            let events = [
                json!({"type":"response.created","response":{"id": format!("resp_{round}")}}),
                json!({"type":"response.output_text.delta","delta":"Hey! What can I help you with?"}),
                json!({
                    "type":"response.completed",
                    "response":{
                        "id": format!("resp_{round}"),
                        "usage":{"input_tokens":3,"output_tokens":8,"total_tokens":11},
                        "output":[{
                            "type":"message",
                            "role":"assistant",
                            "content":[{"type":"output_text","text":"Hey! What can I help you with?"}]
                        }]
                    }
                }),
            ];
            events
                .into_iter()
                .map(|event| format!("data: {event}\n\n"))
                .collect::<String>()
        };

        ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(sse)
    }
}

#[tokio::test]
async fn repeated_sessions_list_closes_tools_and_stops_loop()
-> Result<(), Box<dyn std::error::Error>> {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [{ "id": "openai:gpt-6-luna" }]
        })))
        .mount(&server)
        .await;

    let calls = Arc::new(AtomicUsize::new(0));
    Mock::given(method("POST"))
        .and(path("/v1/responses"))
        .respond_with(LoopingSessionsResponder {
            calls: Arc::clone(&calls),
        })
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

    let reply = chief
        .run_prompt("main", "Hey", None, false, None, CancellationToken::new())
        .await?;

    assert_eq!(reply, "Hey! What can I help you with?");
    assert_eq!(
        calls.load(Ordering::SeqCst),
        3,
        "round 1 gets empty list, round 2 triggers close_tools, round 3 answers with no tools"
    );
    Ok(())
}

#[tokio::test]
async fn open_thread_uses_saved_model_without_fetching_catalog()
-> Result<(), Box<dyn std::error::Error>> {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [{ "id": "openai:gpt-6-luna" }]
        })))
        .expect(0)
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

    let opened = chief.open_thread(None, None);
    assert!(!opened.model.is_empty());
    assert_eq!(opened.models, vec![opened.model.clone()]);
    Ok(())
}

#[tokio::test]
async fn saved_chief_chat_returns_after_reopen_and_clear_stays_empty()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    let chief_dir = tmp.path().join("chief");
    std::fs::create_dir_all(&chief_dir)?;
    std::fs::write(
        chief_dir.join("state.json"),
        r#"{
  "model": "",
  "thinking": "",
  "threads": [{
    "id": "main",
    "title": "Chief",
    "updated_at": "2026-12-02T18:38:33Z",
    "folder": "/work",
    "lines": [
      {"role": "user", "text": "hi"},
      {"role": "assistant", "text": "Hi! How can I help?"}
    ],
    "transcript": [
      {"role": "user", "content": "hi"},
      {"role": "assistant", "content": "Hi! How can I help?"}
    ]
  }]
}"#,
    )?;
    let lua = Arc::new(Runtime::open(None, Arc::new(InMemoryStore::default()))?);
    let hub = Arc::new(Hub::new(
        tmp.path().to_path_buf(),
        Arc::new(Titles::open(None)),
    ));
    let settings = Settings::new(tmp.path().to_path_buf(), tmp.path().join("mancer.sock"))
        .with_config_dir(Some(tmp.path().to_path_buf()));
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
            hub: Arc::clone(&hub),
            lua: Arc::clone(&lua),
            bots: Arc::clone(&bots),
            jobs: Arc::clone(&jobs),
            services,
            sessions: Arc::new(EmptyDesk),
            porque: None,
        },
    )?;
    let rows = chief.thread_rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].title, "Chief");
    let opened = chief.open_thread(None, None);
    assert_eq!(opened.lines.len(), 2);
    assert_eq!(opened.lines[0].text, "hi");
    let cleared = chief.clear_thread("main");
    assert!(cleared.lines.is_empty());

    let supervisor = open_services(&lua, true)?;
    let services = ServiceHost::new(supervisor, None);
    let again = ChiefHost::open(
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
    let opened = again.open_thread(None, None);
    assert!(opened.lines.is_empty());
    assert_eq!(again.thread_rows().len(), 1);
    Ok(())
}

async fn cache_eval_chief(
    dir: &std::path::Path,
    base_url: Option<&str>,
) -> Result<Arc<ChiefHost>, Box<dyn std::error::Error>> {
    let lua = Arc::new(Runtime::open(None, Arc::new(InMemoryStore::default()))?);
    let hub = Arc::new(Hub::new(dir.to_path_buf(), Arc::new(Titles::open(None))));
    let mut settings = Settings::new(dir.to_path_buf(), dir.join("mancer.sock"))
        .with_config_dir(Some(dir.to_path_buf()));
    if let Some(url) = base_url {
        settings.model_base_url = Some(url.to_string());
        settings.model_api_key = Some("test-key".to_string());
    }
    let bots = BotHost::open(
        &settings,
        Arc::clone(&lua),
        Arc::clone(&hub),
        None,
        CancellationToken::new(),
    )
    .await?;
    let jobs = Arc::new(JobHost::open(&lua, None)?);
    let services = ServiceHost::new(open_services(&lua, true)?, None);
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
    chief.state.lock().unwrap_or_else(|p| p.into_inner()).model = coven::DEFAULT_MODEL.to_string();
    Ok(chief)
}

fn chief_called(chief: &ChiefHost, tool: &str) -> bool {
    let state = chief.state.lock().unwrap_or_else(|p| p.into_inner());
    state.threads.get("main").is_some_and(|entry| {
        entry
            .transcript
            .iter()
            .flat_map(|message| message.tool_calls.iter().flatten())
            .any(|call| call.function.name == tool)
    })
}
