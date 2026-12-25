//! Mancer tools on the shared MCP server.
//!
//! Runs on `mancerd`'s single multi-threaded Tokio runtime (`tokio::net::UnixListener`),
//! eliminating nested single-threaded runtimes.

use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use mancer_acp::PermissionAsk;
use mancer_lua::{Outcome, Runtime};
use mancer_protocol::{
    Decision, MAX_FRAME_BYTES, ToolKind, chmod_socket, parse_mcp_folder_line, prepare_socket_dir,
    replace_socket,
};
use serde_json::{Map, Value};
use superglue::mcp::{ToolDef, ToolServer};
use tokio::runtime::Handle;
use tokio::task::{JoinHandle, JoinSet};
use tokio_util::sync::CancellationToken;

use crate::DaemonError;
use crate::jobs::{AgentDraft, JobHost};
use crate::review::{self, ReviewOp};
use crate::server::approvals::block_on_safe;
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
start needs name, project, and run. A relative project is the thread folder. \
run is one program and its arguments. The desk replaces each ${port} with the assigned port before start. \
Do not write $PORT. The desk sets the PORT environment variable, and the command text cannot contain $. \
The process must listen on that port. \
start waits until the service is running, unhealthy, failed, or stopped, then returns that state. \
listening is true when that port accepts a connection. \
stop, restart, persist, and delete need id. restart waits the same way and returns the state. \
persist writes the service to automations/agent/<name>.lua so the desk starts it again after a restart. \
The file keeps name, project, run, env, health, depends_on, restart, and on_crash. \
delete stops the service and removes the record, then returns the remaining list.",
        actions: &[
            "status", "logs", "start", "stop", "restart", "persist", "delete",
        ],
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
kind is schedule or event. For schedule, when is the schedule text. For event, when is the event name. \
agent is the owner name written on the job file. remove needs that same name and agent. \
target is the agent that runs the prompt: mine, chief, an agent name, or bot:<id>. Omit target to use agent. \
worktree true runs the prompt in a worktree. pause and resume take no other fields. \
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
                name: "target",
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
prompt needs text. delegate needs prompt. delegate may set thread_id to continue that thread. \
delegate may set worktree only when thread_id is omitted.",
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
                name: "thread_id",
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

pub(crate) type BoxDeskFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub(crate) trait SessionDesk: Send + Sync {
    fn list_threads(&self) -> BoxDeskFuture<'_, Result<Value, String>>;
    fn open_thread(&self, id: Option<String>) -> BoxDeskFuture<'_, Result<Value, String>>;

    /// Saved conversation for one agent thread.
    ///
    /// The default reports an unknown thread. The desk implementation reads the
    /// roster. This is not an MCP action.
    fn read_thread(
        &self,
        _thread_id: String,
        _agent: Option<String>,
    ) -> BoxDeskFuture<'_, Result<Value, String>> {
        Box::pin(async { Err("unknown thread".to_string()) })
    }
    fn prompt<'a>(
        &'a self,
        text: &'a str,
        fresh: bool,
        worktree: bool,
        thread_id: Option<&'a str>,
    ) -> BoxDeskFuture<'a, Result<Value, String>>;

    /// Configured harnesses. The default is an empty list.
    fn list_agents(&self) -> BoxDeskFuture<'_, Result<Value, String>> {
        Box::pin(async { Ok(serde_json::json!({ "agents": [] })) })
    }

    /// `prompt` on one harness. `agent` applies when `fresh` is true.
    fn prompt_on<'a>(
        &'a self,
        text: &'a str,
        fresh: bool,
        worktree: bool,
        thread_id: Option<&'a str>,
        agent: Option<&'a str>,
    ) -> BoxDeskFuture<'a, Result<Value, String>> {
        let _ = agent;
        self.prompt(text, fresh, worktree, thread_id)
    }
    fn notify_review(&self, id: &str);
    fn ask_permission(&self, ask: PermissionAsk) -> BoxDeskFuture<'_, Decision>;
}

#[derive(Clone)]
pub(crate) struct McpParts {
    pub jobs: Arc<JobHost>,
    pub services: Arc<ServiceHost>,
    pub lua: Arc<Runtime>,
    pub sessions: Arc<dyn SessionDesk>,
    pub project: PathBuf,
}

pub(crate) async fn require_allow(
    sessions: &dyn SessionDesk,
    lua: &Runtime,
    project: &Path,
    kind: ToolKind,
    command: Option<&str>,
    paths: &[PathBuf],
) -> Result<(), String> {
    let _ = lua.reload_if_changed();
    match lua
        .decide_query(mancer_lua::DecideQuery {
            kind,
            command: command.map(str::to_string),
            paths: paths.to_vec(),
            project: project.to_path_buf(),
            agent: None,
            bot_id: None,
            source: mancer_lua::PermissionSource::Mcp,
            tool: command.map(str::to_string),
        })
        .map_err(|error| error.to_string())?
    {
        Outcome::Allow => Ok(()),
        Outcome::Deny => Err("permission required".to_string()),
        Outcome::Ask => ask_for(sessions, kind, command, command, paths).await,
    }
}

/// The shell command can be `Deny` on its own. `Allow` here does not skip the action prompt.
fn shell_not_denied(lua: &Runtime, project: &Path, run: &str) -> Result<(), String> {
    let _ = lua.reload_if_changed();
    match lua
        .decide_query(mancer_lua::DecideQuery {
            kind: ToolKind::Execute,
            command: Some(run.to_string()),
            paths: Vec::new(),
            project: project.to_path_buf(),
            agent: None,
            bot_id: None,
            source: mancer_lua::PermissionSource::Mcp,
            tool: Some(run.to_string()),
        })
        .map_err(|error| error.to_string())?
    {
        Outcome::Deny => Err("permission required".to_string()),
        Outcome::Allow | Outcome::Ask => Ok(()),
    }
}

