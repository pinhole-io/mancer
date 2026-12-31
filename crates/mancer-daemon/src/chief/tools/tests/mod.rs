use std::collections::BTreeMap;
use std::sync::Arc;

use mancer_lua::{InMemoryStore, Runtime};
use mancer_protocol::TurnSource;
use tokio_util::sync::CancellationToken;

use super::*;
use crate::Settings;
use crate::jobs::JobHost;
use crate::mcp::{BoxDeskFuture, SessionDesk};
use crate::services::{ServiceHost, open as open_services};
use crate::titles::Titles;

mod session_tests;

struct DummyDesk;

impl SessionDesk for DummyDesk {
    fn list_threads(&self) -> BoxDeskFuture<'_, Result<Value, String>> {
        Box::pin(async { Ok(json!([])) })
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

async fn test_context(dir: &Path) -> Result<ChiefToolContext, Box<dyn std::error::Error>> {
    test_context_in(dir, None).await
}

async fn test_context_in(
    dir: &Path,
    config_dir: Option<&Path>,
) -> Result<ChiefToolContext, Box<dyn std::error::Error>> {
    let lua = Arc::new(Runtime::open(
        config_dir.map(Path::to_path_buf),
        Arc::new(InMemoryStore::default()),
    )?);
    let hub = Arc::new(Hub::new(dir.to_path_buf(), Arc::new(Titles::open(None))));
    let settings = Settings::new(dir.to_path_buf(), dir.join("mancer.sock"))
        .with_config_dir(Some(dir.to_path_buf()));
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
    let research_feed = ResearchFeed::open(
        Arc::clone(&hub),
        TurnSource::Chief {
            thread_id: "main".to_owned(),
        },
    );
    Ok(ChiefToolContext {
        thread_id: "main".to_owned(),
        folder: dir.to_path_buf(),
        hub,
        lua,
        bots,
        jobs,
        services,
        sessions: Arc::new(DummyDesk),
        state: Arc::new(std::sync::Mutex::new(
            super::super::PersistedChiefState::default(),
        )),
        state_path: dir.join("chief-state.json"),
        research: ResearchSession::inert(),
        research_feed,
        porque: None,
    })
}

#[tokio::test]
async fn chief_tools_use_skip_policy_and_declare_required_schemas()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    let ctx = test_context(tmp.path()).await?;
    let registry = ToolRegistry::new();
    register_chief_tools(&registry, None, ctx).await?;

    let specs = registry.list_specs().await;
    let mut by_name: BTreeMap<String, ToolSpec> = specs
        .into_iter()
        .map(|spec| (spec.name.clone(), spec))
        .collect();

    assert_eq!(by_name.len(), CHIEF_TOOL_NAMES.len());
    for &name in CHIEF_TOOL_NAMES {
        assert!(by_name.contains_key(name), "missing chief tool {name}");
        let policy = registry.policy_for(name).await;
        assert_eq!(
            policy.on_error,
            OnToolError::Skip,
            "chief tool {name} must return errors to Chief via OnToolError::Skip"
        );
    }

    let expected_required: &[(&str, &[&str])] = &[
        ("bots_list", &[]),
        ("bots_status", &["bot_id"]),
        ("bots_create", &["bot_id", "name"]),
        ("bots_delegate", &["bot_id", "prompt"]),
        ("bots_wake", &["bot_id"]),
        ("bots_pause", &["bot_id"]),
        ("agents_list", &[]),
        ("sessions_list", &[]),
        ("sessions_read", &["thread_id"]),
        ("sessions_delegate", &["prompt"]),
        ("automations_list", &[]),
        ("automations_save", &["name", "when", "prompt"]),
        ("automations_pause", &[]),
        ("automations_resume", &[]),
        ("services_list", &[]),
        ("services_start", &["name", "run"]),
        ("services_stop", &["id"]),
        ("services_restart", &["id"]),
        ("reviews_list", &[]),
        ("reviews_diff", &["id"]),
        ("plans_read", &[]),
        ("plans_save", &["body"]),
        ("research", &["query"]),
        ("ideas_start", &[]),
        ("ideas_read", &[]),
        ("ideas_expand", &["idea_id"]),
        ("ideas_followups", &["idea_id"]),
        ("ideas_outcome", &["idea_id", "outcome"]),
        ("ideas_topics_list", &[]),
        ("ideas_topics_save", &["topic"]),
    ];

    let delegate = by_name
        .get("sessions_delegate")
        .ok_or("missing sessions_delegate")?;
    let voice = delegate.description.as_deref().unwrap_or("");
    assert!(
        voice.contains("as the user"),
        "sessions_delegate must tell the chief to write as the user"
    );
    let prompt_field = &delegate.parameters_schema["properties"]["prompt"]["description"];
    assert!(
        prompt_field
            .as_str()
            .unwrap_or("")
            .contains("written as the user"),
        "the delegate prompt field must tell the chief to write as the user"
    );

