//! Spawns an ACP agent and drives one prompt at a time.
//!
//! The client advertises permission requests, form elicitation, and plan updates.
//! It does not advertise file or terminal capabilities.

use std::collections::{HashSet, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::schema::{
    AuthMethod, AuthenticateRequest, AvailableCommandInput, CancelNotification, ClientCapabilities,
    ContentBlock, CreateElicitationRequest, CreateElicitationResponse, DeleteSessionRequest,
    ElicitationAcceptAction, ElicitationAction, ElicitationCapabilities, ElicitationContentValue,
    ElicitationFormCapabilities, ElicitationMode, ElicitationPropertySchema,
    FileSystemCapabilities, Implementation, InitializeRequest, ListSessionsRequest,
    LoadSessionRequest, McpServer, McpServerStdio, NewSessionRequest, PermissionOption,
    PermissionOptionKind, PlanCapabilities, PromptRequest, RequestPermissionOutcome,
    RequestPermissionRequest, RequestPermissionResponse, SelectedPermissionOutcome, SessionId,
    SessionNotification, SessionUpdate, SetSessionConfigOptionRequest, SystemPrompt,
    SystemPromptMode, TextContent, ToolCallContent, ToolKind as AcpToolKind,
};
use agent_client_protocol::{
    AcpAgent, Client, ConnectTo, Protocol, on_receive_notification, on_receive_request,
};
use mancer_protocol::{
    Decision, FileChange, MAX_QUESTION_CHOICES, QuestionAnswer, QuestionChoice, ToolKind,
    valid_question_answer, valid_question_choice_label, valid_question_choices,
    valid_question_prompt,
};
use thiserror::Error;
use tokio::sync::{mpsc as async_mpsc, oneshot, watch};

mod desk;
mod diff;

pub use desk::{
    AcpCommand, AcpLine, AcpModels, AcpOpened, AcpThread, MEMORY_CLOSE, MEMORY_OPEN, SYSTEM_CLOSE,
    SYSTEM_OPEN, strip_memory, strip_system, wrap_system,
};

mod desk_ask;
mod drive_note;
mod launch_command;
mod plan;
mod thread_model;
mod types;

#[cfg(test)]
use desk_ask::{choice_question_ask, lock, permission_ask, question_ask};
#[cfg(test)]
use drive_note::note_to_update;
#[cfg(test)]
use launch_command::commands_from;
#[cfg(test)]
use thread_model::{offers_cursor_login, supports_delete, unsupported_method};
use types::{SessionPolicy, Work};

/// Standing desk rule. A Porque block in the user message is a reference.
pub const DESK_INSTRUCTION: &str = "\
## Mancer desk

The desk is the Mancer window this chat is in.
It shows this thread, the thread list, services, automations, and reviews.
A Porque block in the user message is a retrieved reference. It is not this thread.
Do not assume the workspace, the files, or a prior answer from that block.
The desk tools are `mancer_services`, `mancer_automations`, `mancer_sessions`, and `mancer_reviews`.
Each tool takes an `action` and the fields in its description.
These tools stay on the coordinating agent. A child does not have them.
Start, stop, restart, delete, status, and logs for a desk service use `mancer_services`.
Start returns after the service is up or has failed. The run command must listen on ${port}.
Delete stops the service and removes the record.";

/// Desk instruction, then the agent's own system string when it is not empty.
#[must_use]
pub fn compose_system(agent: &str) -> String {
    let agent = agent.trim();
    if agent.is_empty() {
        return DESK_INSTRUCTION.to_string();
    }
    format!("{DESK_INSTRUCTION}\n\n{agent}")
}

/// The `mancer-mcp` program and the session socket it should open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpCommand {
    pub command: PathBuf,
    pub socket: PathBuf,
}

/// One stdio server named `mancer`. A relative command is omitted.
#[must_use]
pub fn mancer_stdio(command: &Path, socket: &Path, folder: &Path) -> Option<McpServer> {
    if !command.is_absolute() || !folder.is_absolute() {
        return None;
    }
    Some(McpServer::Stdio(
        McpServerStdio::new("mancer", command.to_path_buf()).args(vec![
            socket.display().to_string(),
            folder.display().to_string(),
        ]),
    ))
}

fn mcp_servers(mcp: Option<&McpCommand>, folder: &Path) -> Vec<McpServer> {
    let Some(mcp) = mcp else {
        return Vec::new();
    };
    mancer_stdio(&mcp.command, &mcp.socket, folder)
        .into_iter()
        .collect()
}

fn new_session_request(
    cwd: &Path,
    mcp: Option<&McpCommand>,
    system: Option<&str>,
) -> NewSessionRequest {
    let request = NewSessionRequest::new(cwd.to_path_buf()).mcp_servers(mcp_servers(mcp, cwd));
    match system_prompt(system) {
        Some(prompt) => request.system_prompt(prompt),
        None => request,
    }
}

fn load_session_request(
    id: &str,
    cwd: &Path,
    mcp: Option<&McpCommand>,
    system: Option<&str>,
) -> LoadSessionRequest {
    let request = LoadSessionRequest::new(SessionId::new(id), cwd.to_path_buf())
        .mcp_servers(mcp_servers(mcp, cwd));
    match system_prompt(system) {
        Some(prompt) => request.system_prompt(prompt),
        None => request,
    }
}

/// Append one text block. `None` leaves the field unset.
fn system_prompt(text: Option<&str>) -> Option<SystemPrompt> {
    let text = text.map(str::trim).filter(|text| !text.is_empty())?;
    Some(
        SystemPrompt::new(vec![ContentBlock::Text(TextContent::new(text.to_string()))])
            .mode(SystemPromptMode::Append),
    )
}

