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

use mancer_acp::PermissionAsk;
use mancer_lua::{Outcome, Runtime};
use mancer_protocol::{Decision, ToolKind, chmod_socket, prepare_socket_dir, replace_socket};
use serde_json::{Map, Value};
use superglue::mcp::{ToolDef, ToolServer};

use crate::DaemonError;
use crate::jobs::{AgentDraft, JobHost};
use crate::review::{self, ReviewOp};
use crate::services::{self, ServiceHost, ServiceOp};

enum FieldKind {
    Text,
    Bool,
}

struct ToolField {
    name: &'static str,
    kind: FieldKind,
}

struct CatalogTool {
    name: &'static str,
    description: &'static str,
    actions: &'static [&'static str],
    fields: &'static [ToolField],
}

const TEXT: FieldKind = FieldKind::Text;
const BOOL: FieldKind = FieldKind::Bool;

const TOOLS: &[CatalogTool] = &[
    CatalogTool {
        name: "services",
        description: "Run one service action. status lists services. logs needs id. \
start needs name, project, and run. stop, restart, and persist need id.",
        actions: &["status", "logs", "start", "stop", "restart", "persist"],
        fields: &[
            ToolField {
                name: "id",
                kind: TEXT,
            },
            ToolField {
                name: "name",
                kind: TEXT,
            },
            ToolField {
                name: "project",
                kind: TEXT,
            },
            ToolField {
                name: "run",
                kind: TEXT,
            },
        ],
    },
    CatalogTool {
        name: "automations",
        description: "Run one job action. save needs name, kind, when, prompt, project, agent, and reason. \
save may set worktree. remove needs name and agent. pause and resume take no other fields. \
pause stops every job and delegated prompt. resume starts them again.",
        actions: &["save", "remove", "pause", "resume"],
        fields: &[
            ToolField {
                name: "name",
                kind: TEXT,
            },
            ToolField {
                name: "kind",
                kind: TEXT,
            },
            ToolField {
                name: "when",
                kind: TEXT,
            },
            ToolField {
                name: "prompt",
                kind: TEXT,
            },
            ToolField {
                name: "project",
                kind: TEXT,
            },
            ToolField {
                name: "agent",
                kind: TEXT,
            },
            ToolField {
                name: "reason",
                kind: TEXT,
            },
            ToolField {
                name: "worktree",
                kind: BOOL,
            },
        ],
    },
    CatalogTool {
        name: "sessions",
        description: "Run one thread action. list takes no other fields. open needs id. \
prompt needs text. delegate needs prompt. delegate may set worktree.",
        actions: &["list", "open", "prompt", "delegate"],
        fields: &[
            ToolField {
                name: "id",
                kind: TEXT,
            },
            ToolField {
                name: "text",
                kind: TEXT,
            },
            ToolField {
                name: "prompt",
                kind: TEXT,
            },
            ToolField {
                name: "worktree",
                kind: BOOL,
            },
        ],
    },
    CatalogTool {
        name: "reviews",
        description: "Run one review action. list takes no other fields. \
open creates a git worktree and branch for review. Commits on that branch show in the Review pane. \
diff needs id.",
        actions: &["list", "open", "diff"],
        fields: &[ToolField {
            name: "id",
            kind: TEXT,
        }],
    },
];

pub(crate) trait SessionDesk: Send + Sync {
    fn list_threads(&self) -> Result<Value, String>;
    fn open_thread(&self, id: Option<String>) -> Result<Value, String>;
    fn prompt(&self, text: &str, fresh: bool, worktree: bool) -> Result<Value, String>;
    fn notify_review(&self, id: &str);
    fn ask_permission(&self, ask: PermissionAsk) -> Decision;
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
    sessions: &dyn SessionDesk,
    lua: &Runtime,
    project: &std::path::Path,
    kind: ToolKind,
    command: Option<&str>,
    paths: &[PathBuf],
) -> Result<(), String> {
    let _ = lua.reload_if_changed();
    match lua
        .decide(kind, command, paths, project)
        .map_err(|error| error.to_string())?
    {
        Outcome::Allow => Ok(()),
        Outcome::Deny => Err("permission required".to_string()),
        Outcome::Ask => ask_for(sessions, kind, command, command, paths),
    }
}

