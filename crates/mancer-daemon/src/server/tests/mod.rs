use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::approvals::{
    ApprovalSpec, decide_permission, desk_owns_mcp, evaluate_approval_async, wait_for_decision,
};
use super::desk::{DeskCall, open_folder, shown_preview};
use super::hub::ConnId;
use super::hub::Hub;
use super::mcp_sessions::McpSessions;
use super::turn::{
    DYNAMIC_PROMPT_BYTES, choose_context, dynamic_context, kind_for, memory_preamble,
    permission_title, tool_decision,
};
use harn::runtime::{ToolAnswer, ToolAsk};
use mancer_acp::PermissionAsk;
use mancer_lua::{InMemoryStore, MemoryStore, Runtime};
use mancer_protocol::{
    AskMode, BotId, Decision, MAX_FRAME_BYTES, OpenTarget, RequestSource, SessionId, ToolKind,
    TurnSource,
};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::agents::Roster;
use crate::jobs::JobHost;
use crate::mcp::SessionDesk;

mod allow_tests;
mod ask_tests;
mod cancel_tests;
mod mcp_tests;
mod wait_human_tests;

type TestResult = Result<(), String>;

fn build_rt() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|err| err.to_string())
}

#[test]
fn an_empty_dynamic_prompt_is_not_primed() {
    assert!(dynamic_context("").is_none());
    assert!(dynamic_context("   \n").is_none());
}

#[test]
fn porque_context_is_a_reference_not_this_conversation() -> TestResult {
    let markdown = "\
### Retrieved memory and goals

**Retrieval degraded:** `none`

## Recent conversation

**User:** Whats this project?

**Assistant:** I can't see any project files.
";
    let primed = dynamic_context(markdown).ok_or_else(|| "missing primed".to_string())?;
    assert!(primed.contains("This block is a retrieved reference."));
    assert!(
        primed.contains("Do not assume the workspace, the files, or this thread from this block.")
    );
    assert!(!primed.contains("## Recent conversation"));
    assert!(primed.contains("## Stored turns (reference only)"));
    assert!(primed.contains("They are not the messages in this thread."));
    assert!(primed.contains("**User:** Whats this project?"));
    let prompt = format!("{primed}\n\nWhats this project?");
    assert_eq!(mancer_acp::strip_memory(&prompt), "Whats this project?");
    Ok(())
}

#[test]
fn a_dynamic_prompt_is_capped_and_wraps_the_typed_text() -> TestResult {
    let primed =
        dynamic_context(&"x".repeat(70_000)).ok_or_else(|| "missing prompt".to_string())?;
    assert!(primed.starts_with(mancer_acp::MEMORY_OPEN));
    assert!(primed.ends_with(mancer_acp::MEMORY_CLOSE));
    let body = primed
        .split_once("The text after this block is the user request.")
        .ok_or_else(|| "missing notice".to_string())?
        .1
        .trim_end_matches(mancer_acp::MEMORY_CLOSE)
        .trim();
    assert_eq!(body.len(), DYNAMIC_PROMPT_BYTES);
    assert!(primed.contains("This block is a retrieved reference."));
    let prompt = format!("{primed}\n\nWhats my name?\nline two");
    assert_eq!(
        mancer_acp::strip_memory(&prompt),
        "Whats my name?\nline two"
    );
    Ok(())
}

#[test]
fn an_empty_engine_primes_nothing() -> TestResult {
    let runtime = build_rt()?;
    let memory = InMemoryStore::default();
    let source = TurnSource::Agent {
        agent: "harn".to_string(),
        thread_id: "thread-a".to_string(),
    };
    let chosen = choose_context(
        &None,
        runtime.handle(),
        &memory,
        "window:1",
        &source,
        "hi",
        false,
    );
    assert!(chosen.is_none());
    assert_eq!(memory.recall("window:1", "hi"), "");
    let skipped = choose_context(
        &None,
        runtime.handle(),
        &memory,
        "window:1",
        &source,
        "hi",
        true,
    );
    assert!(skipped.is_none());
    Ok(())
}

