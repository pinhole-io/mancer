//! Mancer tools on the shared MCP server.
//!
//! The socket sits beside the session socket. Mode matches that socket.
//! A failure returns a short error string. The audit line does not store a prompt.

use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use tokio::task::JoinSet;

use mancer_lua::{Outcome, Runtime};
use mancer_protocol::{ToolKind, chmod_socket, prepare_socket_dir, replace_socket};
use serde_json::{Map, Value};
use superglue::mcp::{ToolDef, ToolServer};

use crate::DaemonError;
use crate::jobs::{AgentDraft, JobHost};
use crate::services::{self, ServiceHost, ServiceOp};

struct CatalogTool {
    name: &'static str,
    description: &'static str,
    actions: &'static [&'static str],
    fields: &'static [&'static str],
}

const TOOLS: &[CatalogTool] = &[
    CatalogTool {
        name: "services",
        description: "Run one service action. status lists services. logs needs id. \
start needs name, project, and run. stop, restart, and persist need id.",
        actions: &["status", "logs", "start", "stop", "restart", "persist"],
        fields: &["id", "name", "project", "run"],
    },
    CatalogTool {
        name: "automations",
        description: "Run one job action. save needs name, kind, when, prompt, project, agent, and reason. \
remove needs name and agent. pause and resume take no other fields. \
pause stops every job and delegated prompt. resume starts them again.",
        actions: &["save", "remove", "pause", "resume"],
        fields: &[
            "name", "kind", "when", "prompt", "project", "agent", "reason",
        ],
    },
    CatalogTool {
        name: "sessions",
        description: "Run one thread action. list takes no other fields. open needs id. \
prompt needs text. delegate needs prompt.",
        actions: &["list", "open", "prompt", "delegate"],
        fields: &["id", "text", "prompt"],
    },
];

pub(crate) trait SessionDesk: Send + Sync {
    fn list_threads(&self) -> Result<Value, String>;
    fn open_thread(&self, id: Option<String>) -> Result<Value, String>;
    fn prompt(&self, text: &str, fresh: bool) -> Result<Value, String>;
}

#[derive(Clone)]
pub(crate) struct McpParts {
    pub jobs: Arc<JobHost>,
    pub services: Arc<ServiceHost>,
    pub lua: Arc<Runtime>,
    pub sessions: Arc<dyn SessionDesk>,
    pub project: PathBuf,
}

pub(crate) fn require_allow(
    lua: &Runtime,
    project: &std::path::Path,
    kind: ToolKind,
    command: Option<&str>,
    paths: &[PathBuf],
) -> Result<(), String> {
    match lua
        .decide(kind, command, paths, project)
        .map_err(|error| error.to_string())?
    {
        Outcome::Allow => Ok(()),
        Outcome::Deny | Outcome::Ask => Err("permission required".to_string()),
    }
}

pub(crate) fn start(
    path: PathBuf,
    stop: Arc<AtomicBool>,
    parts: McpParts,
) -> Result<JoinHandle<()>, DaemonError> {
    let listener = bind_mcp(&path)?;
    std::thread::Builder::new()
        .name("mancer-mcp".to_string())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(_) => return,
            };
            runtime.block_on(accept_mcp(listener, stop, parts));
        })
        .map_err(|source| DaemonError::Io {
            path: PathBuf::from("mancer-mcp"),
            source,
        })
}

fn bind_mcp(path: &std::path::Path) -> Result<UnixListener, DaemonError> {
    if let Some(parent) = path.parent() {
        let parent = if parent.as_os_str().is_empty() {
            std::path::Path::new(".")
        } else {
            parent
        };
        prepare_socket_dir(parent)?;
    }
    replace_socket(path)?;
    let listener = UnixListener::bind(path).map_err(|source| DaemonError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    chmod_socket(path)?;
    Ok(listener)
}

async fn accept_mcp(listener: UnixListener, stop: Arc<AtomicBool>, parts: McpParts) {
    if listener.set_nonblocking(true).is_err() {
        return;
    }
    let Ok(listener) = tokio::net::UnixListener::from_std(listener) else {
        return;
    };
    let server = build_server(&parts);
    let mut tasks = JoinSet::new();
    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        tokio::select! {
            () = until_stop(&stop) => break,
            accepted = listener.accept() => {
                let Ok((stream, _)) = accepted else {
                    break;
                };
                let server = server.clone();
                tasks.spawn(async move {
                    let (read, write) = tokio::io::split(stream);
                    let _ = server.serve_rw(read, write).await;
                });
            }
        }
    }
    tasks.abort_all();
}

