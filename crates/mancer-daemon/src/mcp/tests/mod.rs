use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mancer_acp::PermissionAsk;
use mancer_lua::InMemoryStore;
use mancer_protocol::{Decision, ToolKind};
use mancer_services::Supervisor;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::{
    BoxDeskFuture, McpParts, SessionDesk, TOOLS, automation_action, require_allow, review_action,
    schema, service_action, session_action, start,
};
use crate::jobs::JobHost;
use crate::services::ServiceHost;

mod service_tests;
mod thread_tests;
mod tool_tests;

type TestResult = Result<(), String>;

fn service_start_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|poison| poison.into_inner())
}

fn build_rt() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|err| err.to_string())
}

fn start_body(reply: &str) -> Result<Value, String> {
    let value: Value = serde_json::from_str(reply).map_err(|err| err.to_string())?;
    let text = value
        .pointer("/result/content/0/text")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("start reply had no text: {reply}"))?;
    serde_json::from_str(text).map_err(|err| err.to_string())
}

fn call_start(
    path: &std::path::Path,
    folder: &std::path::Path,
    run: &std::path::Path,
) -> Result<String, String> {
    let mut stream = UnixStream::connect(path).map_err(|err| err.to_string())?;
    stream
        .set_read_timeout(Some(Duration::from_secs(12)))
        .map_err(|err| err.to_string())?;
    write_line(&mut stream, &format!("MANCER-FOLDER {}", folder.display()))?;
    write_line(
        &mut stream,
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{"experimental":null,"extensions":null,"roots":null,"sampling":null,"elicitation":null,"tasks":null},"clientInfo":{"name":"test","version":"0","title":null,"description":null,"icons":null,"websiteUrl":null}}}"#,
    )?;
    let _init = read_line(&stream)?;
    write_line(
        &mut stream,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
    )?;
    let call = format!(
        r#"{{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{{"name":"services","arguments":{{"action":"start","name":"folder-job","project":".","run":"{}"}},"task":null}}}}"#,
        run.display()
    );
    write_line(&mut stream, &call)?;
    read_line(&stream)
}

fn call_service(
    path: &std::path::Path,
    folder: &std::path::Path,
    arguments: &str,
) -> Result<String, String> {
    let mut stream = UnixStream::connect(path).map_err(|err| err.to_string())?;
    stream
        .set_read_timeout(Some(Duration::from_secs(12)))
        .map_err(|err| err.to_string())?;
    write_line(&mut stream, &format!("MANCER-FOLDER {}", folder.display()))?;
    write_line(
        &mut stream,
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{"experimental":null,"extensions":null,"roots":null,"sampling":null,"elicitation":null,"tasks":null},"clientInfo":{"name":"test","version":"0","title":null,"description":null,"icons":null,"websiteUrl":null}}}"#,
    )?;
    let _init = read_line(&stream)?;
    write_line(
        &mut stream,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
    )?;
    let call = format!(
        r#"{{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{{"name":"services","arguments":{arguments},"task":null}}}}"#
    );
    write_line(&mut stream, &call)?;
    read_line(&stream)
}

struct LuaDir {
    runtime: mancer_lua::Runtime,
    dir: PathBuf,
}

fn lua_with(config: &str, name: &str) -> Result<LuaDir, String> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "mancer-mcp-lua-{name}-{}-{stamp}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
    std::fs::write(dir.join("config.lua"), config).map_err(|err| err.to_string())?;
    let runtime = mancer_lua::Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()))
        .map_err(|err| err.to_string())?;
    Ok(LuaDir { runtime, dir })
}

struct Prompt {
    asks: AtomicUsize,
    allow: AtomicBool,
    shown: Mutex<String>,
}

impl Prompt {
    fn deny() -> Self {
        Self {
            asks: AtomicUsize::new(0),
            allow: AtomicBool::new(false),
            shown: Mutex::new(String::new()),
        }
    }
}

impl SessionDesk for Prompt {
    fn list_threads(&self) -> BoxDeskFuture<'_, Result<Value, String>> {
        Box::pin(async { Ok(serde_json::json!({})) })
    }

    fn open_thread(&self, _id: Option<String>) -> BoxDeskFuture<'_, Result<Value, String>> {
        Box::pin(async { Ok(serde_json::json!({})) })
    }

    fn prompt<'a>(
        &'a self,
        _text: &'a str,
        _fresh: bool,
        _worktree: bool,
        _thread_id: Option<&'a str>,
    ) -> BoxDeskFuture<'a, Result<Value, String>> {
        Box::pin(async { Ok(serde_json::json!({})) })
    }

    fn notify_review(&self, _id: &str) {}

    fn ask_permission(&self, ask: PermissionAsk) -> BoxDeskFuture<'_, Decision> {
        self.asks.fetch_add(1, Ordering::SeqCst);
        *self.shown.lock().unwrap_or_else(|p| p.into_inner()) =
            ask.command.clone().unwrap_or_default();
        assert_eq!(ask.allow_once_id, "allow");
        assert_eq!(ask.deny_id, "deny");
        let allow = self.allow.load(Ordering::SeqCst);
        Box::pin(async move {
            if allow {
                Decision::Allow
            } else {
                Decision::Deny
            }
        })
    }
}

struct Gate {
    entered: AtomicUsize,
    release: AtomicBool,
}