/// The shell command can be `Deny` on its own. `Allow` here does not skip the action prompt.
fn shell_not_denied(lua: &Runtime, project: &std::path::Path, run: &str) -> Result<(), String> {
    let _ = lua.reload_if_changed();
    match lua
        .decide(ToolKind::Execute, Some(run), &[], project)
        .map_err(|error| error.to_string())?
    {
        Outcome::Deny => Err("permission required".to_string()),
        Outcome::Allow | Outcome::Ask => Ok(()),
    }
}

fn require_named(
    sessions: &dyn SessionDesk,
    lua: &Runtime,
    project: &std::path::Path,
    action: &str,
    shown: &str,
) -> Result<(), String> {
    let _ = lua.reload_if_changed();
    match lua
        .decide(ToolKind::Execute, Some(action), &[], project)
        .map_err(|error| error.to_string())?
    {
        Outcome::Allow => Ok(()),
        Outcome::Deny => Err("permission required".to_string()),
        Outcome::Ask => ask_for(sessions, ToolKind::Execute, Some(action), Some(shown), &[]),
    }
}

fn ask_for(
    sessions: &dyn SessionDesk,
    kind: ToolKind,
    command: Option<&str>,
    shown: Option<&str>,
    paths: &[PathBuf],
) -> Result<(), String> {
    match sessions.ask_permission(permission_ask(kind, command, shown, paths)) {
        Decision::Allow => Ok(()),
        Decision::Deny => Err("permission required".to_string()),
    }
}