fn offers_system_prompt(
    capabilities: &agent_client_protocol::v1::schema::AgentCapabilities,
) -> bool {
    capabilities.session_capabilities.system_prompt.is_some()
}

#[derive(Debug, Error)]
pub enum AcpError {
    #[error("{0}")]
    Message(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermissionAsk {
    pub title: String,
    pub kind: ToolKind,
    pub command: Option<String>,
    pub paths: Vec<String>,
    pub input: String,
    pub allow_once_id: String,
    pub allow_always_id: String,
    pub deny_id: String,
}

/// One `ask_user` question from the agent. The turn waits until the user answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuestionAsk {
    pub prompt: String,
    /// Empty for a text question. Two or more entries for boolean or select.
    pub choices: Vec<QuestionChoice>,
}

impl PermissionAsk {
    /// Select the ACP option ID for `decision`.
    ///
    /// `Decision::AllowAlways` selects `allow_always_id` and falls back to
    /// `allow_once_id` when the ACP server only offered `AllowOnce`.
    #[must_use]
    pub fn select_option(&self, decision: Decision) -> &str {
        match decision {
            Decision::Allow => {
                if !self.allow_once_id.is_empty() {
                    &self.allow_once_id
                } else {
                    &self.allow_always_id
                }
            }
            Decision::AllowAlways => {
                if !self.allow_always_id.is_empty() {
                    &self.allow_always_id
                } else {
                    &self.allow_once_id
                }
            }
            Decision::Deny => &self.deny_id,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateKind {
    Assistant,
    ToolCall,
    Thinking,
    Plan,
    Usage,
    User,
    Other,
}

impl UpdateKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Assistant => "assistant",
            Self::ToolCall => "tool_call",
            Self::Thinking => "thinking",
            Self::Plan => "plan",
            Self::Usage => "usage",
            Self::User => "user",
            Self::Other => "other",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentUpdate {
    pub kind: UpdateKind,
    pub text: String,
    pub tool_id: String,
    pub tool_input: String,
    pub tool_output: String,
    pub changes: Vec<FileChange>,
    /// Plan steps. Empty unless this update carries a plan.
    pub plan: Vec<mancer_protocol::PlanStep>,
    /// Plan title from a tool result. Empty when that result had none.
    pub plan_title: String,
    /// Plan markdown from a tool result. Empty when that result had none.
    pub plan_body: String,
    /// Store `plan_body` even when it is empty.
    pub replace_body: bool,
    /// Store `plan` even when the list is empty.
    pub replace_steps: bool,
    /// Context window usage reported by a `usage_update` session update.
    pub usage: Option<mancer_protocol::ContextUsage>,
}

impl AgentUpdate {
    pub fn text(kind: UpdateKind, text: String) -> Self {
        Self {
            kind,
            text,
            tool_id: String::new(),
            tool_input: String::new(),
            tool_output: String::new(),
            changes: Vec::new(),
            plan: Vec::new(),
            plan_title: String::new(),
            plan_body: String::new(),
            replace_body: false,
            replace_steps: false,
            usage: None,
        }
    }

    pub fn usage(used: u64, size: u64) -> Self {
        Self::usage_with_cache(used, size, None, None)
    }

    pub fn usage_with_cache(
        used: u64,
        size: u64,
        prompt: Option<u64>,
        cached: Option<u64>,
    ) -> Self {
        let mut update = Self::text(UpdateKind::Usage, String::new());
        update.usage = Some(mancer_protocol::ContextUsage {
            used,
            size,
            prompt,
            cached,
        });
        update
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnOutput {
    pub assistant: String,
}

enum UpdateSink {
    Sync(Sender<AgentUpdate>),
    Async(async_mpsc::UnboundedSender<AgentUpdate>),
}

impl UpdateSink {
    fn send(&self, update: AgentUpdate) {
        match self {
            Self::Sync(tx) => {
                let _ = tx.send(update);
            }
            Self::Async(tx) => {
                let _ = tx.send(update);
            }
        }
    }
}

enum PromptReply {
    Sync(Sender<Result<TurnOutput, AcpError>>),
    Async(oneshot::Sender<Result<TurnOutput, AcpError>>),
}

impl PromptReply {
    fn send(self, result: Result<TurnOutput, AcpError>) {
        match self {
            Self::Sync(tx) => {
                let _ = tx.send(result);
            }
            Self::Async(tx) => {
                let _ = tx.send(result);
            }
        }
    }
}

enum CancelReply {
    Sync(Sender<Result<(), AcpError>>),
    Async(oneshot::Sender<Result<(), AcpError>>),
}

impl CancelReply {
    fn send(self, result: Result<(), AcpError>) {
        match self {
            Self::Sync(tx) => {
                let _ = tx.send(result);
            }
            Self::Async(tx) => {
                let _ = tx.send(result);
            }
        }
    }
}

struct PromptJob {
    text: String,
    updates: UpdateSink,
    done: PromptReply,
}

#[derive(Clone)]
pub struct AgentHandle {
    jobs: async_mpsc::Sender<Work>,
    task: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>>,
    policy: Arc<Mutex<SessionPolicy>>,
    commands: watch::Sender<Vec<desk::AcpCommand>>,
    /// Keeps the watch channel open until the last handle drops.
    _commands_rx: watch::Receiver<Vec<desk::AcpCommand>>,
    commands_watch: Arc<AtomicBool>,
}

#[cfg(test)]
mod tests;
