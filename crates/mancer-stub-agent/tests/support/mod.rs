//! Shared fixtures and helpers for `mancer-stub-agent` end-to-end integration tests.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use mancer_daemon::{Daemon, Settings};
use mancer_protocol::{
    Client, Decision, OpenTarget, ProtocolError, ServerNotice, SessionId, TurnSource,
};
use serde_json::{Value, json};

pub struct TempDir {
    pub path: PathBuf,
}

impl TempDir {
    pub fn new(label: &str) -> Result<Self, ProtocolError> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let path =
            std::env::temp_dir().join(format!("mancer-{label}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&path).map_err(|source| ProtocolError::Io {
            path: path.clone(),
            source,
        })?;
        Ok(Self { path })
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

pub fn write_file(path: &Path, text: &str) -> Result<(), ProtocolError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|source| ProtocolError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    fs::write(path, text).map_err(|source| ProtocolError::Io {
        path: path.to_path_buf(),
        source,
    })
}

pub fn stub_agent() -> Result<String, String> {
    if let Ok(path) = std::env::var("CARGO_BIN_EXE_mancer_stub_agent") {
        return Ok(path);
    }
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let debug_dir = exe
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| "the test executable has no target directory".to_string())?;
    let path = debug_dir.join("mancer-stub-agent");
    if path.is_file() {
        Ok(path.display().to_string())
    } else {
        Err(format!("the stub agent is not at {}", path.display()))
    }
}

pub fn base_settings(
    temp: &TempDir,
    config: &str,
    middleware: Option<&str>,
) -> Result<Settings, String> {
    let config_dir = temp.path.join("config");
    write_file(&config_dir.join("config.lua"), config).map_err(|error| error.to_string())?;
    if let Some(middleware) = middleware {
        write_file(&config_dir.join("middleware/memory.lua"), middleware)
            .map_err(|error| error.to_string())?;
    }
    let project = temp.path.join("project");
    fs::create_dir_all(&project).map_err(|error| error.to_string())?;
    Ok(Settings::new(project, temp.path.join("mancerd.sock"))
        .with_agent(vec![stub_agent()?])
        .with_config_dir(Some(config_dir)))
}

pub fn spawn(temp: &TempDir, config: &str, middleware: Option<&str>) -> Result<Daemon, String> {
    let settings = base_settings(temp, config, middleware)?;
    Daemon::spawn(settings).map_err(|error| error.to_string())
}

pub fn open_default_agent(client: &Client, session: &SessionId) -> Result<TurnSource, String> {
    let opened = client
        .open_thread(
            session,
            &OpenTarget::Agent {
                agent: None,
                thread_id: None,
            },
            None,
        )
        .map_err(|error| error.to_string())?;
    Ok(opened.target)
}

pub fn run_prompt(
    client: &Client,
    session: &SessionId,
    target: &TurnSource,
    text: &str,
    auto: Option<Decision>,
) -> Result<Vec<ServerNotice>, String> {
    std::thread::scope(|scope| {
        let waiter = scope.spawn(|| collect(client, session, target, auto));
        let prompt_result = client.prompt(session, target, text);
        let events = waiter
            .join()
            .map_err(|_| "the event thread stopped".to_string())?
            .map_err(|error| error.to_string())?;
        if let Err(error) = prompt_result {
            return Err(format!("{error}; events {events:?}"));
        }
        Ok(events)
    })
}

fn collect(
    client: &Client,
    session: &SessionId,
    target: &TurnSource,
    auto: Option<Decision>,
) -> Result<Vec<ServerNotice>, ProtocolError> {
    let mut events = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        let Some(event) = client.wait_event(Duration::from_millis(200))? else {
            continue;
        };
        if let (Some(decision), ServerNotice::PermissionRequested { request }) = (auto, &event)
            && request.source.as_turn_source().as_ref() == Some(target)
        {
            client.decide(session, &request.id, decision)?;
        }
        let ended = matches!(&event, ServerNotice::TurnEnded { source } if source == target);
        events.push(event);
        if ended {
            return Ok(events);
        }
    }
    Err(ProtocolError::Message(format!(
        "timed out waiting for the turn: {events:?}"
    )))
}

pub fn assistant_for(events: &[ServerNotice], target: &TurnSource) -> String {
    let mut text = String::new();
    for event in events {
        if let ServerNotice::Assistant {
            source,
            text: chunk,
        } = event
            && source == target
        {
            text.push_str(chunk);
        }
    }
    text
}

pub fn init_git_repo(root: &Path) -> Result<PathBuf, String> {
    fs::create_dir_all(root).map_err(|err| err.to_string())?;
    let git = |args: &[&str]| -> Result<(), String> {
        let status = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .status()
            .map_err(|err| err.to_string())?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("git failed: {args:?}"))
        }
    };
    git(&["init", "-q", "-b", "main"])?;
    git(&["config", "user.email", "test@example.com"])?;
    git(&["config", "user.name", "test"])?;
    fs::write(root.join("README.md"), "base\n").map_err(|err| err.to_string())?;
    git(&["add", "."])?;
    git(&["-c", "commit.gpgsign=false", "commit", "-q", "-m", "base"])?;
    fs::canonicalize(root).map_err(|err| err.to_string())
}

pub fn sse_tool_call(call_id: &str, name: &str, args: &Value) -> String {
    let args_str = serde_json::to_string(args).unwrap_or_default();
    let chunk_start = json!({
        "id": "chatcmpl-bot",
        "choices": [{
            "index": 0,
            "delta": {
                "tool_calls": [{
                    "index": 0,
                    "id": call_id,
                    "type": "function",
                    "function": { "name": name, "arguments": "" }
                }]
            },
            "finish_reason": null
        }]
    });
    let chunk_finish = json!({
        "id": "chatcmpl-bot",
        "choices": [{
            "index": 0,
            "delta": {
                "tool_calls": [{
                    "index": 0,
                    "function": { "arguments": args_str }
                }]
            },
            "finish_reason": "tool_calls"
        }],
        "usage": { "prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15 }
    });
    format!("data: {chunk_start}\n\ndata: {chunk_finish}\n\ndata: [DONE]\n\n")
}

pub fn sse_text_reply(text: &str) -> String {
    let chunk_delta = json!({
        "id": "chatcmpl-bot",
        "choices": [{
            "index": 0,
            "delta": { "role": "assistant", "content": text },
            "finish_reason": null
        }]
    });
    let chunk_stop = json!({
        "id": "chatcmpl-bot",
        "choices": [{
            "index": 0,
            "delta": {},
            "finish_reason": "stop"
        }],
        "usage": { "prompt_tokens": 12, "completion_tokens": 6, "total_tokens": 18 }
    });
    format!("data: {chunk_delta}\n\ndata: {chunk_stop}\n\ndata: [DONE]\n\n")
}