async fn until_stop(stop: &AtomicBool) {
    while !stop.load(Ordering::Relaxed) {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

fn build_server(parts: &McpParts) -> ToolServer {
    let mut server = ToolServer::new("mancer");
    for tool in TOOLS {
        let parts = parts.clone();
        let tool_name = tool.name.to_string();
        server = server.tool(ToolDef {
            name: tool.name.to_string(),
            description: tool.description.to_string(),
            input_schema: schema(tool),
            call: std::sync::Arc::new(move |args| dispatch(&parts, &tool_name, &args)),
        });
    }
    server
}

fn schema(tool: &CatalogTool) -> Map<String, Value> {
    let mut properties = Map::new();
    properties.insert(
        "action".to_string(),
        serde_json::json!({
            "type": "string",
            "enum": tool.actions,
        }),
    );
    for key in tool.fields {
        properties.insert((*key).to_string(), serde_json::json!({ "type": "string" }));
    }
    let mut map = Map::new();
    map.insert("type".to_string(), Value::String("object".to_string()));
    map.insert("properties".to_string(), Value::Object(properties));
    map.insert("additionalProperties".to_string(), Value::Bool(false));
    map.insert(
        "required".to_string(),
        Value::Array(vec![Value::String("action".to_string())]),
    );
    map
}

fn dispatch(parts: &McpParts, name: &str, args: &Value) -> Result<Value, String> {
    match name {
        "services" => service_action(parts, args),
        "automations" => automation_action(parts, args),
        "sessions" => session_action(parts, args),
        _ => Err(format!("unknown tool {name}")),
    }
}

fn service_action(parts: &McpParts, args: &Value) -> Result<Value, String> {
    match text(args, "action")?.as_str() {
        "status" => services::run(&parts.services, &parts.lua, ServiceOp::List),
        "logs" => {
            let id = text(args, "id")?;
            services::run(&parts.services, &parts.lua, ServiceOp::Logs(id))
        }
        "start" => {
            let service = text(args, "name")?;
            let project = text(args, "project")?;
            let run = text(args, "run")?;
            require_allow(
                &parts.lua,
                std::path::Path::new(&project),
                ToolKind::Execute,
                Some(&run),
                &[],
            )?;
            let result = services::run(
                &parts.services,
                &parts.lua,
                ServiceOp::Start {
                    session_id: "mcp".to_string(),
                    name: service.clone(),
                    project,
                    run,
                },
            );
            wrote(parts, "services.start", &service, result)
        }
        "stop" => {
            let id = text(args, "id")?;
            wrote(
                parts,
                "services.stop",
                &id,
                services::run(&parts.services, &parts.lua, ServiceOp::Stop(id.clone())),
            )
        }
        "restart" => {
            let id = text(args, "id")?;
            require_allow(
                &parts.lua,
                &parts.project,
                ToolKind::Execute,
                Some("services.restart"),
                &[],
            )?;
            wrote(
                parts,
                "services.restart",
                &id,
                services::run(&parts.services, &parts.lua, ServiceOp::Restart(id.clone())),
            )
        }
        "persist" => {
            let id = text(args, "id")?;
            require_allow(
                &parts.lua,
                &parts.project,
                ToolKind::Execute,
                Some("services.persist"),
                &[],
            )?;
            wrote(
                parts,
                "services.persist",
                &id,
                services::run(&parts.services, &parts.lua, ServiceOp::Persist(id.clone())),
            )
        }
        other => Err(format!("unknown action {other}")),
    }
}

fn automation_action(parts: &McpParts, args: &Value) -> Result<Value, String> {
    match text(args, "action")?.as_str() {
        "save" => {
            require_allow(
                &parts.lua,
                &parts.project,
                ToolKind::Execute,
                Some("automations.save"),
                &[],
            )?;
            parts.jobs.save_agent(
                &parts.lua,
                &AgentDraft {
                    name: text(args, "name")?,
                    kind: text(args, "kind")?,
                    when: text(args, "when")?,
                    prompt: body(args, "prompt")?,
                    project: text(args, "project")?,
                    agent: text(args, "agent")?,
                    reason: text(args, "reason")?,
                },
            )?;
            Ok(serde_json::json!({}))
        }
        "remove" => {
            require_allow(
                &parts.lua,
                &parts.project,
                ToolKind::Execute,
                Some("automations.remove"),
                &[],
            )?;
            let name = text(args, "name")?;
            parts
                .jobs
                .remove_agent(&parts.lua, &name, &text(args, "agent")?)?;
            Ok(serde_json::json!({}))
        }
        "pause" => {
            parts.jobs.pause_all();
            parts.jobs.audit("guard.pause", "all", true)?;
            Ok(serde_json::json!({}))
        }
        "resume" => {
            parts.jobs.resume_all();
            parts.jobs.audit("guard.resume", "all", true)?;
            Ok(serde_json::json!({}))
        }
        other => Err(format!("unknown action {other}")),
    }
}

fn session_action(parts: &McpParts, args: &Value) -> Result<Value, String> {
    match text(args, "action")?.as_str() {
        "list" => parts.sessions.list_threads(),
        "open" => parts.sessions.open_thread(Some(text(args, "id")?)),
        "prompt" => {
            require_allow(
                &parts.lua,
                &parts.project,
                ToolKind::Execute,
                Some("sessions.prompt"),
                &[],
            )?;
            noted(
                parts,
                "sessions.prompt",
                parts.sessions.prompt(&body(args, "text")?, false),
            )
        }
        "delegate" => {
            require_allow(
                &parts.lua,
                &parts.project,
                ToolKind::Execute,
                Some("sessions.delegate"),
                &[],
            )?;
            noted(
                parts,
                "sessions.delegate",
                parts.sessions.prompt(&body(args, "prompt")?, true),
            )
        }
        other => Err(format!("unknown action {other}")),
    }
}

fn noted(parts: &McpParts, tool: &str, result: Result<Value, String>) -> Result<Value, String> {
    let ok = result.is_ok();
    let _ = parts.jobs.audit(tool, "session", ok);
    result
}

fn wrote(
    parts: &McpParts,
    tool: &str,
    target: &str,
    result: Result<Value, String>,
) -> Result<Value, String> {
    let ok = result.is_ok();
    parts.jobs.audit(tool, target, ok)?;
    result
}

fn text(args: &Value, key: &str) -> Result<String, String> {
    let Some(value) = args.get(key).and_then(Value::as_str) else {
        return Err(format!("missing {key}"));
    };
    if value.is_empty() || value.contains(['\n', '\r', '\0']) {
        return Err(format!("invalid {key}"));
    }
    Ok(value.to_string())
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixStream;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use mancer_lua::InMemoryStore;
    use mancer_protocol::ToolKind;
    use mancer_services::Supervisor;
    use serde_json::Value;

    use super::{McpParts, SessionDesk, TOOLS, require_allow, start};
    use crate::jobs::JobHost;
    use crate::services::ServiceHost;

    #[test]
    fn the_catalog_is_three_action_tools() {
        assert_eq!(TOOLS.len(), 3);
        let names: Vec<&str> = TOOLS.iter().map(|tool| tool.name).collect();
        assert_eq!(names, vec!["services", "automations", "sessions"]);
        for tool in TOOLS {
            assert!(!tool.actions.is_empty());
            assert!(!tool.name.contains('.'));
            assert!(tool.actions.iter().all(|action| !action.contains('.')));
        }
    }

    #[test]
    fn services_start_and_sessions_prompt_ask() {
        let runtime =
            mancer_lua::Runtime::open(None, Arc::new(InMemoryStore::default())).expect("lua");
        let project = std::env::temp_dir();
        let start = require_allow(&runtime, &project, ToolKind::Execute, Some("sleep 1"), &[]);
        assert!(start.is_err());
        let prompt = require_allow(
            &runtime,
            &project,
            ToolKind::Execute,
            Some("sessions.prompt"),
            &[],
        );
        assert!(prompt.is_err());
    }

    struct Gate {
        entered: AtomicUsize,
        release: AtomicBool,
    }

    impl SessionDesk for Gate {
        fn list_threads(&self) -> Result<Value, String> {
            self.entered.fetch_add(1, Ordering::SeqCst);
            let start = Instant::now();
            while !self.release.load(Ordering::SeqCst) {
                if start.elapsed() > Duration::from_secs(3) {
                    return Err("the other client did not arrive".to_string());
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Ok(serde_json::json!({ "ok": true }))
        }

        fn open_thread(&self, _id: Option<String>) -> Result<Value, String> {
            Err("unused".to_string())
        }

        fn prompt(&self, _text: &str, _fresh: bool) -> Result<Value, String> {
            Err("unused".to_string())
        }
    }

    #[test]
    fn two_clients_call_a_tool_at_the_same_time() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("mancer-mcp-{}-{stamp}", std::process::id()));
        let socket = dir.join("mcp.sock");
        let stop = Arc::new(AtomicBool::new(false));
        let gate = Arc::new(Gate {
            entered: AtomicUsize::new(0),
            release: AtomicBool::new(false),
        });
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let lua = mancer_lua::Runtime::open(None, Arc::new(InMemoryStore::default())).expect("lua");
        let jobs = Arc::new(JobHost::open(&lua, None).expect("jobs"));
        let services = runtime.block_on(async { ServiceHost::new(Supervisor::attach(), None) });
        let thread = start(
            socket.clone(),
            Arc::clone(&stop),
            McpParts {
                jobs,
                services,
                lua: Arc::new(lua),
                sessions: gate.clone(),
                project: PathBuf::from("/tmp"),
            },
        )
        .expect("mcp");
        let left = std::thread::spawn({
            let socket = socket.clone();
            move || call_list(&socket)
        });
        let right = std::thread::spawn({
            let socket = socket.clone();
            move || call_list(&socket)
        });
        let start_at = Instant::now();
        while gate.entered.load(Ordering::SeqCst) < 2 && start_at.elapsed() < Duration::from_secs(3)
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        let both = gate.entered.load(Ordering::SeqCst) >= 2;
        gate.release.store(true, Ordering::SeqCst);
        let left = left.join().expect("left");
        let right = right.join().expect("right");
        stop.store(true, Ordering::Relaxed);
        let _ = thread.join();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(both, "one client blocked the other");
        assert!(tool_ok(&left), "{left}");
        assert!(tool_ok(&right), "{right}");
    }

    fn tool_ok(line: &str) -> bool {
        line.contains("\\\"ok\\\":true") && line.contains("\"isError\":false")
    }

    fn call_list(path: &std::path::Path) -> String {
        let mut stream = UnixStream::connect(path).expect("connect");
        stream
            .set_read_timeout(Some(Duration::from_secs(4)))
            .expect("timeout");
        write_line(
            &mut stream,
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{"experimental":null,"extensions":null,"roots":null,"sampling":null,"elicitation":null,"tasks":null},"clientInfo":{"name":"test","version":"0","title":null,"description":null,"icons":null,"websiteUrl":null}}}"#,
        );
        let _init = read_line(&stream);
        write_line(
            &mut stream,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        );
        write_line(
            &mut stream,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"sessions","arguments":{"action":"list"},"task":null}}"#,
        );
        read_line(&stream)
    }

    fn write_line(stream: &mut UnixStream, line: &str) {
        stream
            .write_all(line.as_bytes())
            .and_then(|_| stream.write_all(b"\n"))
            .and_then(|_| stream.flush())
            .expect("write");
    }

    fn read_line(stream: &UnixStream) -> String {
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).expect("read");
        line
    }
}

fn body(args: &Value, key: &str) -> Result<String, String> {
    let Some(value) = args.get(key).and_then(Value::as_str) else {
        return Err(format!("missing {key}"));
    };
    if value.is_empty() || value.len() > 4_096 || value.contains('\0') {
        return Err(format!("invalid {key}"));
    }
    Ok(value.to_string())
}