async fn require_named(
    sessions: &dyn SessionDesk,
    lua: &Runtime,
    project: &Path,
    action: &str,
    shown: &str,
) -> Result<(), String> {
    let _ = lua.reload_if_changed();
    match lua
        .decide_query(mancer_lua::DecideQuery {
            kind: ToolKind::Execute,
            command: Some(action.to_string()),
            paths: Vec::new(),
            project: project.to_path_buf(),
            agent: None,
            bot_id: None,
            source: mancer_lua::PermissionSource::Mcp,
            tool: Some(action.to_string()),
        })
        .map_err(|error| error.to_string())?
    {
        Outcome::Allow => Ok(()),
        Outcome::Deny => Err("permission required".to_string()),
        Outcome::Ask => ask_for(sessions, ToolKind::Execute, Some(action), Some(shown), &[]).await,
    }
}

async fn ask_for(
    sessions: &dyn SessionDesk,
    kind: ToolKind,
    command: Option<&str>,
    shown: Option<&str>,
    paths: &[PathBuf],
) -> Result<(), String> {
    match sessions
        .ask_permission(permission_ask(kind, command, shown, paths))
        .await
    {
        Decision::Allow | Decision::AllowAlways => Ok(()),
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
        input: String::new(),
        allow_once_id: "allow".to_string(),
        allow_always_id: "allow_always".to_string(),
        deny_id: "deny".to_string(),
    }
}

pub(crate) fn start(
    path: PathBuf,
    cancel: CancellationToken,
    handle: &Handle,
    parts: McpParts,
) -> Result<JoinHandle<()>, DaemonError> {
    let std_listener = bind_mcp(&path)?;
    std_listener
        .set_nonblocking(true)
        .map_err(|source| DaemonError::Io {
            path: path.clone(),
            source,
        })?;
    let runtime_handle = handle.clone();
    Ok(handle.spawn(async move {
        let Ok(listener) = tokio::net::UnixListener::from_std(std_listener) else {
            return;
        };
        accept_mcp(listener, cancel, runtime_handle, parts).await;
    }))
}

