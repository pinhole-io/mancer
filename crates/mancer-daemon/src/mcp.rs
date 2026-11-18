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

use mancer_lua::Runtime;
use mancer_protocol::{chmod_socket, prepare_socket_dir};
use serde_json::{Map, Value};
use superglue::mcp::{ToolDef, ToolServer};

use crate::DaemonError;
use crate::jobs::{AgentDraft, JobHost};
use crate::services::{self, ServiceHost, ServiceOp};

const TOOLS: &[(&str, &str, &[&str])] = &[
    ("services.status", "List service status.", &[]),
    ("services.logs", "Read one service log.", &["id"]),
    (
        "services.start",
        "Start a service.",
        &["name", "project", "run"],
    ),
    ("services.stop", "Stop a service.", &["id"]),
    ("services.restart", "Restart a service.", &["id"]),
    ("services.persist", "Save a service into config.", &["id"]),
    (
        "automations.save",
        "Create or edit one agent job.",
        &[
            "name", "kind", "when", "prompt", "project", "agent", "reason",
        ],
    ),
    (
        "automations.remove",
        "Remove one agent job.",
        &["name", "agent"],
    ),
    ("sessions.list", "List threads.", &[]),
    ("sessions.open", "Open one thread.", &["id"]),
    (
        "sessions.prompt",
        "Send a prompt on the current thread.",
        &["text"],
    ),
    (
        "sessions.delegate",
        "Open a thread and run a prompt.",
        &["prompt"],
    ),
    ("guard.pause", "Pause every job and delegated prompt.", &[]),
    ("guard.resume", "Resume jobs and delegated prompts.", &[]),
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
    if path.exists() {
        std::fs::remove_file(path).map_err(|source| DaemonError::Io {
            path: path.to_path_buf(),
            source,
        })?;
    }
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
                let stop = Arc::clone(&stop);
                tokio::select! {
                    () = until_stop(&stop) => break,
                    () = async move {
                        let (read, write) = tokio::io::split(stream);
                        let _ = server.serve_rw(read, write).await;
                    } => {}
                }
            }
        }
    }
}

async fn until_stop(stop: &AtomicBool) {
    while !stop.load(Ordering::Relaxed) {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

fn build_server(parts: &McpParts) -> ToolServer {
    let mut server = ToolServer::new("mancer");
    for (name, description, required) in TOOLS {
        let parts = parts.clone();
        let tool_name = (*name).to_string();
        server = server.tool(ToolDef {
            name: (*name).to_string(),
            description: (*description).to_string(),
            input_schema: schema(required),
            call: std::sync::Arc::new(move |args| dispatch(&parts, &tool_name, &args)),
        });
    }
    server
}

fn schema(required: &[&str]) -> Map<String, Value> {
    let mut properties = Map::new();
    for key in required {
        properties.insert((*key).to_string(), serde_json::json!({ "type": "string" }));
    }
    let mut map = Map::new();
    map.insert("type".to_string(), Value::String("object".to_string()));
    map.insert("properties".to_string(), Value::Object(properties));
    map.insert("additionalProperties".to_string(), Value::Bool(false));
    if !required.is_empty() {
        map.insert(
            "required".to_string(),
            Value::Array(
                required
                    .iter()
                    .map(|key| Value::String((*key).to_string()))
                    .collect(),
            ),
        );
    }
    map
}

fn dispatch(parts: &McpParts, name: &str, args: &Value) -> Result<Value, String> {
    match name {
        "services.status" => services::run(&parts.services, &parts.lua, ServiceOp::List),
        "services.logs" => {
            let id = text(args, "id")?;
            services::run(&parts.services, &parts.lua, ServiceOp::Logs(id))
        }
        "services.start" => {
            let service = text(args, "name")?;
            let result = services::run(
                &parts.services,
                &parts.lua,
                ServiceOp::Start {
                    session_id: "mcp".to_string(),
                    name: service.clone(),
                    project: text(args, "project")?,
                    run: text(args, "run")?,
                },
            );
            wrote(parts, "services.start", &service, result)
        }
        "services.stop" => {
            let id = text(args, "id")?;
            wrote(
                parts,
                "services.stop",
                &id,
                services::run(&parts.services, &parts.lua, ServiceOp::Stop(id.clone())),
            )
        }
        "services.restart" => {
            let id = text(args, "id")?;
            wrote(
                parts,
                "services.restart",
                &id,
                services::run(&parts.services, &parts.lua, ServiceOp::Restart(id.clone())),
            )
        }
        "services.persist" => {
            let id = text(args, "id")?;
            wrote(
                parts,
                "services.persist",
                &id,
                services::run(&parts.services, &parts.lua, ServiceOp::Persist(id.clone())),
            )
        }
        "automations.save" => {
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
        "automations.remove" => {
            let name = text(args, "name")?;
            parts
                .jobs
                .remove_agent(&parts.lua, &name, &text(args, "agent")?)?;
            Ok(serde_json::json!({}))
        }
        "sessions.list" => parts.sessions.list_threads(),
        "sessions.open" => parts.sessions.open_thread(Some(text(args, "id")?)),
        "sessions.prompt" => noted(
            parts,
            "sessions.prompt",
            parts.sessions.prompt(&body(args, "text")?, false),
        ),
        "sessions.delegate" => noted(
            parts,
            "sessions.delegate",
            parts.sessions.prompt(&body(args, "prompt")?, true),
        ),
        "guard.pause" => {
            parts.jobs.pause_all();
            parts.jobs.audit("guard.pause", "all", true)?;
            Ok(serde_json::json!({}))
        }
        "guard.resume" => {
            parts.jobs.resume_all();
            parts.jobs.audit("guard.resume", "all", true)?;
            Ok(serde_json::json!({}))
        }
        _ => Err(format!("unknown tool {name}")),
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

fn body(args: &Value, key: &str) -> Result<String, String> {
    let Some(value) = args.get(key).and_then(Value::as_str) else {
        return Err(format!("missing {key}"));
    };
    if value.is_empty() || value.len() > 4_096 || value.contains('\0') {
        return Err(format!("invalid {key}"));
    }
    Ok(value.to_string())
}
