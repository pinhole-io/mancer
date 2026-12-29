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

mod action;
mod mcp_serve;
mod service;
mod text_optional;

#[cfg(test)]
use action::{automation_action, review_action, service_action, session_action};
#[cfg(test)]
use mcp_serve::schema;
pub(crate) use text_optional::start;
use text_optional::text;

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

struct Prefixed<R> {
    head: Vec<u8>,
    pos: usize,
    inner: R,
}

#[cfg(test)]
mod tests;