    for &(name, req) in expected_required {
        let spec = by_name.remove(name).ok_or("missing tool spec")?;
        let schema = &spec.parameters_schema;
        assert_eq!(schema["additionalProperties"], false, "{name}");
        let actual_req: Vec<&str> = schema["required"]
            .as_array()
            .ok_or("missing required array")?
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(actual_req, req, "required fields mismatch for {name}");

        let props = schema["properties"]
            .as_object()
            .ok_or("missing properties object")?;
        for (prop_name, prop_schema) in props {
            let desc = prop_schema["description"]
                .as_str()
                .unwrap_or_default()
                .trim();
            assert!(
                !desc.is_empty(),
                "property {name}.{prop_name} must have a non-empty description"
            );
        }
    }

    // Invoking bots_create without bot_id returns a descriptive error naming bot_id.
    let err = registry
        .invoke(
            "bots_create",
            json!({ "name": "hello-world", "vm_mode": "coding" }),
        )
        .await
        .err()
        .ok_or("expected missing bot_id error")?;
    assert!(err.to_string().contains("bot_id"));
    let _ = TurnSource::Chief {
        thread_id: "main".to_owned(),
    };

    let missing = registry
        .invoke("sessions_read", json!({}))
        .await
        .map_or_else(|error| error, |_| panic!("thread_id is required"));
    assert!(missing.to_string().contains("thread_id"));
    Ok(())
}

struct ReadingDesk {
    body: Value,
    seen: Mutex<(String, Option<String>)>,
}

impl SessionDesk for ReadingDesk {
    fn list_threads(&self) -> BoxDeskFuture<'_, Result<Value, String>> {
        Box::pin(async { Ok(json!({ "threads": [] })) })
    }

    fn open_thread(&self, _id: Option<String>) -> BoxDeskFuture<'_, Result<Value, String>> {
        Box::pin(async { Ok(json!({})) })
    }

    fn read_thread(
        &self,
        thread_id: String,
        agent: Option<String>,
    ) -> BoxDeskFuture<'_, Result<Value, String>> {
        *self
            .seen
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = (thread_id, agent);
        let body = self.body.clone();
        Box::pin(async move { Ok(body) })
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
        Box::pin(async { Decision::Allow })
    }
}

struct FlippingDesk {
    threads: Mutex<Value>,
}

impl SessionDesk for FlippingDesk {
    fn list_threads(&self) -> BoxDeskFuture<'_, Result<Value, String>> {
        let value = self
            .threads
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        Box::pin(async move { Ok(value) })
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
        Box::pin(async { Ok(json!({ "thread": "t1", "text": "ok" })) })
    }

    fn notify_review(&self, _id: &str) {}

    fn ask_permission(&self, _ask: mancer_acp::PermissionAsk) -> BoxDeskFuture<'_, Decision> {
        Box::pin(async { Decision::Allow })
    }
}

struct CountingDesk {
    prompts: Mutex<Vec<Value>>,
}

impl SessionDesk for CountingDesk {
    fn list_threads(&self) -> BoxDeskFuture<'_, Result<Value, String>> {
        Box::pin(async { Ok(json!({ "threads": [] })) })
    }

    fn open_thread(&self, _id: Option<String>) -> BoxDeskFuture<'_, Result<Value, String>> {
        Box::pin(async { Ok(json!({})) })
    }

    fn list_agents(&self) -> BoxDeskFuture<'_, Result<Value, String>> {
        Box::pin(async {
            Ok(json!({
                "agents": [
                    { "name": "cursor", "state": "running" },
                    { "name": "harn", "state": "failed" }
                ]
            }))
        })
    }

    fn prompt<'a>(
        &'a self,
        text: &'a str,
        fresh: bool,
        worktree: bool,
        thread_id: Option<&'a str>,
    ) -> BoxDeskFuture<'a, Result<Value, String>> {
        self.prompt_on(text, fresh, worktree, thread_id, None)
    }

    fn prompt_on<'a>(
        &'a self,
        text: &'a str,
        fresh: bool,
        worktree: bool,
        thread_id: Option<&'a str>,
        agent: Option<&'a str>,
    ) -> BoxDeskFuture<'a, Result<Value, String>> {
        let mut prompts = self.prompts.lock().unwrap_or_else(|p| p.into_inner());
        prompts.push(json!({
            "text": text,
            "fresh": fresh,
            "worktree": worktree,
            "thread_id": thread_id,
            "agent": agent,
        }));
        let id = format!("t{}", prompts.len());
        Box::pin(async move { Ok(json!({ "thread": id, "text": "ok" })) })
    }

    fn notify_review(&self, _id: &str) {}

    fn ask_permission(&self, _ask: mancer_acp::PermissionAsk) -> BoxDeskFuture<'_, Decision> {
        Box::pin(async { Decision::Allow })
    }
}

fn deny_fetch(dir: &Path) -> std::io::Result<()> {
    std::fs::write(
        dir.join("config.lua"),
        "mancer.permissions({ rules = { { kind = \"fetch\", decide = \"deny\" } } })\n",
    )
}

async fn research_message(dir: &Path, args: Value) -> Result<String, Box<dyn std::error::Error>> {
    deny_fetch(dir)?;
    let ctx = test_context_in(dir, Some(dir)).await?;
    let registry = ToolRegistry::new();
    register_chief_tools(&registry, None, ctx).await?;
    match registry.invoke("research", args).await {
        Ok(value) => Err(format!("research returned {value}").into()),
        Err(error) => Ok(error.to_string()),
    }
}