fn permission_ask(
    kind: ToolKind,
    command: Option<&str>,
    shown: Option<&str>,
    paths: &[PathBuf],
) -> PermissionAsk {
    let label = shown.or(command).unwrap_or("mcp");
    PermissionAsk {
        title: label.to_string(),
        kind,
        command: Some(label.to_string()),
        paths: paths
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect(),
        allow_id: "allow".to_string(),
        deny_id: "deny".to_string(),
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
    for field in tool.fields {
        let kind = match field.kind {
            FieldKind::Text => "string",
            FieldKind::Bool => "boolean",
        };
        properties.insert(field.name.to_string(), serde_json::json!({ "type": kind }));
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
        "reviews" => review_action(parts, args),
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
            let project_path = std::path::PathBuf::from(&project);
            shell_not_denied(&parts.lua, &project_path, &run)?;
            require_named(
                parts.sessions.as_ref(),
                &parts.lua,
                &project_path,
                "services.start",
                &format!("services.start: {run}"),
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
            require_allow(
                parts.sessions.as_ref(),
                &parts.lua,
                &parts.project,
                ToolKind::Execute,
                Some("services.stop"),
                &[],
            )?;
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
                parts.sessions.as_ref(),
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
                parts.sessions.as_ref(),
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
                parts.sessions.as_ref(),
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
                    worktree: flag(args, "worktree")?,
                },
            )?;
            Ok(serde_json::json!({}))
        }
        "remove" => {
            require_allow(
                parts.sessions.as_ref(),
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
            require_allow(
                parts.sessions.as_ref(),
                &parts.lua,
                &parts.project,
                ToolKind::Execute,
                Some("automations.pause"),
                &[],
            )?;
            parts.jobs.pause_all();
            parts.jobs.audit("guard.pause", "all", true)?;
            Ok(serde_json::json!({}))
        }
        "resume" => {
            require_allow(
                parts.sessions.as_ref(),
                &parts.lua,
                &parts.project,
                ToolKind::Execute,
                Some("automations.resume"),
                &[],
            )?;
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
                parts.sessions.as_ref(),
                &parts.lua,
                &parts.project,
                ToolKind::Execute,
                Some("sessions.prompt"),
                &[],
            )?;
            noted(
                parts,
                "sessions.prompt",
                parts.sessions.prompt(&body(args, "text")?, false, false),
            )
        }
        "delegate" => {
            require_allow(
                parts.sessions.as_ref(),
                &parts.lua,
                &parts.project,
                ToolKind::Execute,
                Some("sessions.delegate"),
                &[],
            )?;
            noted(
                parts,
                "sessions.delegate",
                parts
                    .sessions
                    .prompt(&body(args, "prompt")?, true, flag(args, "worktree")?),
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

fn review_action(parts: &McpParts, args: &Value) -> Result<Value, String> {
    match text(args, "action")?.as_str() {
        "list" => review::run(&parts.project, ReviewOp::List),
        "diff" => review::run(&parts.project, ReviewOp::Diff(text(args, "id")?)),
        "open" => {
            require_allow(
                parts.sessions.as_ref(),
                &parts.lua,
                &parts.project,
                ToolKind::Execute,
                Some("reviews.open"),
                &[],
            )?;
            let value = review::run(&parts.project, ReviewOp::Open)?;
            let id = value
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if id.is_empty() {
                return Err("the review did not open".to_string());
            }
            parts.sessions.notify_review(&id);
            wrote(parts, "reviews.open", &id, Ok(value))
        }
        other => Err(format!("unknown action {other}")),
    }
}

fn flag(args: &Value, key: &str) -> Result<bool, String> {
    match args.get(key) {
        None => Ok(false),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(format!("invalid {key}")),
    }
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
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use mancer_acp::PermissionAsk;
    use mancer_lua::InMemoryStore;
    use mancer_protocol::{Decision, ToolKind};
    use mancer_services::Supervisor;
    use serde_json::Value;

    use super::{
        McpParts, SessionDesk, TOOLS, require_allow, review_action, schema, session_action, start,
    };
    use crate::jobs::JobHost;
    use crate::services::ServiceHost;

    #[test]
    fn the_catalog_is_four_action_tools() {
        assert_eq!(TOOLS.len(), 4);
        let names: Vec<&str> = TOOLS.iter().map(|tool| tool.name).collect();
        assert_eq!(
            names,
            vec!["services", "automations", "sessions", "reviews"]
        );
        for tool in TOOLS {
            assert!(!tool.actions.is_empty());
            assert!(!tool.name.contains('.'));
            assert!(tool.actions.iter().all(|action| !action.contains('.')));
        }
        let reviews = TOOLS
            .iter()
            .find(|tool| tool.name == "reviews")
            .expect("reviews");
        assert_eq!(reviews.actions, ["list", "open", "diff"]);
        let sessions = TOOLS
            .iter()
            .find(|tool| tool.name == "sessions")
            .expect("sessions");
        let map = schema(sessions);
        assert_eq!(map["properties"]["worktree"]["type"], "boolean");
    }

    #[test]
    fn services_start_and_sessions_prompt_ask() {
        let runtime =
            mancer_lua::Runtime::open(None, Arc::new(InMemoryStore::default())).expect("lua");
        let project = std::env::temp_dir();
        let desk = Prompt::deny();
        let start = require_allow(
            &desk,
            &runtime,
            &project,
            ToolKind::Execute,
            Some("sleep 1"),
            &[],
        );
        assert!(start.is_err());
        let prompt = require_allow(
            &desk,
            &runtime,
            &project,
            ToolKind::Execute,
            Some("sessions.prompt"),
            &[],
        );
        assert!(prompt.is_err());
        let open = require_allow(
            &desk,
            &runtime,
            &project,
            ToolKind::Execute,
            Some("reviews.open"),
            &[],
        );
        assert!(open.is_err());
        assert_eq!(desk.asks.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn stop_pause_resume_and_service_start_ask() {
        let lua = mancer_lua::Runtime::open(None, Arc::new(InMemoryStore::default())).expect("lua");
        let jobs = Arc::new(JobHost::open(&lua, None).expect("jobs"));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let services = runtime.block_on(async { ServiceHost::new(Supervisor::attach(), None) });
        let desk = Arc::new(Prompt::deny());
        let project = std::env::temp_dir();
        let parts = McpParts {
            jobs,
            services,
            lua: Arc::new(lua),
            sessions: desk.clone(),
            project: project.clone(),
        };
        let stop = super::service_action(
            &parts,
            &serde_json::json!({ "action": "stop", "id": "svc" }),
        );
        assert!(stop.is_err());
        let pause = super::automation_action(&parts, &serde_json::json!({ "action": "pause" }));
        assert!(pause.is_err());
        let resume = super::automation_action(&parts, &serde_json::json!({ "action": "resume" }));
        assert!(resume.is_err());
        let start = super::service_action(
            &parts,
            &serde_json::json!({
                "action": "start",
                "name": "hello",
                "project": project.display().to_string(),
                "run": "cargo test"
            }),
        );
        assert!(start.is_err());
        assert_eq!(desk.asks.load(Ordering::SeqCst), 4);
        assert_eq!(
            desk.shown.lock().expect("shown").as_str(),
            "services.start: cargo test"
        );
        desk.allow.store(true, Ordering::SeqCst);
        let before = desk.asks.load(Ordering::SeqCst);
        let blocked = super::service_action(
            &parts,
            &serde_json::json!({
                "action": "start",
                "name": "hello",
                "project": project.display().to_string(),
                "run": "rm -rf /tmp/mancer-nope"
            }),
        );
        assert!(blocked.is_err());
        assert_eq!(desk.asks.load(Ordering::SeqCst), before);
    }

    #[test]
    fn allow_and_deny_skip_the_dialog() {
        let project = std::env::temp_dir();
        let desk = Prompt::deny();
        let allow = lua_with(
            "mancer.permissions({ preset = \"trusting\", fallback = \"deny\" })\n",
            "allow",
        );
        require_allow(
            &desk,
            &allow.runtime,
            &project,
            ToolKind::Execute,
            Some("reviews.open"),
            &[],
        )
        .expect("allow");
        assert_eq!(desk.asks.load(Ordering::SeqCst), 0);
        let deny = lua_with("mancer.permissions({ fallback = \"deny\" })\n", "deny");
        let denied = require_allow(
            &desk,
            &deny.runtime,
            &project,
            ToolKind::Execute,
            Some("reviews.open"),
            &[],
        );
        assert!(denied.is_err());
        assert_eq!(desk.asks.load(Ordering::SeqCst), 0);
        let _ = std::fs::remove_dir_all(&allow.dir);
        let _ = std::fs::remove_dir_all(&deny.dir);
    }

    #[test]
    fn an_ask_uses_the_desk_decision() {
        let project = std::env::temp_dir();
        let ask = lua_with("mancer.permissions({ fallback = \"me\" })\n", "ask");
        let desk = Prompt::deny();
        let denied = require_allow(
            &desk,
            &ask.runtime,
            &project,
            ToolKind::Execute,
            Some("reviews.open"),
            &[],
        );
        assert!(denied.is_err());
        assert_eq!(desk.asks.load(Ordering::SeqCst), 1);
        desk.allow.store(true, Ordering::SeqCst);
        require_allow(
            &desk,
            &ask.runtime,
            &project,
            ToolKind::Execute,
            Some("reviews.open"),
            &[],
        )
        .expect("approved");
        assert_eq!(desk.asks.load(Ordering::SeqCst), 2);
        let _ = std::fs::remove_dir_all(&ask.dir);
    }

    struct LuaDir {
        runtime: mancer_lua::Runtime,
        dir: PathBuf,
    }

    fn lua_with(config: &str, name: &str) -> LuaDir {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "mancer-mcp-lua-{name}-{}-{stamp}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::write(dir.join("config.lua"), config).expect("config");
        let runtime =
            mancer_lua::Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()))
                .expect("lua");
        LuaDir { runtime, dir }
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
        fn list_threads(&self) -> Result<Value, String> {
            Ok(serde_json::json!({}))
        }

        fn open_thread(&self, _id: Option<String>) -> Result<Value, String> {
            Ok(serde_json::json!({}))
        }

        fn prompt(&self, _text: &str, _fresh: bool, _worktree: bool) -> Result<Value, String> {
            Ok(serde_json::json!({}))
        }

        fn notify_review(&self, _id: &str) {}

        fn ask_permission(&self, ask: PermissionAsk) -> Decision {
            self.asks.fetch_add(1, Ordering::SeqCst);
            *self.shown.lock().expect("shown") = ask.command.clone().unwrap_or_default();
            assert_eq!(ask.allow_id, "allow");
            assert_eq!(ask.deny_id, "deny");
            if self.allow.load(Ordering::SeqCst) {
                Decision::Allow
            } else {
                Decision::Deny
            }
        }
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

        fn prompt(&self, _text: &str, _fresh: bool, _worktree: bool) -> Result<Value, String> {
            Err("unused".to_string())
        }

        fn notify_review(&self, _id: &str) {}

        fn ask_permission(&self, _ask: PermissionAsk) -> Decision {
            Decision::Deny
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

    struct Recall {
        worktree: AtomicBool,
        fresh: AtomicBool,
        review: Mutex<String>,
        asks: AtomicUsize,
        allow: AtomicBool,
    }

    impl SessionDesk for Recall {
        fn list_threads(&self) -> Result<Value, String> {
            Ok(serde_json::json!({}))
        }

        fn open_thread(&self, _id: Option<String>) -> Result<Value, String> {
            Ok(serde_json::json!({}))
        }

        fn prompt(&self, _text: &str, fresh: bool, worktree: bool) -> Result<Value, String> {
            self.fresh.store(fresh, Ordering::SeqCst);
            self.worktree.store(worktree, Ordering::SeqCst);
            Ok(serde_json::json!({ "ok": true }))
        }

        fn notify_review(&self, id: &str) {
            *self.review.lock().expect("review") = id.to_string();
        }

        fn ask_permission(&self, _ask: PermissionAsk) -> Decision {
            self.asks.fetch_add(1, Ordering::SeqCst);
            if self.allow.load(Ordering::SeqCst) {
                Decision::Allow
            } else {
                Decision::Deny
            }
        }
    }

    #[test]
    fn delegate_forwards_the_worktree_flag() {
        let (parts, recall, dir) = allowed_parts("delegate");
        let missing = session_action(
            &parts,
            &serde_json::json!({ "action": "delegate", "prompt": "fix the export" }),
        )
        .expect("delegate");
        assert_eq!(missing["ok"], true);
        assert!(recall.fresh.load(Ordering::SeqCst));
        assert!(!recall.worktree.load(Ordering::SeqCst));
        session_action(
            &parts,
            &serde_json::json!({
                "action": "delegate",
                "prompt": "fix the export",
                "worktree": true
            }),
        )
        .expect("worktree");
        assert!(recall.worktree.load(Ordering::SeqCst));
        let bad = session_action(
            &parts,
            &serde_json::json!({
                "action": "delegate",
                "prompt": "fix the export",
                "worktree": "yes"
            }),
        );
        assert!(bad.is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reviews_open_audits_and_notifies() {
        let (parts, recall, dir) = allowed_parts("reviews");
        let denied = review_action(
            &McpParts {
                lua: Arc::new(
                    mancer_lua::Runtime::open(None, Arc::new(InMemoryStore::default()))
                        .expect("lua"),
                ),
                ..parts.clone()
            },
            &serde_json::json!({ "action": "open" }),
        );
        assert!(denied.is_err());
        let opened = review_action(&parts, &serde_json::json!({ "action": "open" })).expect("open");
        let id = opened["id"].as_str().expect("id");
        assert!(!id.is_empty());
        assert_eq!(opened["branch"], format!("mancer/{id}"));
        assert!(!opened["path"].as_str().unwrap_or("").is_empty());
        assert!(!opened["base_ref"].as_str().unwrap_or("").is_empty());
        assert_eq!(recall.review.lock().expect("review").as_str(), id);
        let audit =
            std::fs::read_to_string(dir.join("automations").join("audit.log")).expect("audit");
        assert!(audit.contains("reviews.open"));
        assert!(audit.contains(id));
        let listed = review_action(&parts, &serde_json::json!({ "action": "list" })).expect("list");
        assert!(
            listed["reviews"]
                .as_array()
                .expect("rows")
                .iter()
                .any(|row| row["id"].as_str() == Some(id))
        );
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&parts.project);
    }

    #[test]
    fn reviews_open_waits_for_the_dialog() {
        let (parts, recall, dir) =
            policy_parts("review-ask", "mancer.permissions({ fallback = \"me\" })\n");
        let denied = review_action(&parts, &serde_json::json!({ "action": "open" }));
        assert!(denied.is_err());
        assert_eq!(recall.asks.load(Ordering::SeqCst), 1);
        assert!(recall.review.lock().expect("review").is_empty());
        let listed = review_action(&parts, &serde_json::json!({ "action": "list" })).expect("list");
        assert!(listed["reviews"].as_array().expect("rows").is_empty());
        recall.allow.store(true, Ordering::SeqCst);
        let opened = review_action(&parts, &serde_json::json!({ "action": "open" })).expect("open");
        let id = opened["id"].as_str().expect("id");
        assert!(!id.is_empty());
        assert_eq!(recall.review.lock().expect("review").as_str(), id);
        assert_eq!(recall.asks.load(Ordering::SeqCst), 2);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&parts.project);
    }

    fn allowed_parts(name: &str) -> (McpParts, Arc<Recall>, PathBuf) {
        policy_parts(
            name,
            "mancer.permissions({\n  rules = {\n    { kind = \"execute\", command = \"^reviews%.open$\", decide = \"allow\" },\n    { kind = \"execute\", command = \"^sessions%.delegate$\", decide = \"allow\" },\n  },\n  fallback = \"deny\",\n})\n",
        )
    }

    fn policy_parts(name: &str, config: &str) -> (McpParts, Arc<Recall>, PathBuf) {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("mancer-mcp-{name}-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::write(dir.join("config.lua"), config).expect("config");
        let project = git_repo(name);
        let lua = mancer_lua::Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()))
            .expect("lua");
        let jobs = Arc::new(JobHost::open(&lua, Some(dir.clone())).expect("jobs"));
        let recall = Arc::new(Recall {
            worktree: AtomicBool::new(false),
            fresh: AtomicBool::new(false),
            review: Mutex::new(String::new()),
            asks: AtomicUsize::new(0),
            allow: AtomicBool::new(false),
        });
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let services = runtime.block_on(async { ServiceHost::new(Supervisor::attach(), None) });
        (
            McpParts {
                jobs,
                services,
                lua: Arc::new(lua),
                sessions: recall.clone(),
                project,
            },
            recall,
            dir,
        )
    }

    fn git_repo(name: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "mancer-mcp-git-{name}-{}-{stamp}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("dir");
        let git = |args: &[&str]| {
            let status = std::process::Command::new("git")
                .arg("-C")
                .arg(&root)
                .args(args)
                .status()
                .expect("git");
            assert!(status.success(), "{args:?}");
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.email", "test@example.com"]);
        git(&["config", "user.name", "test"]);
        git(&[
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--allow-empty",
            "-m",
            "base",
        ]);
        std::fs::canonicalize(&root).expect("canon")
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