impl SessionDesk for Gate {
    fn list_threads(&self) -> BoxDeskFuture<'_, Result<Value, String>> {
        Box::pin(async move {
            self.entered.fetch_add(1, Ordering::SeqCst);
            let start = Instant::now();
            while !self.release.load(Ordering::SeqCst) {
                if start.elapsed() > Duration::from_secs(3) {
                    return Err("the other client did not arrive".to_string());
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            Ok(serde_json::json!({ "ok": true }))
        })
    }

    fn open_thread(&self, _id: Option<String>) -> BoxDeskFuture<'_, Result<Value, String>> {
        Box::pin(async { Err("unused".to_string()) })
    }

    fn prompt<'a>(
        &'a self,
        _text: &'a str,
        _fresh: bool,
        _worktree: bool,
        _thread_id: Option<&'a str>,
    ) -> BoxDeskFuture<'a, Result<Value, String>> {
        Box::pin(async { Err("unused".to_string()) })
    }

    fn notify_review(&self, _id: &str) {}

    fn ask_permission(&self, _ask: PermissionAsk) -> BoxDeskFuture<'_, Decision> {
        Box::pin(async { Decision::Deny })
    }
}

struct Recall {
    worktree: AtomicBool,
    fresh: AtomicBool,
    thread_id: Mutex<String>,
    review: Mutex<String>,
}

impl SessionDesk for Recall {
    fn list_threads(&self) -> BoxDeskFuture<'_, Result<Value, String>> {
        Box::pin(async { Ok(serde_json::json!({})) })
    }

    fn open_thread(&self, _id: Option<String>) -> BoxDeskFuture<'_, Result<Value, String>> {
        Box::pin(async { Ok(serde_json::json!({})) })
    }

    fn prompt<'a>(
        &'a self,
        _text: &'a str,
        fresh: bool,
        worktree: bool,
        thread_id: Option<&'a str>,
    ) -> BoxDeskFuture<'a, Result<Value, String>> {
        self.fresh.store(fresh, Ordering::SeqCst);
        self.worktree.store(worktree, Ordering::SeqCst);
        *self.thread_id.lock().unwrap_or_else(|p| p.into_inner()) =
            thread_id.unwrap_or_default().to_string();
        Box::pin(async { Ok(serde_json::json!({ "ok": true })) })
    }

    fn notify_review(&self, id: &str) {
        *self.review.lock().unwrap_or_else(|p| p.into_inner()) = id.to_string();
    }

    fn ask_permission(&self, _ask: PermissionAsk) -> BoxDeskFuture<'_, Decision> {
        Box::pin(async { Decision::Deny })
    }
}

fn allowed_parts(
    name: &str,
    rt: &tokio::runtime::Runtime,
) -> Result<(McpParts, Arc<Recall>, PathBuf), String> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let dir =
        std::env::temp_dir().join(format!("mancer-mcp-{name}-{}-{stamp}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
    let config = "mancer.permissions({\n  rules = {\n    { kind = \"execute\", command = \"^reviews%.open$\", decide = \"allow\" },\n    { kind = \"execute\", command = \"^sessions%.delegate$\", decide = \"allow\" },\n  },\n  fallback = \"deny\",\n})\n";
    std::fs::write(dir.join("config.lua"), config).map_err(|err| err.to_string())?;
    let project = git_repo(name)?;
    let lua = mancer_lua::Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()))
        .map_err(|err| err.to_string())?;
    let jobs = Arc::new(JobHost::open(&lua, Some(dir.clone()))?);
    let recall = Arc::new(Recall {
        worktree: AtomicBool::new(false),
        fresh: AtomicBool::new(false),
        thread_id: Mutex::new(String::new()),
        review: Mutex::new(String::new()),
    });
    let services = rt.block_on(async { ServiceHost::new(Supervisor::attach(), None) });
    Ok((
        McpParts {
            jobs,
            services,
            lua: Arc::new(lua),
            sessions: recall.clone(),
            project,
        },
        recall,
        dir,
    ))
}

fn git_repo(name: &str) -> Result<PathBuf, String> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let root = std::env::temp_dir().join(format!(
        "mancer-mcp-git-{name}-{}-{stamp}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).map_err(|err| err.to_string())?;
    let git = |args: &[&str]| -> Result<(), String> {
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(&root)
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
    git(&[
        "-c",
        "commit.gpgsign=false",
        "commit",
        "--allow-empty",
        "-m",
        "base",
    ])?;
    std::fs::canonicalize(&root).map_err(|err| err.to_string())
}

fn tool_ok(line: &str) -> bool {
    line.contains("\\\"ok\\\":true") && line.contains("\"isError\":false")
}

fn call_list(path: &std::path::Path) -> Result<String, String> {
    let mut stream = UnixStream::connect(path).map_err(|err| err.to_string())?;
    stream
        .set_read_timeout(Some(Duration::from_secs(4)))
        .map_err(|err| err.to_string())?;
    write_line(
        &mut stream,
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{"experimental":null,"extensions":null,"roots":null,"sampling":null,"elicitation":null,"tasks":null},"clientInfo":{"name":"test","version":"0","title":null,"description":null,"icons":null,"websiteUrl":null}}}"#,
    )?;
    let _init = read_line(&stream)?;
    write_line(
        &mut stream,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
    )?;
    write_line(
        &mut stream,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"sessions","arguments":{"action":"list"},"task":null}}"#,
    )?;
    read_line(&stream)
}

fn write_line(stream: &mut UnixStream, line: &str) -> Result<(), String> {
    stream
        .write_all(line.as_bytes())
        .and_then(|_| stream.write_all(b"\n"))
        .and_then(|_| stream.flush())
        .map_err(|err| err.to_string())
}

fn read_line(stream: &UnixStream) -> Result<String, String> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).map_err(|err| err.to_string())?;
    Ok(line)
}