#[test]
fn a_memory_preamble_round_trips_to_the_typed_text() {
    let block = memory_preamble("Nick");
    let prompt = format!("{block}\n\nWhats my name?\nline two");
    assert_eq!(
        mancer_acp::strip_memory(&prompt),
        "Whats my name?\nline two"
    );
    assert_eq!(shown_preview(&prompt), "Whats my name?\nline two");
    assert_eq!(shown_preview(""), "New thread");
}

#[test]
fn a_system_block_is_removed_from_the_preview() {
    let prompt = mancer_acp::wrap_system(
        "Desk rule.",
        &format!("{block}\n\nWhats my name?", block = memory_preamble("Nick")),
    );
    assert!(prompt.starts_with(mancer_acp::SYSTEM_OPEN));
    assert_eq!(shown_preview(&prompt), "Whats my name?");
    assert_eq!(
        mancer_acp::strip_system(&mancer_acp::wrap_system("Desk rule.", "typed")),
        "typed"
    );
}

#[test]
fn a_new_thread_uses_a_directory_and_rejects_the_root() -> TestResult {
    let project = std::env::temp_dir();
    let opened = open_folder(&project, None, None)?;
    assert!(opened.is_dir());
    let kept = open_folder(&project, Some("t1"), Some("/missing"))?;
    assert_eq!(kept, project);
    assert!(open_folder(&project, None, Some("/")).is_err());
    assert!(open_folder(&project, None, Some("/no/such/mancer-folder")).is_err());
    Ok(())
}

#[test]
fn a_delete_keeps_the_open_agent() {
    let open = DeskCall::Open {
        target: OpenTarget::Agent {
            agent: Some("claude-code".to_string()),
            thread_id: None,
        },
        folder: None,
        workspace: None,
    };
    let delete = DeskCall::Delete {
        target: TurnSource::Agent {
            agent: "harn".to_string(),
            thread_id: "h1".to_string(),
        },
    };
    assert!(open.sets_open_agent());
    assert!(!delete.sets_open_agent());
}

#[test]
fn an_older_open_does_not_replace_the_agent() {
    let hub = Hub::new(
        PathBuf::from("/tmp"),
        Arc::new(crate::titles::Titles::open(None)),
    );
    let first = hub.begin_open();
    let second = hub.begin_open();
    hub.finish_open(
        first,
        "harn".to_string(),
        "t1".to_string(),
        PathBuf::from("/tmp"),
    );
    assert!(hub.open_agent().is_empty());
    assert!(hub.open_thread().is_empty());
    hub.finish_open(
        second,
        "claude-code".to_string(),
        "t2".to_string(),
        PathBuf::from("/tmp"),
    );
    assert_eq!(hub.open_agent(), "claude-code");
    assert_eq!(hub.open_thread(), "t2");
    hub.finish_open(
        first,
        "harn".to_string(),
        "t1".to_string(),
        PathBuf::from("/tmp"),
    );
    assert_eq!(hub.open_agent(), "claude-code");
    assert_eq!(hub.open_thread(), "t2");
}

#[test]
fn silence_for_the_timeout_yields_deny() {
    let (tx, rx) = std::sync::mpsc::channel();
    let decision = wait_for_decision(&rx, Duration::from_millis(30), Decision::Deny);
    drop(tx);
    assert_eq!(decision, Decision::Deny);
}

#[test]
fn an_unknown_tool_name_asks() {
    assert!(kind_for("dispatch", None).is_none());
    assert_eq!(
        kind_for("read", Some("cargo test")),
        Some(ToolKind::Execute)
    );
    assert_eq!(kind_for("grep", None), Some(ToolKind::Read));
}

type DeskConn = (ConnId, SessionId, mpsc::Receiver<Arc<[u8]>>);