fn bind_mcp(path: &Path) -> Result<UnixListener, DaemonError> {
    if let Some(parent) = path.parent() {
        let parent = if parent.as_os_str().is_empty() {
            Path::new(".")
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

async fn accept_mcp(
    listener: tokio::net::UnixListener,
    cancel: CancellationToken,
    handle: Handle,
    parts: McpParts,
) {
    let mut tasks = JoinSet::new();
    loop {
        tokio::select! {
            biased;
            () = cancel.cancelled() => break,
            accepted = listener.accept() => {
                let Ok((stream, _)) = accepted else {
                    break;
                };
                let parts = parts.clone();
                let handle = handle.clone();
                tasks.spawn(async move {
                    let _ = serve_mcp(stream, parts, handle).await;
                });
            }
        }
    }
    tasks.abort_all();
}

async fn serve_mcp(
    stream: tokio::net::UnixStream,
    mut parts: McpParts,
    handle: Handle,
) -> Result<(), String> {
    let (read, write) = tokio::io::split(stream);
    let mut reader = tokio::io::BufReader::new(read);
    let line = read_first_line(&mut reader).await?;
    let replay = if line.trim_start().starts_with('{') {
        line.into_bytes()
    } else if let Some(folder) = parse_mcp_folder_line(&line) {
        let folder = std::fs::canonicalize(&folder)
            .map_err(|_| "the thread folder does not exist".to_string())?;
        if !folder.is_dir() {
            return Err("the thread folder is not a directory".to_string());
        }
        parts.project = folder;
        Vec::new()
    } else {
        return Err("the MCP connection folder is invalid".to_string());
    };
    let server = build_server(&parts, handle);
    server
        .serve_rw(
            Prefixed {
                head: replay,
                pos: 0,
                inner: reader,
            },
            write,
        )
        .await
        .map_err(|error| error.to_string())
}

async fn read_first_line<R>(reader: &mut R) -> Result<String, String>
where
    R: tokio::io::AsyncBufRead + Unpin,
{
    use tokio::io::AsyncBufReadExt;
    let mut line = Vec::new();
    loop {
        let buf = reader.fill_buf().await.map_err(|error| error.to_string())?;
        if buf.is_empty() {
            return Err("the MCP connection closed".to_string());
        }
        if let Some(end) = buf.iter().position(|byte| *byte == b'\n') {
            line.extend_from_slice(&buf[..=end]);
            reader.consume(end + 1);
            break;
        }
        line.extend_from_slice(buf);
        let taken = buf.len();
        reader.consume(taken);
        if line.len() > MAX_FRAME_BYTES {
            return Err("the MCP connection line is too long".to_string());
        }
    }
    if line.len() > MAX_FRAME_BYTES {
        return Err("the MCP connection line is too long".to_string());
    }
    String::from_utf8(line).map_err(|_| "the MCP connection line is not text".to_string())
}

struct Prefixed<R> {
    head: Vec<u8>,
    pos: usize,
    inner: R,
}

impl<R> tokio::io::AsyncRead for Prefixed<R>
where
    R: tokio::io::AsyncRead + Unpin,
{
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        if self.pos < self.head.len() {
            let start = self.pos;
            let n = (self.head.len() - start).min(buf.remaining());
            buf.put_slice(&self.head[start..start + n]);
            self.pos += n;
            return std::task::Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

fn build_server(parts: &McpParts, handle: Handle) -> ToolServer {
    let mut server = ToolServer::new("mancer");
    for tool in TOOLS {
        let parts = parts.clone();
        let tool_name = tool.name.to_string();
        let rt_handle = handle.clone();
        server = server.tool(ToolDef {
            name: tool.name.to_string(),
            description: tool.description.to_string(),
            input_schema: schema(tool),
            call: Arc::new(move |args| {
                block_on_safe(&rt_handle, dispatch_async(&parts, &tool_name, &args))
            }),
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
        let mut property = serde_json::json!({ "type": kind });
        if let Some(description) = field_description(tool.name, field.name) {
            property["description"] = Value::String(description.to_string());
        }
        properties.insert(field.name.to_string(), property);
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

fn field_description(tool: &str, field: &str) -> Option<&'static str> {
    match (tool, field) {
        ("services", "id") => Some(
            "Service id from status, for example local/api. Required for logs, stop, restart, persist, and delete.",
        ),
        ("services", "name") => Some("Service name for start."),
        ("services", "project") => {
            Some("Directory the command runs in. A relative path is the thread folder.")
        }
        ("services", "run") => Some(
            "Program and arguments for start. Write ${port} where the process must bind. The desk replaces ${port} with the assigned port. Do not write $PORT.",
        ),
        ("automations", "agent") => {
            Some("Owner name written on the job file. remove must pass this same agent.")
        }
        ("automations", "target") => Some(
            "Agent that runs the prompt: mine, chief, an agent name, or bot:<id>. Omit this to use agent.",
        ),
        ("automations", "kind") => Some("schedule or event."),
        ("automations", "when") => {
            Some("Schedule text when kind is schedule. Event name when kind is event.")
        }
        ("automations", "worktree") => Some("True runs the prompt in a worktree."),
        _ => None,
    }
}

async fn dispatch_async(parts: &McpParts, name: &str, args: &Value) -> Result<Value, String> {
    match name {
        "services" => service_action(parts, args).await,
        "automations" => automation_action(parts, args).await,
        "sessions" => session_action(parts, args).await,
        "reviews" => review_action(parts, args).await,
        _ => Err(format!("unknown tool {name}")),
    }
}

/// Resolve a service project against the thread folder.
///
/// A relative path uses `base`. An absolute path stays absolute. The result is
/// canonical, so a later spawn does not depend on the daemon working directory.
fn service_project(base: &Path, project: &str) -> Result<PathBuf, String> {
    if project.is_empty() || project.len() > 512 || project.contains('\0') {
        return Err("invalid project".to_string());
    }
    let raw = PathBuf::from(project);
    let joined = if raw.is_absolute() {
        raw
    } else {
        base.join(raw)
    };
    let real = std::fs::canonicalize(&joined)
        .map_err(|_| "the project directory does not exist".to_string())?;
    if !real.is_dir() {
        return Err("the project path is not a directory".to_string());
    }
    Ok(real)
}

async fn service_action(parts: &McpParts, args: &Value) -> Result<Value, String> {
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
            let project_path = service_project(&parts.project, &project)?;
            shell_not_denied(&parts.lua, &project_path, &run)?;
            require_named(
                parts.sessions.as_ref(),
                &parts.lua,
                &project_path,
                "services.start",
                &format!("services.start: {run}"),
            )
            .await?;
            let result = services::run(
                &parts.services,
                &parts.lua,
                ServiceOp::Start {
                    session_id: "mcp".to_string(),
                    name: service.clone(),
                    project: project_path.display().to_string(),
                    run,
                },
            );
            let result = match result {
                Ok(started) => {
                    let id = started
                        .get("id")
                        .and_then(Value::as_str)
                        .ok_or_else(|| "start returned no service id".to_string())?;
                    settled_service(parts, id).await
                }
                Err(error) => Err(error),
            };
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
            )
            .await?;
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
            )
            .await?;
            let result =
                match services::run(&parts.services, &parts.lua, ServiceOp::Restart(id.clone())) {
                    Ok(_) => settled_service(parts, &id).await,
                    Err(error) => Err(error),
                };
            wrote(parts, "services.restart", &id, result)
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
            )
            .await?;
            wrote(
                parts,
                "services.persist",
                &id,
                services::run(&parts.services, &parts.lua, ServiceOp::Persist(id.clone())),
            )
        }
        "delete" => {
            let id = text(args, "id")?;
            require_allow(
                parts.sessions.as_ref(),
                &parts.lua,
                &parts.project,
                ToolKind::Execute,
                Some("services.delete"),
                &[],
            )
            .await?;
            wrote(
                parts,
                "services.delete",
                &id,
                services::run(&parts.services, &parts.lua, ServiceOp::Delete(id.clone())),
            )
        }
        other => Err(format!("unknown action {other}")),
    }
}

async fn automation_action(parts: &McpParts, args: &Value) -> Result<Value, String> {
    match text(args, "action")?.as_str() {
        "save" => {
            require_allow(
                parts.sessions.as_ref(),
                &parts.lua,
                &parts.project,
                ToolKind::Execute,
                Some("automations.save"),
                &[],
            )
            .await?;
            let caller = text(args, "agent")?;
            let target = match args.get("target").and_then(Value::as_str) {
                Some(explicit) if !explicit.is_empty() => explicit.to_string(),
                _ => caller.clone(),
            };
            parts.jobs.save_agent(
                &parts.lua,
                &AgentDraft {
                    name: text(args, "name")?,
                    kind: text(args, "kind")?,
                    when: text(args, "when")?,
                    prompt: body(args, "prompt")?,
                    project: text(args, "project")?,
                    agent: caller,
                    target_agent: target,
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
            )
            .await?;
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
            )
            .await?;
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
            )
            .await?;
            parts.jobs.resume_all();
            parts.jobs.audit("guard.resume", "all", true)?;
            Ok(serde_json::json!({}))
        }
        other => Err(format!("unknown action {other}")),
    }
}

async fn session_action(parts: &McpParts, args: &Value) -> Result<Value, String> {
    match text(args, "action")?.as_str() {
        "list" => parts.sessions.list_threads().await,
        "open" => parts.sessions.open_thread(Some(text(args, "id")?)).await,
        "prompt" => {
            require_allow(
                parts.sessions.as_ref(),
                &parts.lua,
                &parts.project,
                ToolKind::Execute,
                Some("sessions.prompt"),
                &[],
            )
            .await?;
            let out = parts
                .sessions
                .prompt(&body(args, "text")?, false, false, None)
                .await;
            noted(parts, "sessions.prompt", out)
        }
        "delegate" => {
            require_allow(
                parts.sessions.as_ref(),
                &parts.lua,
                &parts.project,
                ToolKind::Execute,
                Some("sessions.delegate"),
                &[],
            )
            .await?;
            let thread_id = optional_text(args, "thread_id")?;
            let worktree = flag(args, "worktree")?;
            if thread_id.is_some() && worktree {
                return Err("worktree applies only to a new thread".to_string());
            }
            let out = parts
                .sessions
                .prompt(
                    &body(args, "prompt")?,
                    thread_id.is_none(),
                    worktree,
                    thread_id.as_deref(),
                )
                .await;
            noted(parts, "sessions.delegate", out)
        }
        other => Err(format!("unknown action {other}")),
    }
}

fn noted(parts: &McpParts, tool: &str, result: Result<Value, String>) -> Result<Value, String> {
    let ok = result.is_ok();
    let _ = parts.jobs.audit(tool, "session", ok);
    result
}

/// How long start waits for a service to leave starting or backing off.
const START_WAIT: std::time::Duration = std::time::Duration::from_secs(8);
const START_LOG_BYTES: usize = 2_000;

/// Wait until the service leaves starting, then report the state and the port.
async fn settled_service(parts: &McpParts, id: &str) -> Result<Value, String> {
    let deadline = tokio::time::Instant::now() + START_WAIT;
    let mut status = service_row(parts, id)?;
    let mut listening;
    loop {
        while matches!(
            status.state,
            mancer_services::State::Starting | mancer_services::State::BackingOff
        ) && tokio::time::Instant::now() < deadline
        {
            tokio::time::sleep(std::time::Duration::from_millis(40)).await;
            status = service_row(parts, id)?;
        }
        listening = port_listening(status.port).await;
        if status.state != mancer_services::State::Running || listening {
            break;
        }
        let listen_deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut left_running = false;
        while !listening
            && status.state == mancer_services::State::Running
            && tokio::time::Instant::now() < listen_deadline
            && tokio::time::Instant::now() < deadline
        {
            tokio::time::sleep(std::time::Duration::from_millis(40)).await;
            status = service_row(parts, id)?;
            listening = port_listening(status.port).await;
            left_running = status.state != mancer_services::State::Running;
        }
        if !left_running || tokio::time::Instant::now() >= deadline {
            break;
        }
    }
    status = service_row(parts, id)?;
    listening = port_listening(status.port).await;
    let logs = parts
        .services
        .supervisor
        .logs(id)
        .map_err(|error| error.to_string())?;
    let mut row = services::status_value(&status);
    let Some(object) = row.as_object_mut() else {
        return Err("service status was not an object".to_string());
    };
    object.insert("listening".to_string(), Value::Bool(listening));
    if status.state != mancer_services::State::Running || !listening {
        object.insert("logs".to_string(), Value::String(tail_logs(&logs)));
    }
    Ok(row)
}

fn service_row(parts: &McpParts, id: &str) -> Result<mancer_services::Status, String> {
    parts
        .services
        .supervisor
        .list()
        .into_iter()
        .find(|status| status.id == id)
        .ok_or_else(|| "unknown service".to_string())
}

async fn port_listening(port: u16) -> bool {
    let connect = tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port));
    matches!(
        tokio::time::timeout(std::time::Duration::from_millis(300), connect).await,
        Ok(Ok(_))
    )
}