fn open_desk(rt: &tokio::runtime::Runtime, hub: &Hub) -> Result<DeskConn, String> {
    let (tx, mut rx) = mpsc::channel(16);
    let conn_id = hub.attach_conn(tx, CancellationToken::new());
    hub.start_session(conn_id, 1);
    let started = rt
        .block_on(rx.recv())
        .ok_or_else(|| "missing session".to_string())?;
    let started_json: serde_json::Value =
        serde_json::from_slice(&started).map_err(|error| error.to_string())?;
    let sid = SessionId::new(
        started_json["result"]["session_id"]
            .as_str()
            .unwrap_or("")
            .to_string(),
    )
    .map_err(|error| error.to_string())?;
    Ok((conn_id, sid, rx))
}

fn wait_for_permission(
    rt: &tokio::runtime::Runtime,
    rx: &mut mpsc::Receiver<Arc<[u8]>>,
) -> Result<String, String> {
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while std::time::Instant::now() < deadline {
        let received = rt
            .block_on(async { tokio::time::timeout(Duration::from_millis(200), rx.recv()).await });
        let Ok(frame) = received else {
            continue;
        };
        let frame = frame.ok_or_else(|| "the approval channel closed".to_string())?;
        let text = String::from_utf8_lossy(&frame).into_owned();
        if text.contains("permission_requested") {
            return Ok(text);
        }
    }
    Err("the approval card did not arrive".to_string())
}

fn release_ask<T>(
    hub: &Hub,
    conn_id: ConnId,
    sid: &SessionId,
    done: &std::sync::mpsc::Receiver<T>,
    message: String,
) -> String {
    if let Some(pending) = hub.list_approvals().approvals.into_iter().next() {
        hub.answer(conn_id, 2, sid, &pending.id, Decision::Deny);
        let _ = done.recv_timeout(Duration::from_secs(1));
    }
    message
}

fn agent_spec(title: &str) -> ApprovalSpec {
    ApprovalSpec {
        source: RequestSource::Agent {
            agent: "harn".to_string(),
            thread_id: "t1".to_string(),
        },
        kind: ToolKind::Execute,
        title: title.to_string(),
        command: None,
        path: None,
        project: Some("/tmp".to_string()),
        resource: None,
        input: String::new(),
        requires_human: false,
    }
}

fn kind_spec(kind: ToolKind, title: &str) -> ApprovalSpec {
    let mut spec = agent_spec(title);
    spec.kind = kind;
    spec
}

fn lua_runtime(body: &str) -> Result<(tempfile::TempDir, Arc<Runtime>), String> {
    let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
    std::fs::write(dir.path().join("config.lua"), body).map_err(|error| error.to_string())?;
    let runtime = Arc::new(
        Runtime::open(
            Some(dir.path().to_path_buf()),
            Arc::new(InMemoryStore::default()),
        )
        .map_err(|error| error.to_string())?,
    );
    Ok((dir, runtime))
}

fn mcp_desk(
    rt: &tokio::runtime::Runtime,
    tmp: &tempfile::TempDir,
    jobs: Arc<JobHost>,
) -> Result<McpSessions, String> {
    let lua = Arc::new(
        Runtime::open(None, Arc::new(InMemoryStore::default())).map_err(|err| err.to_string())?,
    );
    let hub = Arc::new(Hub::new(
        tmp.path().to_path_buf(),
        Arc::new(crate::titles::Titles::open(None)),
    ));
    Ok(McpSessions {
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
    })
}

fn ask(title: &str) -> PermissionAsk {
    PermissionAsk {
        title: title.to_string(),
        kind: ToolKind::Execute,
        command: None,
        paths: Vec::new(),
        input: String::new(),
        allow_once_id: "allow".to_string(),
        allow_always_id: "allow_always".to_string(),
        deny_id: "deny".to_string(),
    }
}