fn tail_logs(logs: &str) -> String {
    if logs.len() <= START_LOG_BYTES {
        return logs.to_string();
    }
    let mut start = logs.len() - START_LOG_BYTES;
    while start < logs.len() && !logs.is_char_boundary(start) {
        start += 1;
    }
    logs[start..].to_string()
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

async fn review_action(parts: &McpParts, args: &Value) -> Result<Value, String> {
    match text(args, "action")?.as_str() {
        "list" => review::run(&parts.project, ReviewOp::List),
        "diff" => {
            if !parts.services.reviews_enabled() {
                return Err("reviews are off".to_string());
            }
            review::run(&parts.project, ReviewOp::Diff(text(args, "id")?))
        }
        "open" => {
            if !parts.services.reviews_enabled() {
                return Err("reviews are off".to_string());
            }
            require_allow(
                parts.sessions.as_ref(),
                &parts.lua,
                &parts.project,
                ToolKind::Execute,
                Some("reviews.open"),
                &[],
            )
            .await?;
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
            let _ = parts.jobs.emit_event(
                &parts.lua,
                "review.opened",
                &mancer_lua::EventPayload {
                    review_id: id.clone(),
                    source: "mcp".to_string(),
                    ..mancer_lua::EventPayload::default()
                },
            );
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

fn optional_text(args: &Value, key: &str) -> Result<Option<String>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => {
            let trimmed = value.trim();
            if trimmed.is_empty() || trimmed.contains(['\n', '\r', '\0']) {
                return Err(format!("invalid {key}"));
            }
            Ok(Some(trimmed.to_string()))
        }
        Some(_) => Err(format!("invalid {key}")),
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
    use tokio_util::sync::CancellationToken;

    use super::{
        BoxDeskFuture, McpParts, SessionDesk, TOOLS, automation_action, require_allow,
        review_action, schema, service_action, session_action, start,
    };
    use crate::jobs::JobHost;
    use crate::services::ServiceHost;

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

    #[test]
    fn the_catalog_is_four_action_tools() -> TestResult {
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
            .ok_or_else(|| "missing reviews".to_string())?;
        assert_eq!(reviews.actions, ["list", "open", "diff"]);
        let sessions = TOOLS
            .iter()
            .find(|tool| tool.name == "sessions")
            .ok_or_else(|| "missing sessions".to_string())?;
        let map = schema(sessions);
        assert_eq!(map["properties"]["worktree"]["type"], "boolean");
        let services = TOOLS
            .iter()
            .find(|tool| tool.name == "services")
            .ok_or_else(|| "missing services".to_string())?;
        let map = schema(services);
        let run = map["properties"]["run"]["description"]
            .as_str()
            .ok_or_else(|| "missing run description".to_string())?;
        assert!(run.contains("${port}"));
        assert!(services.description.contains("Do not write $PORT."));
        assert!(
            services
                .description
                .contains("automations/agent/<name>.lua")
        );
        let automations = TOOLS
            .iter()
            .find(|tool| tool.name == "automations")
            .ok_or_else(|| "missing automations".to_string())?;
        let map = schema(automations);
        let agent = map["properties"]["agent"]["description"]
            .as_str()
            .ok_or_else(|| "missing agent description".to_string())?;
        let target = map["properties"]["target"]["description"]
            .as_str()
            .ok_or_else(|| "missing target description".to_string())?;
        assert!(agent.contains("Owner name"));
        assert!(target.contains("mine, chief"));
        Ok(())
    }

    #[test]
    fn services_start_and_sessions_prompt_ask() -> TestResult {
        let rt = build_rt()?;
        let runtime = mancer_lua::Runtime::open(None, Arc::new(InMemoryStore::default()))
            .map_err(|err| err.to_string())?;
        let project = std::env::temp_dir();
        let desk = Prompt::deny();
        rt.block_on(async {
            let s = require_allow(
                &desk,
                &runtime,
                &project,
                ToolKind::Execute,
                Some("sleep 1"),
                &[],
            )
            .await;
            assert!(s.is_err());
            let p = require_allow(
                &desk,
                &runtime,
                &project,
                ToolKind::Execute,
                Some("sessions.prompt"),
                &[],
            )
            .await;
            assert!(p.is_err());
            let o = require_allow(
                &desk,
                &runtime,
                &project,
                ToolKind::Execute,
                Some("reviews.open"),
                &[],
            )
            .await;
            assert!(o.is_err());
        });
        assert_eq!(desk.asks.load(Ordering::SeqCst), 3);
        Ok(())
    }

    #[test]
    fn stop_pause_resume_and_service_start_ask() -> TestResult {
        let rt = build_rt()?;
        let lua = mancer_lua::Runtime::open(None, Arc::new(InMemoryStore::default()))
            .map_err(|err| err.to_string())?;
        let jobs = Arc::new(JobHost::open(&lua, None)?);
        let services = rt.block_on(async { ServiceHost::new(Supervisor::attach(), None) });
        let desk = Arc::new(Prompt::deny());
        let project = std::env::temp_dir();
        let parts = McpParts {
            jobs,
            services,
            lua: Arc::new(lua),
            sessions: desk.clone(),
            project: project.clone(),
        };
        rt.block_on(async {
            assert!(
                service_action(
                    &parts,
                    &serde_json::json!({ "action": "stop", "id": "svc" })
                )
                .await
                .is_err()
            );
            assert!(
                service_action(
                    &parts,
                    &serde_json::json!({ "action": "delete", "id": "svc" })
                )
                .await
                .is_err()
            );
            assert!(
                automation_action(&parts, &serde_json::json!({ "action": "pause" }))
                    .await
                    .is_err()
            );
            assert!(
                automation_action(&parts, &serde_json::json!({ "action": "resume" }))
                    .await
                    .is_err()
            );
            assert!(
                service_action(
                    &parts,
                    &serde_json::json!({
                        "action": "start",
                        "name": "hello",
                        "project": project.display().to_string(),
                        "run": "cargo test"
                    }),
                )
                .await
                .is_err()
            );
        });
        assert_eq!(desk.asks.load(Ordering::SeqCst), 5);
        assert_eq!(
            desk.shown
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .as_str(),
            "services.start: cargo test"
        );
        desk.allow.store(true, Ordering::SeqCst);
        let before = desk.asks.load(Ordering::SeqCst);
        rt.block_on(async {
            let blocked = service_action(
                &parts,
                &serde_json::json!({
                    "action": "start",
                    "name": "hello",
                    "project": project.display().to_string(),
                    "run": "rm -rf /tmp/mancer-nope"
                }),
            )
            .await;
            assert!(blocked.is_err());
        });
        assert_eq!(desk.asks.load(Ordering::SeqCst), before);
        Ok(())
    }

    #[test]
    fn allow_and_deny_skip_the_dialog() -> TestResult {
        let rt = build_rt()?;
        let project = std::env::temp_dir();
        let desk = Prompt::deny();
        let allow = lua_with(
            "mancer.permissions({ preset = \"trusting\", fallback = \"deny\" })\n",
            "allow",
        )?;
        rt.block_on(require_allow(
            &desk,
            &allow.runtime,
            &project,
            ToolKind::Execute,
            Some("reviews.open"),
            &[],
        ))?;
        assert_eq!(desk.asks.load(Ordering::SeqCst), 0);
        let deny = lua_with("mancer.permissions({ fallback = \"deny\" })\n", "deny")?;
        let denied = rt.block_on(require_allow(
            &desk,
            &deny.runtime,
            &project,
            ToolKind::Execute,
            Some("reviews.open"),
            &[],
        ));
        assert!(denied.is_err());
        assert_eq!(desk.asks.load(Ordering::SeqCst), 0);
        let _ = std::fs::remove_dir_all(&allow.dir);
        let _ = std::fs::remove_dir_all(&deny.dir);
        Ok(())
    }

    #[test]
    fn two_clients_call_a_tool_at_the_same_time() -> TestResult {
        let rt = build_rt()?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("mancer-mcp-{}-{stamp}", std::process::id()));
        let socket = dir.join("mcp.sock");
        let cancel = CancellationToken::new();
        let gate = Arc::new(Gate {
            entered: AtomicUsize::new(0),
            release: AtomicBool::new(false),
        });
        let lua = mancer_lua::Runtime::open(None, Arc::new(InMemoryStore::default()))
            .map_err(|err| err.to_string())?;
        let jobs = Arc::new(JobHost::open(&lua, None)?);
        let services = rt.block_on(async { ServiceHost::new(Supervisor::attach(), None) });
        let handle = start(
            socket.clone(),
            cancel.clone(),
            rt.handle(),
            McpParts {
                jobs,
                services,
                lua: Arc::new(lua),
                sessions: gate.clone(),
                project: PathBuf::from("/tmp"),
            },
        )
        .map_err(|err| err.to_string())?;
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
        let left = left.join().map_err(|_| "left panicked".to_string())??;
        let right = right.join().map_err(|_| "right panicked".to_string())??;
        cancel.cancel();
        let _ = rt.block_on(handle);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(both, "one client blocked the other");
        assert!(tool_ok(&left), "{left}");
        assert!(tool_ok(&right), "{right}");
        Ok(())
    }

    #[test]
    fn a_relative_project_starts_in_the_thread_folder() -> TestResult {
        let _guard = service_start_lock();
        let rt = build_rt()?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("mancer-mcp-folder-{}-{stamp}", std::process::id()));
        let thread = dir.join("thread");
        let daemon = dir.join("daemon");
        std::fs::create_dir_all(&thread).map_err(|err| err.to_string())?;
        std::fs::create_dir_all(&daemon).map_err(|err| err.to_string())?;
        std::fs::write(thread.join("marker"), b"here").map_err(|err| err.to_string())?;
        let script = thread.join("hold");
        std::fs::write(
            &script,
            "#!/bin/sh\nif [ -f marker ]; then echo started; fi\nsleep 30\n",
        )
        .map_err(|err| err.to_string())?;
        let mut permissions = std::fs::metadata(&script)
            .map_err(|err| err.to_string())?
            .permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o700);
        std::fs::set_permissions(&script, permissions).map_err(|err| err.to_string())?;
        let config = dir.join("config");
        std::fs::create_dir_all(&config).map_err(|err| err.to_string())?;
        std::fs::write(
            config.join("config.lua"),
            "mancer.permissions({\n  rules = {\n    { kind = \"execute\", decide = \"allow\" },\n  },\n  fallback = \"deny\",\n})\n",
        )
        .map_err(|err| err.to_string())?;
        let lua = mancer_lua::Runtime::open(Some(config), Arc::new(InMemoryStore::default()))
            .map_err(|err| err.to_string())?;
        let jobs = Arc::new(JobHost::open(&lua, None)?);
        let services = rt.block_on(async { ServiceHost::new(Supervisor::attach(), None) });
        let socket = dir.join("mcp.sock");
        let cancel = CancellationToken::new();
        let desk = Arc::new(Prompt::deny());
        desk.allow.store(true, Ordering::SeqCst);
        let handle = start(
            socket.clone(),
            cancel.clone(),
            rt.handle(),
            McpParts {
                jobs,
                services: services.clone(),
                lua: Arc::new(lua),
                sessions: desk,
                project: daemon,
            },
        )
        .map_err(|err| err.to_string())?;
        let thread = std::fs::canonicalize(&thread).map_err(|err| err.to_string())?;
        let script = std::fs::canonicalize(&script).map_err(|err| err.to_string())?;
        let started = call_start(&socket, &thread, &script);
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut logs = String::new();
        let mut state = String::from("missing");
        while Instant::now() < deadline {
            logs = services
                .supervisor
                .logs("local/folder-job")
                .unwrap_or_default();
            state = services
                .supervisor
                .list()
                .into_iter()
                .find(|status| status.id == "local/folder-job")
                .map(|status| status.state.as_str().to_string())
                .unwrap_or_else(|| "missing".to_string());
            if state == "running" && logs.contains("started") {
                break;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        let _ = services.supervisor.stop("local/folder-job");
        rt.block_on(services.supervisor.shutdown());
        cancel.cancel();
        let _ = rt.block_on(handle);
        let _ = std::fs::remove_dir_all(&dir);
        let reply = started?;
        if !reply.contains("folder-job") {
            return Err(reply);
        }
        if state != "running" || !logs.contains("started") {
            return Err(format!("state {state}, logs {logs}"));
        }
        Ok(())
    }

    #[test]
    fn start_returns_the_state_after_the_service_is_up() -> TestResult {
        let _guard = service_start_lock();
        let rt = build_rt()?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("mancer-mcp-ready-{}-{stamp}", std::process::id()));
        let thread = dir.join("thread");
        std::fs::create_dir_all(&thread).map_err(|err| err.to_string())?;
        let script = thread.join("hold");
        std::fs::write(&script, "#!/bin/sh\nsleep 30\n").map_err(|err| err.to_string())?;
        let mut permissions = std::fs::metadata(&script)
            .map_err(|err| err.to_string())?
            .permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o700);
        std::fs::set_permissions(&script, permissions).map_err(|err| err.to_string())?;
        let config = dir.join("config");
        std::fs::create_dir_all(&config).map_err(|err| err.to_string())?;
        std::fs::write(
            config.join("config.lua"),
            "mancer.permissions({\n  rules = {\n    { kind = \"execute\", decide = \"allow\" },\n  },\n  fallback = \"deny\",\n})\n",
        )
        .map_err(|err| err.to_string())?;
        let lua = mancer_lua::Runtime::open(Some(config), Arc::new(InMemoryStore::default()))
            .map_err(|err| err.to_string())?;
        let jobs = Arc::new(JobHost::open(&lua, None)?);
        let services = rt.block_on(async { ServiceHost::new(Supervisor::attach(), None) });
        let socket = dir.join("mcp.sock");
        let cancel = CancellationToken::new();
        let desk = Arc::new(Prompt::deny());
        desk.allow.store(true, Ordering::SeqCst);
        let handle = start(
            socket.clone(),
            cancel.clone(),
            rt.handle(),
            McpParts {
                jobs,
                services: services.clone(),
                lua: Arc::new(lua),
                sessions: desk,
                project: thread.clone(),
            },
        )
        .map_err(|err| err.to_string())?;
        let thread = std::fs::canonicalize(&thread).map_err(|err| err.to_string())?;
        let script = std::fs::canonicalize(&script).map_err(|err| err.to_string())?;
        let started = call_start(&socket, &thread, &script);
        let _ = services.supervisor.stop("local/folder-job");
        rt.block_on(services.supervisor.shutdown());
        cancel.cancel();
        let _ = rt.block_on(handle);
        let _ = std::fs::remove_dir_all(&dir);
        let reply = started?;
        let body = start_body(&reply)?;
        let state = body
            .get("state")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("start reply had no state: {reply}"))?;
        if state != "running" {
            return Err(format!("start returned {state}: {reply}"));
        }
        if body.get("listening").and_then(Value::as_bool).is_none() {
            return Err(format!("start did not report listening: {reply}"));
        }
        Ok(())
    }

    #[test]
    fn delete_removes_the_service_record() -> TestResult {
        let _guard = service_start_lock();
        let rt = build_rt()?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("mancer-mcp-delete-{}-{stamp}", std::process::id()));
        let thread = dir.join("thread");
        std::fs::create_dir_all(&thread).map_err(|err| err.to_string())?;
        let script = thread.join("hold");
        std::fs::write(&script, "#!/bin/sh\nsleep 30\n").map_err(|err| err.to_string())?;
        let mut permissions = std::fs::metadata(&script)
            .map_err(|err| err.to_string())?
            .permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o700);
        std::fs::set_permissions(&script, permissions).map_err(|err| err.to_string())?;
        let config = dir.join("config");
        std::fs::create_dir_all(&config).map_err(|err| err.to_string())?;
        std::fs::write(
            config.join("config.lua"),
            "mancer.permissions({\n  rules = {\n    { kind = \"execute\", decide = \"allow\" },\n  },\n  fallback = \"deny\",\n})\n",
        )
        .map_err(|err| err.to_string())?;
        let lua = mancer_lua::Runtime::open(Some(config), Arc::new(InMemoryStore::default()))
            .map_err(|err| err.to_string())?;
        let jobs = Arc::new(JobHost::open(&lua, None)?);
        let services = rt.block_on(async { ServiceHost::new(Supervisor::attach(), None) });
        let socket = dir.join("mcp.sock");
        let cancel = CancellationToken::new();
        let desk = Arc::new(Prompt::deny());
        desk.allow.store(true, Ordering::SeqCst);
        let handle = start(
            socket.clone(),
            cancel.clone(),
            rt.handle(),
            McpParts {
                jobs,
                services: services.clone(),
                lua: Arc::new(lua),
                sessions: desk,
                project: thread.clone(),
            },
        )
        .map_err(|err| err.to_string())?;
        let thread = std::fs::canonicalize(&thread).map_err(|err| err.to_string())?;
        let script = std::fs::canonicalize(&script).map_err(|err| err.to_string())?;
        let started = call_start(&socket, &thread, &script);
        let deleted = started.as_ref().ok().map(|_| {
            call_service(
                &socket,
                &thread,
                r#"{"action":"delete","id":"local/folder-job"}"#,
            )
        });
        let listed = call_service(&socket, &thread, r#"{"action":"status"}"#);
        let kept = services
            .supervisor
            .list()
            .iter()
            .any(|status| status.id == "local/folder-job");
        rt.block_on(services.supervisor.shutdown());
        cancel.cancel();
        let _ = rt.block_on(handle);
        let _ = std::fs::remove_dir_all(&dir);
        let start_reply = started?;
        let start = start_body(&start_reply)?;
        if start.get("state").and_then(Value::as_str) != Some("running") {
            return Err(format!("start was not running: {start_reply}"));
        }
        let delete_reply = deleted.ok_or_else(|| "delete was not called".to_string())??;
        let deleted = start_body(&delete_reply)?;
        let empty = deleted
            .get("services")
            .and_then(Value::as_array)
            .is_some_and(|rows| rows.is_empty());
        if !empty {
            return Err(format!("delete left a record: {delete_reply}"));
        }
        let status_reply = listed?;
        let status = start_body(&status_reply)?;
        let gone = status
            .get("services")
            .and_then(Value::as_array)
            .is_some_and(|rows| rows.is_empty());
        if !gone || kept {
            return Err(format!("status still lists the service: {status_reply}"));
        }
        Ok(())
    }

    #[test]
    fn start_reports_listening_when_the_command_binds_the_assigned_port() -> TestResult {
        let _guard = service_start_lock();
        let rt = build_rt()?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("mancer-mcp-listen-{}-{stamp}", std::process::id()));
        let thread = dir.join("thread");
        std::fs::create_dir_all(&thread).map_err(|err| err.to_string())?;
        let script = thread.join("listen");
        std::fs::write(
            &script,
            "#!/bin/sh\npython3 -c 'import os,socket,time\ns=socket.socket()\ns.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)\ns.bind((\"127.0.0.1\", int(os.environ[\"PORT\"])))\ns.listen()\ntime.sleep(30)'\n",
        )
        .map_err(|err| err.to_string())?;
        let mut permissions = std::fs::metadata(&script)
            .map_err(|err| err.to_string())?
            .permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o700);
        std::fs::set_permissions(&script, permissions).map_err(|err| err.to_string())?;
        let config = dir.join("config");
        std::fs::create_dir_all(&config).map_err(|err| err.to_string())?;
        std::fs::write(
            config.join("config.lua"),
            "mancer.permissions({\n  rules = {\n    { kind = \"execute\", decide = \"allow\" },\n  },\n  fallback = \"deny\",\n})\n",
        )
        .map_err(|err| err.to_string())?;
        let lua = mancer_lua::Runtime::open(Some(config), Arc::new(InMemoryStore::default()))
            .map_err(|err| err.to_string())?;
        let jobs = Arc::new(JobHost::open(&lua, None)?);
        let services = rt.block_on(async { ServiceHost::new(Supervisor::attach(), None) });
        let socket = dir.join("mcp.sock");
        let cancel = CancellationToken::new();
        let desk = Arc::new(Prompt::deny());
        desk.allow.store(true, Ordering::SeqCst);
        let handle = start(
            socket.clone(),
            cancel.clone(),
            rt.handle(),
            McpParts {
                jobs,
                services: services.clone(),
                lua: Arc::new(lua),
                sessions: desk,
                project: thread.clone(),
            },
        )
        .map_err(|err| err.to_string())?;
        let thread = std::fs::canonicalize(&thread).map_err(|err| err.to_string())?;
        let script = std::fs::canonicalize(&script).map_err(|err| err.to_string())?;
        let started = call_start(&socket, &thread, &script);
        let _ = services.supervisor.stop("local/folder-job");
        rt.block_on(services.supervisor.shutdown());
        cancel.cancel();
        let _ = rt.block_on(handle);
        let _ = std::fs::remove_dir_all(&dir);
        let reply = started?;
        let body = start_body(&reply)?;
        if body.get("state").and_then(Value::as_str) != Some("running") {
            return Err(format!("start was not running: {reply}"));
        }
        if body.get("listening") != Some(&Value::Bool(true)) {
            return Err(format!("start did not report the open port: {reply}"));
        }
        Ok(())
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

    #[test]
    fn delegate_forwards_the_worktree_flag() -> TestResult {
        let rt = build_rt()?;
        let (parts, recall, dir) = allowed_parts("delegate", &rt)?;
        let missing = rt.block_on(session_action(
            &parts,
            &serde_json::json!({ "action": "delegate", "prompt": "fix the export" }),
        ))?;
        assert_eq!(missing["ok"], true);
        assert!(recall.fresh.load(Ordering::SeqCst));
        assert!(!recall.worktree.load(Ordering::SeqCst));
        rt.block_on(session_action(
            &parts,
            &serde_json::json!({
                "action": "delegate",
                "prompt": "fix the export",
                "worktree": true
            }),
        ))?;
        assert!(recall.worktree.load(Ordering::SeqCst));
        rt.block_on(session_action(
            &parts,
            &serde_json::json!({
                "action": "delegate",
                "prompt": "status",
                "thread_id": "18ec87abab4ea211"
            }),
        ))?;
        assert!(!recall.fresh.load(Ordering::SeqCst));
        assert_eq!(
            recall
                .thread_id
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .as_str(),
            "18ec87abab4ea211"
        );
        let mixed = rt.block_on(session_action(
            &parts,
            &serde_json::json!({
                "action": "delegate",
                "prompt": "status",
                "thread_id": "18ec87abab4ea211",
                "worktree": true
            }),
        ));
        assert!(mixed.is_err());
        let bad = rt.block_on(session_action(
            &parts,
            &serde_json::json!({
                "action": "delegate",
                "prompt": "fix the export",
                "worktree": "yes"
            }),
        ));
        assert!(bad.is_err());
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&parts.project);
        Ok(())
    }

    #[test]
    fn reviews_open_audits_and_notifies() -> TestResult {
        let rt = build_rt()?;
        let (parts, recall, dir) = allowed_parts("reviews", &rt)?;
        let denied = rt.block_on(review_action(
            &McpParts {
                lua: Arc::new(
                    mancer_lua::Runtime::open(None, Arc::new(InMemoryStore::default()))
                        .map_err(|err| err.to_string())?,
                ),
                ..parts.clone()
            },
            &serde_json::json!({ "action": "open" }),
        ));
        assert!(denied.is_err());
        let opened = rt.block_on(review_action(
            &parts,
            &serde_json::json!({ "action": "open" }),
        ))?;
        let id = opened["id"]
            .as_str()
            .ok_or_else(|| "missing id".to_string())?;
        assert!(!id.is_empty());
        assert_eq!(opened["branch"], "mancer/task");
        assert_eq!(
            recall
                .review
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .as_str(),
            id
        );
        let audit = std::fs::read_to_string(dir.join("automations").join("audit.log"))
            .map_err(|err| err.to_string())?;
        assert!(audit.contains("reviews.open"));
        assert!(audit.contains(id));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&parts.project);
        Ok(())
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
        let runtime =
            mancer_lua::Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()))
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
}
