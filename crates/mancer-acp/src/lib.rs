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

enum Work {
    Prompt(PromptJob),
    Cancel {
        session_id: Option<String>,
        done: CancelReply,
    },
    Desk(desk::DeskJob),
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

impl Drop for AgentHandle {
    fn drop(&mut self) {
        if Arc::strong_count(&self.task) != 1 {
            return;
        }
        if let Some(task) = self
            .task
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .take()
        {
            task.abort();
        }
    }
}

impl AgentHandle {
    pub async fn launch<F, Q>(
        argv: Vec<String>,
        cwd: PathBuf,
        mcp: Option<McpCommand>,
        system: String,
        on_permission: F,
        on_question: Q,
    ) -> Result<Self, AcpError>
    where
        F: Fn(PermissionAsk) -> Decision + Send + Sync + 'static,
        Q: Fn(QuestionAsk) -> QuestionAnswer + Send + Sync + 'static,
    {
        if argv.is_empty() {
            return Err(AcpError::Message("the agent argv is empty".to_string()));
        }
        let agent =
            AcpAgent::from_args(argv).map_err(|error| AcpError::Message(error.to_string()))?;
        Self::launch_transport(agent, cwd, mcp, system, on_permission, on_question).await
    }

    async fn launch_transport<T, F, Q>(
        transport: T,
        cwd: PathBuf,
        mcp: Option<McpCommand>,
        system: String,
        on_permission: F,
        on_question: Q,
    ) -> Result<Self, AcpError>
    where
        T: ConnectTo<Client> + 'static,
        F: Fn(PermissionAsk) -> Decision + Send + Sync + 'static,
        Q: Fn(QuestionAsk) -> QuestionAnswer + Send + Sync + 'static,
    {
        let (jobs_tx, jobs_rx) = async_mpsc::channel::<Work>(32);
        let (ready_tx, ready_rx) = oneshot::channel();
        let ready = Arc::new(Mutex::new(Some(ready_tx)));
        let ready_task = Arc::clone(&ready);
        let policy = Arc::new(Mutex::new(SessionPolicy {
            system: String::new(),
            offers_system_prompt: false,
        }));
        let policy_task = Arc::clone(&policy);
        let (commands, commands_rx) = watch::channel(Vec::new());
        let commands_task = commands.clone();
        let task = tokio::spawn(async move {
            let result = drive(
                transport,
                DriveSpec {
                    cwd,
                    mcp,
                    system,
                    policy: policy_task,
                    commands: commands_task,
                },
                on_permission,
                on_question,
                jobs_rx,
                Arc::clone(&ready_task),
            )
            .await;
            if let Err(error) = result {
                send_ready(&ready_task, Err(error));
            }
        });
        let started = tokio::time::timeout(std::time::Duration::from_secs(30), ready_rx).await;
        match started {
            Ok(Ok(Ok(()))) => Ok(Self {
                jobs: jobs_tx,
                task: Arc::new(Mutex::new(Some(task))),
                policy,
                commands,
                _commands_rx: commands_rx,
                commands_watch: Arc::new(AtomicBool::new(false)),
            }),
            Ok(Ok(Err(error))) => {
                task.abort();
                Err(error)
            }
            Ok(Err(_)) => Err(AcpError::Message("the agent task stopped".to_string())),
            Err(_) => {
                task.abort();
                Err(AcpError::Message("the agent did not start".to_string()))
            }
        }
    }

    /// The agent did not advertise a system prompt, so the desk must prepend one.
    pub fn needs_system_fallback(&self) -> bool {
        let policy = lock(&self.policy);
        !policy.offers_system_prompt && !policy.system.is_empty()
    }

    pub fn system_text(&self) -> String {
        lock(&self.policy).system.clone()
    }

    /// Slash commands from the latest `available_commands_update`.
    pub fn commands(&self) -> Vec<desk::AcpCommand> {
        self.commands.borrow().clone()
    }

    /// Calls `on_change` with the current list, then with each later list.
    ///
    /// An empty list is included. The first call wins. Later calls do nothing.
    /// The task ends when the last handle drops.
    pub fn watch_commands<F>(&self, on_change: F)
    where
        F: Fn(Vec<desk::AcpCommand>) + Send + 'static,
    {
        if self.commands_watch.swap(true, Ordering::SeqCst) {
            return;
        }
        let mut updates = self.commands.subscribe();
        tokio::spawn(async move {
            let current = updates.borrow().clone();
            on_change(current);
            loop {
                if updates.changed().await.is_err() {
                    break;
                }
                let current = updates.borrow().clone();
                on_change(current);
            }
        });
    }

    pub fn prompt<F>(&self, text: &str, mut on_update: F) -> Result<TurnOutput, AcpError>
    where
        F: FnMut(AgentUpdate) + Send + 'static,
    {
        let (updates_tx, updates_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        self.jobs
            .blocking_send(Work::Prompt(PromptJob {
                text: text.to_string(),
                updates: UpdateSink::Sync(updates_tx),
                done: PromptReply::Sync(done_tx),
            }))
            .map_err(|_| AcpError::Message("the agent stopped".to_string()))?;
        let updates = std::thread::spawn(move || {
            while let Ok(update) = updates_rx.recv() {
                on_update(update);
            }
        });
        let result = done_rx
            .recv()
            .map_err(|_| AcpError::Message("the agent stopped during the turn".to_string()))?;
        let _ = updates.join();
        result
    }

    /// Run a prompt from an async task without blocking a Tokio worker thread.
    pub async fn prompt_async<F>(
        &self,
        text: &str,
        mut on_update: F,
    ) -> Result<TurnOutput, AcpError>
    where
        F: FnMut(AgentUpdate) + Send,
    {
        let (updates_tx, mut updates_rx) = async_mpsc::unbounded_channel();
        let (done_tx, done_rx) = oneshot::channel();
        self.jobs
            .send(Work::Prompt(PromptJob {
                text: text.to_string(),
                updates: UpdateSink::Async(updates_tx),
                done: PromptReply::Async(done_tx),
            }))
            .await
            .map_err(|_| AcpError::Message("the agent stopped".to_string()))?;
        while let Some(update) = updates_rx.recv().await {
            on_update(update);
        }
        done_rx
            .await
            .map_err(|_| AcpError::Message("the agent stopped during the turn".to_string()))?
    }

    /// Send an ACP `CancelNotification` immediately, even while a `PromptRequest` is in flight.
    ///
    /// When `session_id` is `None` or empty, cancels the active session on this handle.
    pub async fn cancel_turn(&self, session_id: Option<&str>) -> Result<(), AcpError> {
        let session_id = session_id.map(str::to_string).filter(|id| !id.is_empty());
        let (done_tx, done_rx) = oneshot::channel();
        self.jobs
            .send(Work::Cancel {
                session_id,
                done: CancelReply::Async(done_tx),
            })
            .await
            .map_err(|_| AcpError::Message("the agent stopped".to_string()))?;
        done_rx
            .await
            .map_err(|_| AcpError::Message("the agent stopped".to_string()))?
    }

    /// Synchronous counterpart to [`Self::cancel_turn`] for non-Tokio callers.
    pub fn cancel(&self, session_id: Option<&str>) -> Result<(), AcpError> {
        let session_id = session_id.map(str::to_string).filter(|id| !id.is_empty());
        let (done_tx, done_rx) = mpsc::channel();
        self.jobs
            .blocking_send(Work::Cancel {
                session_id,
                done: CancelReply::Sync(done_tx),
            })
            .map_err(|_| AcpError::Message("the agent stopped".to_string()))?;
        done_rx
            .recv()
            .map_err(|_| AcpError::Message("the agent stopped".to_string()))?
    }

    pub fn threads(&self) -> Result<Vec<AcpThread>, AcpError> {
        match self.desk(desk::DeskOp::Threads)? {
            desk::DeskOut::Threads(rows) => Ok(rows),
            _ => Err(AcpError::Message("the thread list was empty".to_string())),
        }
    }

    pub async fn threads_async(&self) -> Result<Vec<AcpThread>, AcpError> {
        match self.desk_async(desk::DeskOp::Threads).await? {
            desk::DeskOut::Threads(rows) => Ok(rows),
            _ => Err(AcpError::Message("the thread list was empty".to_string())),
        }
    }

    /// The open thread. Creates one when none is open.
    pub fn ensure_thread(&self) -> Result<String, AcpError> {
        match self.desk(desk::DeskOp::Ensure)? {
            desk::DeskOut::Thread(id) => Ok(id),
            _ => Err(AcpError::Message("the thread did not open".to_string())),
        }
    }

    pub async fn ensure_thread_async(&self) -> Result<String, AcpError> {
        match self.desk_async(desk::DeskOp::Ensure).await? {
            desk::DeskOut::Thread(id) => Ok(id),
            _ => Err(AcpError::Message("the thread did not open".to_string())),
        }
    }

    pub fn open(&self, id: Option<&str>, folder: &std::path::Path) -> Result<AcpOpened, AcpError> {
        let id = id.map(str::to_string).filter(|id| !id.is_empty());
        match self.desk(desk::DeskOp::Open {
            id,
            folder: folder.to_path_buf(),
        })? {
            desk::DeskOut::Opened(opened) => Ok(opened),
            _ => Err(AcpError::Message("the thread did not open".to_string())),
        }
    }

    pub async fn open_async(
        &self,
        id: Option<&str>,
        folder: &std::path::Path,
    ) -> Result<AcpOpened, AcpError> {
        let id = id.map(str::to_string).filter(|id| !id.is_empty());
        match self
            .desk_async(desk::DeskOp::Open {
                id,
                folder: folder.to_path_buf(),
            })
            .await?
        {
            desk::DeskOut::Opened(opened) => Ok(opened),
            _ => Err(AcpError::Message("the thread did not open".to_string())),
        }
    }

    pub fn models(&self) -> Result<AcpModels, AcpError> {
        match self.desk(desk::DeskOp::Models)? {
            desk::DeskOut::Models(models) => Ok(models),
            _ => Err(AcpError::Message("the model list was empty".to_string())),
        }
    }

    pub async fn models_async(&self) -> Result<AcpModels, AcpError> {
        match self.desk_async(desk::DeskOp::Models).await? {
            desk::DeskOut::Models(models) => Ok(models),
            _ => Err(AcpError::Message("the model list was empty".to_string())),
        }
    }

    pub fn set_model(&self, model: &str) -> Result<AcpModels, AcpError> {
        match self.desk(desk::DeskOp::Model(model.to_string()))? {
            desk::DeskOut::Models(models) => Ok(models),
            _ => Err(AcpError::Message("the model was not set".to_string())),
        }
    }

    pub async fn set_model_async(&self, model: &str) -> Result<AcpModels, AcpError> {
        match self
            .desk_async(desk::DeskOp::Model(model.to_string()))
            .await?
        {
            desk::DeskOut::Models(models) => Ok(models),
            _ => Err(AcpError::Message("the model was not set".to_string())),
        }
    }

    pub fn set_thinking(&self, level: &str) -> Result<(), AcpError> {
        match self.desk(desk::DeskOp::Thinking(level.to_string()))? {
            desk::DeskOut::Levels => Ok(()),
            _ => Err(AcpError::Message(
                "the thinking level was not set".to_string(),
            )),
        }
    }

    pub async fn set_thinking_async(&self, level: &str) -> Result<(), AcpError> {
        match self
            .desk_async(desk::DeskOp::Thinking(level.to_string()))
            .await?
        {
            desk::DeskOut::Levels => Ok(()),
            _ => Err(AcpError::Message(
                "the thinking level was not set".to_string(),
            )),
        }
    }

    pub fn delete(&self, id: &str) -> Result<Option<AcpOpened>, AcpError> {
        match self.desk(desk::DeskOp::Delete(id.to_string()))? {
            desk::DeskOut::MaybeOpened(opened) => Ok(opened),
            _ => Err(AcpError::Message("the thread was not deleted".to_string())),
        }
    }

    pub async fn delete_async(&self, id: &str) -> Result<Option<AcpOpened>, AcpError> {
        match self
            .desk_async(desk::DeskOp::Delete(id.to_string()))
            .await?
        {
            desk::DeskOut::MaybeOpened(opened) => Ok(opened),
            _ => Err(AcpError::Message("the thread was not deleted".to_string())),
        }
    }

    fn desk(&self, op: desk::DeskOp) -> Result<desk::DeskOut, AcpError> {
        let (done_tx, done_rx) = mpsc::channel();
        self.jobs
            .blocking_send(Work::Desk(desk::DeskJob {
                op,
                done: desk::DeskReply::Sync(done_tx),
            }))
            .map_err(|_| AcpError::Message("the agent stopped".to_string()))?;
        done_rx
            .recv()
            .map_err(|_| AcpError::Message("the agent stopped".to_string()))?
    }

    async fn desk_async(&self, op: desk::DeskOp) -> Result<desk::DeskOut, AcpError> {
        let (done_tx, done_rx) = oneshot::channel();
        self.jobs
            .send(Work::Desk(desk::DeskJob {
                op,
                done: desk::DeskReply::Async(done_tx),
            }))
            .await
            .map_err(|_| AcpError::Message("the agent stopped".to_string()))?;
        done_rx
            .await
            .map_err(|_| AcpError::Message("the agent stopped".to_string()))?
    }
}

type ReadySlot = Arc<Mutex<Option<oneshot::Sender<Result<(), AcpError>>>>>;

fn send_ready(slot: &ReadySlot, result: Result<(), AcpError>) {
    if let Some(sender) = slot
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .take()
    {
        let _ = sender.send(result);
    }
}

enum Feed {
    Idle,
    Prompt(UpdateSink),
    Capture,
}

struct FeedBox {
    mode: Feed,
    captured: Vec<AgentUpdate>,
}

struct OpenSession {
    id: Option<SessionId>,
    options: Vec<agent_client_protocol::v1::schema::SessionConfigOption>,
    /// The agent advertised `sessionCapabilities.delete` at initialize.
    delete: bool,
    /// Session ids removed here after the agent refused `session/delete`.
    dropped: HashSet<String>,
    /// Standing instructions. Sent only when `send_system` is true.
    system: String,
    send_system: bool,
}

struct SessionPolicy {
    system: String,
    offers_system_prompt: bool,
}

struct DriveSpec {
    cwd: PathBuf,
    mcp: Option<McpCommand>,
    system: String,
    policy: Arc<Mutex<SessionPolicy>>,
    commands: watch::Sender<Vec<desk::AcpCommand>>,
}

async fn drive<T, F, Q>(
    transport: T,
    spec: DriveSpec,
    on_permission: F,
    on_question: Q,
    mut jobs: async_mpsc::Receiver<Work>,
    ready: ReadySlot,
) -> Result<(), AcpError>
where
    T: ConnectTo<Client> + 'static,
    F: Fn(PermissionAsk) -> Decision + Send + Sync + 'static,
    Q: Fn(QuestionAsk) -> QuestionAnswer + Send + Sync + 'static,
{
    let DriveSpec {
        cwd,
        mcp,
        system,
        policy,
        commands,
    } = spec;
    let on_permission = Arc::new(on_permission);
    let on_question = Arc::new(on_question);
    let ready_for_session = Arc::clone(&ready);
    let feed = Arc::new(Mutex::new(FeedBox {
        mode: Feed::Idle,
        captured: Vec::new(),
    }));
    let result = Client
        .v1()
        .name("mancerd")
        .on_receive_notification(
            {
                let feed = Arc::clone(&feed);
                let commands = commands.clone();
                async move |notification: SessionNotification, _connection| {
                    if let Some(list) = commands_from(&notification) {
                        let _ = commands.send(list);
                    }
                    if let Some(update) = note_to_update(&notification) {
                        let mut feed = lock(&feed);
                        match &feed.mode {
                            Feed::Prompt(sender) => sender.send(update),
                            Feed::Capture => feed.captured.push(update),
                            Feed::Idle => {}
                        }
                    }
                    Ok(())
                }
            },
            on_receive_notification!(),
        )
        .on_receive_request(
            {
                let on_permission = Arc::clone(&on_permission);
                let on_question = Arc::clone(&on_question);
                async move |request: RequestPermissionRequest, responder, connection| {
                    let on_permission = Arc::clone(&on_permission);
                    let on_question = Arc::clone(&on_question);
                    connection.spawn(answer_permission(
                        request,
                        responder,
                        on_permission,
                        on_question,
                    ))
                }
            },
            on_receive_request!(),
        )
        .on_receive_request(
            {
                let on_question = Arc::clone(&on_question);
                async move |request: CreateElicitationRequest, responder, connection| {
                    let on_question = Arc::clone(&on_question);
                    connection.spawn(answer_question(request, responder, on_question))
                }
            },
            on_receive_request!(),
        )
        .connect_with(transport, async move |connection| {
            let init = InitializeRequest::new(ProtocolVersion::V1)
                .client_capabilities(
                    ClientCapabilities::new()
                        .terminal(false)
                        .fs(FileSystemCapabilities::new())
                        .plan(PlanCapabilities::new())
                        .elicitation(
                            ElicitationCapabilities::new().form(ElicitationFormCapabilities::new()),
                        ),
                )
                .client_info(Implementation::new("mancerd", env!("CARGO_PKG_VERSION")));
            let started = connection.send_request(init).block_task().await?;
            if offers_cursor_login(&started.auth_methods) {
                connection
                    .send_request(AuthenticateRequest::new("cursor_login"))
                    .block_task()
                    .await?;
            }
            let send_system = offers_system_prompt(&started.agent_capabilities);
            {
                let mut policy = lock(&policy);
                policy.system = system.clone();
                policy.offers_system_prompt = send_system;
            }
            send_ready(&ready_for_session, Ok(()));
            let mut open = OpenSession {
                id: None,
                options: Vec::new(),
                delete: supports_delete(&started.agent_capabilities),
                dropped: HashSet::new(),
                system,
                send_system,
            };
            let mut pending: VecDeque<Work> = VecDeque::new();
            loop {
                let next_work = match pending.pop_front() {
                    Some(work) => Some(work),
                    None => jobs.recv().await,
                };
                let Some(work) = next_work else {
                    break;
                };
                match work {
                    Work::Prompt(job) => {
                        if open.id.is_none()
                            && let Err(error) = create_thread(
                                &connection,
                                &cwd,
                                mcp.as_ref(),
                                &feed,
                                &mut open,
                                &commands,
                            )
                            .await
                        {
                            job.done.send(Err(error));
                            continue;
                        }
                        let Some(session_id) = open.id.clone() else {
                            job.done
                                .send(Err(AcpError::Message("open a thread first".to_string())));
                            continue;
                        };
                        lock(&feed).mode = Feed::Prompt(job.updates);
                        let prompt_fut = connection
                            .send_request(PromptRequest::new(
                                session_id.clone(),
                                vec![ContentBlock::Text(TextContent::new(job.text))],
                            ))
                            .block_task();
                        tokio::pin!(prompt_fut);
                        let response = loop {
                            tokio::select! {
                                biased;
                                res = &mut prompt_fut => break res,
                                incoming = jobs.recv() => {
                                    match incoming {
                                        Some(Work::Cancel { session_id: target, done }) => {
                                            let cancel_id = target
                                                .map(SessionId::new)
                                                .unwrap_or_else(|| session_id.clone());
                                            let sent = connection
                                                .send_notification(CancelNotification::new(cancel_id))
                                                .map_err(acp_message);
                                            done.send(sent);
                                        }
                                        Some(other) => pending.push_back(other),
                                        None => {
                                            let _ = connection.send_notification(
                                                CancelNotification::new(session_id.clone()),
                                            );
                                            break prompt_fut.await;
                                        }
                                    }
                                }
                            }
                        };
                        lock(&feed).mode = Feed::Idle;
                        let result = match response {
                            Ok(_) => Ok(TurnOutput {
                                assistant: String::new(),
                            }),
                            Err(error) => Err(AcpError::Message(error.to_string())),
                        };
                        job.done.send(result);
                    }
                    Work::Cancel { session_id, done } => {
                        let target = session_id.map(SessionId::new).or_else(|| open.id.clone());
                        let sent = match target {
                            Some(target) => connection
                                .send_notification(CancelNotification::new(target))
                                .map_err(acp_message),
                            None => Ok(()),
                        };
                        done.send(sent);
                    }
                    Work::Desk(job) => {
                        let result = desk_op(
                            &connection,
                            &cwd,
                            mcp.as_ref(),
                            &feed,
                            &commands,
                            &mut open,
                            job.op,
                        )
                        .await;
                        job.done.send(result);
                    }
                }
            }
            Ok(())
        })
        .await;
    result.map_err(acp_message)
}

async fn desk_op(
    connection: &agent_client_protocol::v1::ConnectionTo<agent_client_protocol::Agent>,
    cwd: &Path,
    mcp: Option<&McpCommand>,
    feed: &Mutex<FeedBox>,
    commands: &watch::Sender<Vec<desk::AcpCommand>>,
    open: &mut OpenSession,
    op: desk::DeskOp,
) -> Result<desk::DeskOut, AcpError> {
    match op {
        desk::DeskOp::Threads => {
            let sessions = list_sessions(connection, cwd).await?;
            let threads = sessions
                .into_iter()
                .filter(|session| !open.dropped.contains(session.session_id.0.as_ref()))
                .map(|session| AcpThread {
                    id: session.session_id.0.to_string(),
                    preview: session.title.unwrap_or_else(|| "New thread".to_string()),
                    updated_at: session.updated_at.unwrap_or_default(),
                    folder: session.cwd.to_string_lossy().into_owned(),
                })
                .collect();
            Ok(desk::DeskOut::Threads(threads))
        }
        desk::DeskOp::Open { id, folder } => {
            let opened = match id {
                None => create_thread(connection, &folder, mcp, feed, open, commands).await?,
                Some(id) => {
                    load_thread(connection, &folder, mcp, feed, commands, open, &id).await?
                }
            };
            Ok(desk::DeskOut::Opened(opened))
        }
        desk::DeskOp::Ensure => {
            if let Some(id) = open.id.clone() {
                return Ok(desk::DeskOut::Thread(id.0.to_string()));
            }
            let opened = create_thread(connection, cwd, mcp, feed, open, commands).await?;
            Ok(desk::DeskOut::Thread(opened.id))
        }
        desk::DeskOp::Models => {
            let picked = desk::picker(&open.options);
            Ok(desk::DeskOut::Models(AcpModels {
                current: picked.model,
                thinking: picked.thinking,
                models: picked.models,
                levels: picked.levels,
            }))
        }
        desk::DeskOp::Model(model) => {
            let id = desk::picker(&open.options).model_id;
            let id = if id.is_empty() {
                "model".to_string()
            } else {
                id
            };
            let picked = set_option(connection, open, &id, &model).await?;
            Ok(desk::DeskOut::Models(AcpModels {
                current: picked.model,
                thinking: picked.thinking,
                models: picked.models,
                levels: picked.levels,
            }))
        }
        desk::DeskOp::Thinking(level) => {
            let id = desk::picker(&open.options).thinking_id;
            if id.is_empty() {
                return Err(AcpError::Message(
                    "this agent has no thinking control".to_string(),
                ));
            }
            set_option(connection, open, &id, &level).await?;
            Ok(desk::DeskOut::Levels)
        }
        desk::DeskOp::Delete(id) => {
            let opened = delete_thread(connection, open, &id).await?;
            Ok(desk::DeskOut::MaybeOpened(opened))
        }
    }
}

async fn create_thread(
    connection: &agent_client_protocol::v1::ConnectionTo<agent_client_protocol::Agent>,
    cwd: &Path,
    mcp: Option<&McpCommand>,
    feed: &Mutex<FeedBox>,
    open: &mut OpenSession,
    commands: &watch::Sender<Vec<desk::AcpCommand>>,
) -> Result<AcpOpened, AcpError> {
    {
        let mut feed = lock(feed);
        feed.captured.clear();
        feed.mode = Feed::Capture;
    }
    let _ = commands.send(Vec::new());
    let created = connection
        .send_request(new_session_request(cwd, mcp, open.system_text()))
        .block_task()
        .await
        .map_err(acp_message);
    let captured = {
        let mut feed = lock(feed);
        feed.mode = Feed::Idle;
        std::mem::take(&mut feed.captured)
    };
    let created = created?;
    let options = created.config_options.unwrap_or_default();
    let id = created.session_id.0.to_string();
    open.id = Some(created.session_id);
    open.options = options;
    pin_ask_mode(connection, open).await;
    let listed = commands.borrow().clone();
    Ok(desk::opened_from(
        &id,
        "",
        "",
        &open.options,
        &cwd.to_string_lossy(),
        desk::OpenedState {
            commands: listed,
            usage: desk::usage_from(&captured),
            ..Default::default()
        },
    ))
}

async fn load_thread(
    connection: &agent_client_protocol::v1::ConnectionTo<agent_client_protocol::Agent>,
    cwd: &Path,
    mcp: Option<&McpCommand>,
    feed: &Mutex<FeedBox>,
    commands: &watch::Sender<Vec<desk::AcpCommand>>,
    open: &mut OpenSession,
    id: &str,
) -> Result<AcpOpened, AcpError> {
    let sessions = list_sessions(connection, cwd).await?;
    let row = sessions
        .iter()
        .find(|session| session.session_id.0.as_ref() == id);
    let session_cwd = row
        .map(|session| session.cwd.clone())
        .unwrap_or_else(|| cwd.to_path_buf());
    let preview = row
        .and_then(|session| session.title.clone())
        .unwrap_or_default();
    let updated_at = row
        .and_then(|session| session.updated_at.clone())
        .unwrap_or_default();
    {
        let mut feed = lock(feed);
        feed.captured.clear();
        feed.mode = Feed::Capture;
    }
    let _ = commands.send(Vec::new());
    let loaded = connection
        .send_request(load_session_request(
            id,
            &session_cwd,
            mcp,
            open.system_text(),
        ))
        .block_task()
        .await
        .map_err(acp_message);
    let captured = {
        let mut feed = lock(feed);
        feed.mode = Feed::Idle;
        std::mem::take(&mut feed.captured)
    };
    let loaded = loaded?;
    let options = loaded.config_options.unwrap_or_default();
    open.id = Some(SessionId::new(id));
    open.options = options;
    pin_ask_mode(connection, open).await;
    let listed = commands.borrow().clone();
    Ok(desk::opened_from(
        id,
        &preview,
        &updated_at,
        &open.options,
        &session_cwd.to_string_lossy(),
        desk::OpenedState {
            lines: desk::lines_from(&captured),
            commands: listed,
            plan: desk::plan_from(&captured),
            usage: desk::usage_from(&captured),
        },
    ))
}

async fn list_sessions(
    connection: &agent_client_protocol::v1::ConnectionTo<agent_client_protocol::Agent>,
    fallback: &Path,
) -> Result<Vec<agent_client_protocol::v1::schema::SessionInfo>, AcpError> {
    match connection
        .send_request(ListSessionsRequest::new())
        .block_task()
        .await
    {
        Ok(listed) => Ok(listed.sessions),
        Err(_) => connection
            .send_request(ListSessionsRequest::new().cwd(fallback.to_path_buf()))
            .block_task()
            .await
            .map(|listed| listed.sessions)
            .map_err(acp_message),
    }
}

/// A mode that decides alone becomes the mode that asks the client.
///
/// A failed `session/set_config_option` leaves the session in the agent mode.
async fn pin_ask_mode(
    connection: &agent_client_protocol::v1::ConnectionTo<agent_client_protocol::Agent>,
    open: &mut OpenSession,
) {
    let Some(pin) = desk::mode_pin(&open.options) else {
        return;
    };
    // A failed set leaves the session in the mode the agent returned.
    let _asked = set_option(connection, open, &pin.id, &pin.value)
        .await
        .is_ok();
}

async fn set_option(
    connection: &agent_client_protocol::v1::ConnectionTo<agent_client_protocol::Agent>,
    open: &mut OpenSession,
    config_id: &str,
    value: &str,
) -> Result<desk::Picker, AcpError> {
    let Some(session_id) = open.id.clone() else {
        return Err(AcpError::Message("open a thread first".to_string()));
    };
    let config_id = config_id.to_string();
    let value = value.to_string();
    let updated = connection
        .send_request(SetSessionConfigOptionRequest::new(
            session_id,
            config_id,
            agent_client_protocol::v1::schema::SessionConfigOptionValue::value_id(value),
        ))
        .block_task()
        .await
        .map_err(acp_message)?;
    open.options = updated.config_options;
    Ok(desk::picker(&open.options))
}

async fn delete_thread(
    connection: &agent_client_protocol::v1::ConnectionTo<agent_client_protocol::Agent>,
    open: &mut OpenSession,
    id: &str,
) -> Result<Option<AcpOpened>, AcpError> {
    let active = open
        .id
        .as_ref()
        .is_some_and(|session| session.0.as_ref() == id);
    if !open.delete {
        return Ok(forget_thread(open, id, active));
    }
    let deleted = connection
        .send_request(DeleteSessionRequest::new(SessionId::new(id)))
        .block_task()
        .await;
    if let Err(error) = deleted {
        if !unsupported_method(&error) {
            return Err(acp_message(error));
        }
        return Ok(forget_thread(open, id, active));
    }
    open.dropped.insert(id.to_string());
    if active {
        open.id = None;
        open.options.clear();
    }
    Ok(None)
}

async fn answer_permission<F, Q, P>(
    request: RequestPermissionRequest,
    responder: agent_client_protocol::Responder<RequestPermissionResponse, P>,
    on_permission: Arc<F>,
    on_question: Arc<Q>,
) -> Result<(), agent_client_protocol::Error>
where
    F: Fn(PermissionAsk) -> Decision + Send + Sync + 'static,
    Q: Fn(QuestionAsk) -> QuestionAnswer + Send + Sync + 'static,
    P: Protocol,
{
    if let Some(ask) = choice_question_ask(&request) {
        let choices = ask.choices.clone();
        let answer = tokio::task::spawn_blocking(move || on_question(ask))
            .await
            .unwrap_or(QuestionAnswer::Cancel);
        return match answer {
            QuestionAnswer::Text(value) if choices.iter().any(|choice| choice.value == value) => {
                responder.respond(RequestPermissionResponse::new(
                    RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(value)),
                ))
            }
            _ => responder.respond(RequestPermissionResponse::new(
                RequestPermissionOutcome::Cancelled,
            )),
        };
    }
    let ask = permission_ask(&request);
    let ask_for_cb = ask.clone();
    let decision = tokio::task::spawn_blocking(move || on_permission(ask_for_cb))
        .await
        .unwrap_or(Decision::Deny);
    let option_id = ask.select_option(decision);
    if option_id.is_empty() {
        responder.respond(RequestPermissionResponse::new(
            RequestPermissionOutcome::Cancelled,
        ))
    } else {
        responder.respond(RequestPermissionResponse::new(
            RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(
                option_id.to_string(),
            )),
        ))
    }
}

async fn answer_question<Q, P>(
    request: CreateElicitationRequest,
    responder: agent_client_protocol::Responder<CreateElicitationResponse, P>,
    on_question: Arc<Q>,
) -> Result<(), agent_client_protocol::Error>
where
    Q: Fn(QuestionAsk) -> QuestionAnswer + Send + Sync + 'static,
    P: Protocol,
{
    let Some(ask) = question_ask(&request) else {
        return responder.respond(CreateElicitationResponse::new(ElicitationAction::Decline));
    };
    let answer = tokio::task::spawn_blocking(move || on_question(ask))
        .await
        .unwrap_or(QuestionAnswer::Cancel);
    let action = match answer {
        QuestionAnswer::Text(text) => {
            let mut content = std::collections::BTreeMap::new();
            content.insert("answer".to_string(), ElicitationContentValue::String(text));
            ElicitationAction::Accept(ElicitationAcceptAction::new().content(content))
        }
        QuestionAnswer::Cancel => ElicitationAction::Cancel,
    };
    responder.respond(CreateElicitationResponse::new(action))
}

/// Harn asks for one required string field named `answer`.
fn question_ask(request: &CreateElicitationRequest) -> Option<QuestionAsk> {
    let ElicitationMode::Form(form) = &request.mode else {
        return None;
    };
    if !valid_question_prompt(&request.message) {
        return None;
    }
    let schema = &form.requested_schema;
    if schema.properties.len() != 1 {
        return None;
    }
    let Some(ElicitationPropertySchema::String(_)) = schema.properties.get("answer") else {
        return None;
    };
    let required = schema.required.as_deref().unwrap_or(&[]);
    if required != ["answer"] {
        return None;
    }
    Some(QuestionAsk {
        prompt: request.message.clone(),
        choices: Vec::new(),
    })
}

/// Harn maps boolean and select `ask_user` to a permission request.
///
/// Those requests offer two or more `AllowOnce` options and no reject option.
/// A normal tool permission always includes a reject option.
fn choice_question_ask(request: &RequestPermissionRequest) -> Option<QuestionAsk> {
    let prompt = request.tool_call.fields.title.clone()?;
    if !valid_question_prompt(&prompt) {
        return None;
    }
    if request.options.len() < 2 || request.options.len() > MAX_QUESTION_CHOICES {
        return None;
    }
    if request
        .options
        .iter()
        .any(|option| option.kind != PermissionOptionKind::AllowOnce)
    {
        return None;
    }
    let mut choices = Vec::with_capacity(request.options.len());
    for option in &request.options {
        let value = option.option_id.0.to_string();
        if !valid_question_answer(&value) {
            return None;
        }
        let label = {
            let name = option.name.trim();
            if name.is_empty() {
                value.clone()
            } else {
                name.to_string()
            }
        };
        if !valid_question_choice_label(&label) {
            return None;
        }
        choices.push(QuestionChoice { value, label });
    }
    if !valid_question_choices(&choices) {
        return None;
    }
    Some(QuestionAsk { prompt, choices })
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

fn permission_ask(request: &RequestPermissionRequest) -> PermissionAsk {
    let fields = &request.tool_call.fields;
    PermissionAsk {
        title: fields
            .title
            .clone()
            .unwrap_or_else(|| "permission".to_string()),
        kind: map_kind(fields.kind),
        command: command_text(fields.raw_input.as_ref()),
        paths: fields
            .locations
            .as_ref()
            .map(|locations| {
                locations
                    .iter()
                    .map(|location| location.path.display().to_string())
                    .collect()
            })
            .unwrap_or_default(),
        input: json_body(fields.raw_input.as_ref()),
        allow_once_id: option_id(&request.options, &[PermissionOptionKind::AllowOnce]),
        allow_always_id: option_id(&request.options, &[PermissionOptionKind::AllowAlways]),
        deny_id: option_id(
            &request.options,
            &[
                PermissionOptionKind::RejectOnce,
                PermissionOptionKind::RejectAlways,
            ],
        ),
    }
}

fn option_id(options: &[PermissionOption], kinds: &[PermissionOptionKind]) -> String {
    kinds
        .iter()
        .find_map(|kind| {
            options
                .iter()
                .find(|option| option.kind == *kind)
                .map(|option| option.option_id.0.to_string())
        })
        .unwrap_or_default()
}

fn command_text(raw: Option<&serde_json::Value>) -> Option<String> {
    let value = raw?;
    value
        .get("command")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
        .or_else(|| value.as_str().map(str::to_string))
}

fn map_kind(kind: Option<AcpToolKind>) -> ToolKind {
    match kind {
        Some(AcpToolKind::Read) => ToolKind::Read,
        Some(AcpToolKind::Edit) | Some(AcpToolKind::Delete) | Some(AcpToolKind::Move) => {
            ToolKind::Edit
        }
        Some(AcpToolKind::Fetch) | Some(AcpToolKind::Search) => ToolKind::Fetch,
        _ => ToolKind::Execute,
    }
}

fn json_body(value: Option<&serde_json::Value>) -> String {
    let Some(value) = value else {
        return String::new();
    };
    let text = if let serde_json::Value::String(text) = value {
        text.clone()
    } else {
        serde_json::to_string_pretty(value).unwrap_or_default()
    };
    clip_body(text)
}

fn tool_body(raw: Option<&serde_json::Value>, content: &[ToolCallContent]) -> String {
    let raw = json_body(raw);
    if !raw.is_empty() {
        return raw;
    }
    let mut lines = Vec::new();
    for item in content {
        let ToolCallContent::Content(block) = item else {
            continue;
        };
        if let ContentBlock::Text(text) = &block.content
            && !text.text.is_empty()
        {
            lines.push(text.text.clone());
        }
    }
    clip_body(lines.join("\n"))
}

fn clip_body(text: String) -> String {
    const MAX: usize = 4_000;
    if text.chars().count() <= MAX {
        return text;
    }
    let mut out = text.chars().take(MAX).collect::<String>();
    out.push('\n');
    out.push('…');
    out
}

fn tool_update(
    text: String,
    tool_id: String,
    raw_input: Option<&serde_json::Value>,
    raw_output: Option<&serde_json::Value>,
    content: &[ToolCallContent],
) -> AgentUpdate {
    AgentUpdate {
        kind: UpdateKind::ToolCall,
        text,
        tool_id,
        tool_input: json_body(raw_input),
        tool_output: tool_body(raw_output, content),
        changes: diff::file_changes(content, raw_input, raw_output),
        plan: Vec::new(),
        plan_title: String::new(),
        plan_body: String::new(),
        replace_body: false,
        replace_steps: false,
        usage: None,
    }
}

fn attach_plan_document(update: &mut AgentUpdate, raw_output: Option<&serde_json::Value>) {
    let Some(value) = raw_output else {
        return;
    };
    let body = value
        .get("document")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    if body.trim().is_empty() {
        return;
    }
    let title = value
        .get("title")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    let steps = value
        .get("tasks")
        .and_then(serde_json::Value::as_array)
        .map(|tasks| {
            tasks
                .iter()
                .filter_map(|task| {
                    let content = task
                        .get("title")
                        .and_then(serde_json::Value::as_str)
                        .or_else(|| task.get("content").and_then(serde_json::Value::as_str))?
                        .trim()
                        .to_string();
                    if content.is_empty() {
                        return None;
                    }
                    let status = task
                        .get("status")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("pending");
                    Some(mancer_protocol::PlanStep {
                        content,
                        priority: "medium".to_string(),
                        status: status.to_string(),
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    update.plan_title = mancer_protocol::clip_plan_text(title, mancer_protocol::MAX_PLAN_TITLE);
    update.plan_body = mancer_protocol::clip_plan_text(body, mancer_protocol::MAX_PLAN_BODY);
    update.plan = mancer_protocol::PlanStep::bound(steps);
}

fn plan_update(plan: &agent_client_protocol::v1::schema::Plan) -> AgentUpdate {
    let mut update = AgentUpdate::text(UpdateKind::Plan, String::new());
    update.plan = steps_from_entries(&plan.entries);
    update
}

fn steps_from_entries(
    entries: &[agent_client_protocol::v1::schema::PlanEntry],
) -> Vec<mancer_protocol::PlanStep> {
    use agent_client_protocol::v1::schema::{PlanEntryPriority, PlanEntryStatus};
    mancer_protocol::PlanStep::bound(entries.iter().map(|entry| mancer_protocol::PlanStep {
        content: entry.content.clone(),
        priority: match entry.priority {
            PlanEntryPriority::High => "high".to_string(),
            PlanEntryPriority::Low => "low".to_string(),
            _ => "medium".to_string(),
        },
        status: match entry.status {
            PlanEntryStatus::InProgress => "in_progress".to_string(),
            PlanEntryStatus::Completed => "completed".to_string(),
            _ => "pending".to_string(),
        },
    }))
}

fn heading_title(body: &str) -> String {
    body.lines()
        .find_map(|line| line.trim().strip_prefix("# ").map(str::trim))
        .filter(|title| !title.is_empty())
        .unwrap_or("")
        .to_string()
}

fn document_plan(id: &str) -> bool {
    id == "plan-mode" || id.starts_with("plan-mode:")
}

fn checklist_plan(id: &str) -> bool {
    id == "plan" || id.starts_with("plan:")
}

fn plan_operation(update: &agent_client_protocol::v1::schema::PlanUpdate) -> Option<AgentUpdate> {
    use agent_client_protocol::v1::schema::PlanUpdateContent;
    match &update.plan {
        PlanUpdateContent::Markdown(markdown) => {
            let from_file = markdown.content.trim().is_empty();
            let body = if from_file {
                markdown
                    .path
                    .as_ref()
                    .and_then(|path| read_plan_file(&path.display().to_string()))
                    .unwrap_or_default()
            } else {
                markdown.content.clone()
            };
            markdown_plan_update(&body)
        }
        PlanUpdateContent::Items(items) => {
            let mut mapped = AgentUpdate::text(UpdateKind::Plan, String::new());
            mapped.replace_steps = true;
            mapped.plan = steps_from_entries(&items.entries);
            Some(mapped)
        }
        _ => None,
    }
}

fn markdown_plan_update(body: &str) -> Option<AgentUpdate> {
    let body = mancer_protocol::clip_plan_text(body, mancer_protocol::MAX_PLAN_BODY);
    if body.is_empty() {
        return None;
    }
    let mut mapped = AgentUpdate::text(UpdateKind::Plan, String::new());
    mapped.replace_body = true;
    mapped.plan_title =
        mancer_protocol::clip_plan_text(&heading_title(&body), mancer_protocol::MAX_PLAN_TITLE);
    mapped.plan_body = body;
    Some(mapped)
}

/// A Claude or Cursor plan carried on a tool call.
///
/// A markdown write under a `plans` directory uses that file text. A tool
/// object whose `plan` field is markdown uses that field. Other tools stay quiet.
fn attach_harness_plan(
    update: &mut AgentUpdate,
    raw_input: Option<&serde_json::Value>,
    raw_output: Option<&serde_json::Value>,
    content: &[ToolCallContent],
) {
    if !update.plan_body.is_empty() {
        return;
    }
    let from_json = raw_input
        .and_then(harness_plan_text)
        .or_else(|| raw_output.and_then(harness_plan_text));
    let Some(body) = from_json.or_else(|| plan_from_diffs(content)) else {
        return;
    };
    let Some(mapped) = markdown_plan_update(&body) else {
        return;
    };
    let steps_value = raw_input.or(raw_output);
    update.replace_body = true;
    update.plan_title = mapped.plan_title;
    update.plan_body = mapped.plan_body;
    if update.plan.is_empty()
        && let Some(value) = steps_value
    {
        let steps = task_steps(value);
        if !steps.is_empty() {
            update.replace_steps = true;
            update.plan = steps;
        }
    }
}

fn plan_from_diffs(content: &[ToolCallContent]) -> Option<String> {
    content.iter().find_map(|item| {
        let ToolCallContent::Diff(diff) = item else {
            return None;
        };
        if !is_plan_path(&diff.path.display().to_string()) {
            return None;
        }
        let text = diff.new_text.trim();
        if text.is_empty() {
            None
        } else {
            Some(text.to_string())
        }
    })
}

fn harness_plan_text(value: &serde_json::Value) -> Option<String> {
    let object = value.as_object()?;
    if let Some(plan) = object.get("plan").and_then(serde_json::Value::as_str) {
        let plan = plan.trim();
        if plan.starts_with('#') {
            return Some(plan.to_string());
        }
    }
    let path = ["path", "file_path", "filePath", "planFilePath", "uri"]
        .iter()
        .find_map(|key| object.get(*key).and_then(serde_json::Value::as_str))
        .unwrap_or("");
    if !is_plan_path(path) {
        return None;
    }
    let inline = ["content", "contents", "file_text", "new_string", "newText"]
        .iter()
        .find_map(|key| object.get(*key).and_then(serde_json::Value::as_str))
        .map(str::trim)
        .filter(|text| !text.is_empty());
    if let Some(text) = inline {
        return Some(text.to_string());
    }
    read_plan_file(path)
}

fn task_steps(value: &serde_json::Value) -> Vec<mancer_protocol::PlanStep> {
    let Some(tasks) = value
        .get("todos")
        .or_else(|| value.get("tasks"))
        .and_then(serde_json::Value::as_array)
    else {
        return Vec::new();
    };
    mancer_protocol::PlanStep::bound(tasks.iter().filter_map(|task| {
        let content = task
            .get("content")
            .and_then(serde_json::Value::as_str)
            .or_else(|| task.get("title").and_then(serde_json::Value::as_str))?
            .trim()
            .to_string();
        if content.is_empty() {
            return None;
        }
        let status = task
            .get("status")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("pending");
        Some(mancer_protocol::PlanStep {
            content,
            priority: "medium".to_string(),
            status: status.to_string(),
        })
    }))
}

fn is_plan_path(raw: &str) -> bool {
    let raw = raw.trim();
    let raw = raw.strip_prefix("file://").unwrap_or(raw);
    if raw.is_empty() || raw.contains('\0') {
        return false;
    }
    let path = std::path::Path::new(raw);
    if path
        .components()
        .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return false;
    }
    if path.extension().and_then(|ext| ext.to_str()) != Some("md") {
        return false;
    }
    path.components()
        .any(|component| matches!(component, std::path::Component::Normal(name) if name == "plans"))
}

fn read_plan_file(raw: &str) -> Option<String> {
    let path = plan_file_path(raw)?;
    let file = std::fs::File::open(path).ok()?;
    let mut text = String::new();
    std::io::Read::take(
        file,
        (mancer_protocol::MAX_PLAN_BODY as u64).saturating_add(8),
    )
    .read_to_string(&mut text)
    .ok()?;
    let text = text.trim();
    if text.is_empty() {
        None
    } else {
        Some(text.to_string())
    }
}

/// An absolute plan file under `.claude/plans` or `.cursor/plans`.
fn plan_file_path(raw: &str) -> Option<std::path::PathBuf> {
    let raw = raw.trim();
    let raw = raw.strip_prefix("file://").unwrap_or(raw);
    if raw.is_empty() || raw.contains('\0') {
        return None;
    }
    let path = std::path::Path::new(raw);
    if !path.is_absolute() {
        return None;
    }
    if path
        .components()
        .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return None;
    }
    let text = path.to_string_lossy().replace('\\', "/");
    if !(text.contains("/.claude/plans/") || text.contains("/.cursor/plans/")) {
        return None;
    }
    Some(path.to_path_buf())
}

fn removed_plan(removed: &agent_client_protocol::v1::schema::PlanRemoved) -> Option<AgentUpdate> {
    let id = removed.plan_id.to_string();
    let mut mapped = AgentUpdate::text(UpdateKind::Plan, String::new());
    if document_plan(&id) {
        mapped.replace_body = true;
        return Some(mapped);
    }
    if checklist_plan(&id) {
        mapped.replace_steps = true;
        return Some(mapped);
    }
    None
}

fn note_to_update(note: &SessionNotification) -> Option<AgentUpdate> {
    match &note.update {
        SessionUpdate::UserMessageChunk(chunk) => match &chunk.content {
            ContentBlock::Text(text) => {
                Some(AgentUpdate::text(UpdateKind::User, text.text.clone()))
            }
            _ => None,
        },
        SessionUpdate::AgentMessageChunk(chunk) => match &chunk.content {
            ContentBlock::Text(text) => {
                Some(AgentUpdate::text(UpdateKind::Assistant, text.text.clone()))
            }
            _ => None,
        },
        SessionUpdate::AgentThoughtChunk(chunk) => match &chunk.content {
            ContentBlock::Text(text) => {
                Some(AgentUpdate::text(UpdateKind::Thinking, text.text.clone()))
            }
            _ => None,
        },
        SessionUpdate::ToolCall(call) => {
            let mut update = tool_update(
                call.title.clone(),
                call.tool_call_id.to_string(),
                call.raw_input.as_ref(),
                call.raw_output.as_ref(),
                &call.content,
            );
            attach_plan_document(&mut update, call.raw_output.as_ref());
            attach_harness_plan(
                &mut update,
                call.raw_input.as_ref(),
                call.raw_output.as_ref(),
                &call.content,
            );
            Some(update)
        }
        SessionUpdate::ToolCallUpdate(update) => {
            let content = update.fields.content.as_deref().unwrap_or(&[]);
            let mut mapped = tool_update(
                update.fields.title.clone().unwrap_or_default(),
                update.tool_call_id.to_string(),
                update.fields.raw_input.as_ref(),
                update.fields.raw_output.as_ref(),
                content,
            );
            attach_plan_document(&mut mapped, update.fields.raw_output.as_ref());
            attach_harness_plan(
                &mut mapped,
                update.fields.raw_input.as_ref(),
                update.fields.raw_output.as_ref(),
                content,
            );
            Some(mapped)
        }
        SessionUpdate::Plan(plan) => Some(plan_update(plan)),
        SessionUpdate::PlanUpdate(update) => plan_operation(update),
        SessionUpdate::PlanRemoved(removed) => removed_plan(removed),
        SessionUpdate::UsageUpdate(usage) => (usage.size > 0).then(|| {
            let (prompt, cached) = cache_from_usage_meta(usage.meta.as_ref());
            AgentUpdate::usage_with_cache(usage.used, usage.size, prompt, cached)
        }),
        SessionUpdate::AvailableCommandsUpdate(_) => None,
        _ => None,
    }
}

/// Last-call cache counts from Harn ACP `_meta.harn`.
fn cache_from_usage_meta(
    meta: Option<&agent_client_protocol::v1::schema::Meta>,
) -> (Option<u64>, Option<u64>) {
    let Some(harn) = meta
        .and_then(|meta| meta.get("harn"))
        .and_then(|value| value.as_object())
    else {
        return (None, None);
    };
    let prompt = harn.get("promptTokens").and_then(serde_json::Value::as_u64);
    let cached = harn.get("cachedTokens").and_then(serde_json::Value::as_u64);
    (prompt, cached)
}

/// The full command list from one `available_commands_update`. Other notes return `None`.
fn commands_from(note: &SessionNotification) -> Option<Vec<desk::AcpCommand>> {
    let SessionUpdate::AvailableCommandsUpdate(update) = &note.update else {
        return None;
    };
    Some(
        update
            .available_commands
            .iter()
            .map(|command| desk::AcpCommand {
                name: command.name.clone(),
                description: command.description.clone(),
                hint: command_hint(command.input.as_ref()),
            })
            .collect(),
    )
}

fn command_hint(input: Option<&AvailableCommandInput>) -> String {
    match input {
        Some(AvailableCommandInput::Unstructured(input)) => input.hint.clone(),
        _ => String::new(),
    }
}

fn acp_message(error: impl ToString) -> AcpError {
    AcpError::Message(error.to_string())
}

fn forget_thread(open: &mut OpenSession, id: &str, active: bool) -> Option<AcpOpened> {
    open.dropped.insert(id.to_string());
    if active {
        open.id = None;
        open.options.clear();
    }
    None
}

impl OpenSession {
    fn system_text(&self) -> Option<&str> {
        if self.send_system {
            Some(self.system.as_str())
        } else {
            None
        }
    }
}

fn supports_delete(capabilities: &agent_client_protocol::v1::schema::AgentCapabilities) -> bool {
    capabilities.session_capabilities.delete.is_some()
}

fn unsupported_method(error: &agent_client_protocol::Error) -> bool {
    error.code == agent_client_protocol::ErrorCode::METHOD_NOT_FOUND
}

/// Cursor CLI advertises this method from `agent acp`.
fn offers_cursor_login(methods: &[AuthMethod]) -> bool {
    methods.iter().any(|method| {
        matches!(method, AuthMethod::Agent(agent) if agent.id.0.as_ref() == "cursor_login")
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    use super::{
        AcpError, AgentHandle, McpCommand, choice_question_ask, commands_from, compose_system,
        load_session_request, lock, mancer_stdio, new_session_request, note_to_update,
        offers_cursor_login, offers_system_prompt, permission_ask, question_ask, supports_delete,
        system_prompt, unsupported_method,
    };
    use agent_client_protocol::v1::schema::{
        AgentCapabilities, AuthMethod, AuthMethodAgent, AvailableCommand, AvailableCommandInput,
        AvailableCommandsUpdate, CancelNotification, ContentBlock, CreateElicitationRequest,
        InitializeRequest, InitializeResponse, McpServer, NewSessionRequest, NewSessionResponse,
        PermissionOption, PermissionOptionKind, Plan, PlanEntry, PlanEntryPriority,
        PlanEntryStatus, PlanMarkdown, PlanRemoved, PlanUpdate, PlanUpdateContent, PromptRequest,
        PromptResponse, RequestPermissionOutcome, RequestPermissionRequest, SessionCapabilities,
        SessionDeleteCapabilities, SessionId, SessionNotification, SessionUpdate, StopReason,
        TextContent, ToolCall, ToolCallContent, ToolCallUpdate, ToolCallUpdateFields,
        UnstructuredCommandInput,
    };
    use agent_client_protocol::{Agent, on_receive_notification, on_receive_request};
    use mancer_protocol::{Decision, QuestionAnswer};
    use tokio::sync::Notify;

    #[test]
    fn a_diff_tool_call_keeps_the_edited_line() {
        let diff =
            agent_client_protocol::v1::schema::Diff::new("/work/src/main.rs", "fn main() {}\n")
                .old_text("fn main() { panic!(\"x\") }\n");
        let note = SessionNotification::new(
            "s",
            SessionUpdate::ToolCall(
                ToolCall::new("call-1", "Edit main").content(vec![ToolCallContent::from(diff)]),
            ),
        );
        let update = note_to_update(&note).unwrap_or_else(|| panic!("update"));
        assert_eq!(update.changes.len(), 1);
        assert_eq!(update.changes[0].path, "/work/src/main.rs");
        assert!(
            update.changes[0].diff.contains("panic"),
            "{}",
            update.changes[0].diff
        );
        assert!(update.changes[0].diff.contains("+fn main() {}"));
    }

    #[test]
    fn a_plan_update_keeps_every_entry() {
        let note = SessionNotification::new(
            "s",
            SessionUpdate::Plan(Plan::new(vec![
                PlanEntry::new(
                    "Add the route",
                    PlanEntryPriority::High,
                    PlanEntryStatus::Pending,
                ),
                PlanEntry::new(
                    "Write the test",
                    PlanEntryPriority::Low,
                    PlanEntryStatus::Completed,
                ),
            ])),
        );
        let update = note_to_update(&note).unwrap_or_else(|| panic!("update"));
        assert_eq!(update.kind, crate::UpdateKind::Plan);
        assert_eq!(update.plan.len(), 2);
        assert_eq!(update.plan[0].content, "Add the route");
        assert_eq!(update.plan[0].priority, "high");
        assert_eq!(update.plan[0].status, "pending");
        assert_eq!(update.plan[1].content, "Write the test");
        assert_eq!(update.plan[1].priority, "low");
        assert_eq!(update.plan[1].status, "completed");
        assert!(crate::desk::lines_from(std::slice::from_ref(&update)).is_empty());
        assert_eq!(
            crate::desk::plan_from(std::slice::from_ref(&update))
                .steps
                .len(),
            2
        );
    }

    fn markdown_plan() -> crate::AgentUpdate {
        let note = SessionNotification::new(
            "s",
            SessionUpdate::PlanUpdate(PlanUpdate::new(PlanUpdateContent::markdown(
                "plan-mode",
                "# Test plan\n\nShip it.\n",
            ))),
        );
        note_to_update(&note).unwrap_or_else(|| panic!("markdown plan"))
    }

    fn checklist_plan() -> crate::AgentUpdate {
        let note = SessionNotification::new(
            "s",
            SessionUpdate::PlanUpdate(PlanUpdate::new(PlanUpdateContent::items(
                "plan",
                vec![PlanEntry::new(
                    "Write the test",
                    PlanEntryPriority::High,
                    PlanEntryStatus::Pending,
                )],
            ))),
        );
        note_to_update(&note).unwrap_or_else(|| panic!("checklist"))
    }

    #[test]
    fn a_claude_plan_file_write_opens_the_document() {
        let note = SessionNotification::new(
            "s",
            SessionUpdate::ToolCall(ToolCall::new("call-plan", "Write").raw_input(
                serde_json::json!({
                    "file_path": "/home/nick/.claude/plans/humble-greeting-yeti.md",
                    "content": "# Test plan\n\nShip it.\n"
                }),
            )),
        );
        let update = note_to_update(&note).unwrap_or_else(|| panic!("update"));
        assert_eq!(update.plan_title, "Test plan");
        assert!(update.plan_body.contains("Ship it."));
        assert!(update.replace_body);
        let plan = crate::desk::plan_from(std::slice::from_ref(&update));
        assert!(plan.body.contains("Ship it."));
    }

    #[test]
    fn a_cursor_plan_field_opens_the_document_and_the_todos() {
        let note = SessionNotification::new(
            "s",
            SessionUpdate::ToolCall(ToolCall::new("call-plan", "Create plan").raw_input(
                serde_json::json!({
                    "plan": "# Add the route\n\n## Overview\n\nShip the route.\n",
                    "todos": [{ "content": "Add the route", "status": "pending" }]
                }),
            )),
        );
        let update = note_to_update(&note).unwrap_or_else(|| panic!("update"));
        assert_eq!(update.plan_title, "Add the route");
        assert!(update.plan_body.contains("Ship the route."));
        assert_eq!(update.plan.len(), 1);
        assert_eq!(update.plan[0].content, "Add the route");
    }

    #[test]
    fn a_workspace_plans_file_opens_the_document() {
        let note = SessionNotification::new(
            "s",
            SessionUpdate::ToolCall(ToolCall::new("call-plan", "Write").raw_input(
                serde_json::json!({
                    "file_path": "docs/plans/test-plan.md",
                    "content": "# Test Plan (scratch)\n\nDo not implement it.\n"
                }),
            )),
        );
        let update = note_to_update(&note).unwrap_or_else(|| panic!("update"));
        assert_eq!(update.plan_title, "Test Plan (scratch)");
        assert!(update.plan_body.contains("Do not implement it."));
    }

    #[test]
    fn an_ordinary_write_does_not_open_a_plan() {
        let note = SessionNotification::new(
            "s",
            SessionUpdate::ToolCall(ToolCall::new("call-1", "Write").raw_input(
                serde_json::json!({
                    "file_path": "/work/src/main.rs",
                    "content": "# Not a plan\n"
                }),
            )),
        );
        let update = note_to_update(&note).unwrap_or_else(|| panic!("update"));
        assert!(update.plan_body.is_empty());
        assert!(!update.replace_body);
    }

    #[test]
    fn a_plan_file_update_reads_the_plan_directory() {
        let dir = std::env::temp_dir().join(".cursor").join("plans");
        std::fs::create_dir_all(&dir).unwrap_or_else(|error| panic!("dir: {error:?}"));
        let path = dir.join("route.md");
        std::fs::write(&path, "# Route\n\nShip it.\n")
            .unwrap_or_else(|error| panic!("write: {error:?}"));
        let note = SessionNotification::new(
            "s",
            SessionUpdate::PlanUpdate(PlanUpdate::new(PlanUpdateContent::Markdown(
                PlanMarkdown::new("plan-mode", "").path(path.clone()),
            ))),
        );
        let update = note_to_update(&note).unwrap_or_else(|| panic!("file plan"));
        assert_eq!(update.plan_title, "Route");
        assert!(update.plan_body.contains("Ship it."));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_markdown_plan_keeps_the_document_and_an_empty_list() {
        let update = markdown_plan();
        assert!(update.replace_body);
        assert!(!update.replace_steps);
        assert!(update.plan.is_empty());
        assert_eq!(update.plan_title, "Test plan");
        assert!(update.plan_body.contains("Ship it."));
        let plan = crate::desk::plan_from(std::slice::from_ref(&update));
        assert!(plan.steps.is_empty());
        assert!(plan.body.contains("Ship it."));
    }

    #[test]
    fn an_items_plan_replaces_the_todos_and_keeps_the_document() {
        let plan = crate::desk::plan_from(&[markdown_plan(), checklist_plan()]);
        assert_eq!(plan.steps.len(), 1);
        assert_eq!(plan.steps[0].content, "Write the test");
        assert!(plan.body.contains("Ship it."));
    }

    #[test]
    fn removing_the_document_keeps_the_todos() {
        let removed = note_to_update(&SessionNotification::new(
            "s",
            SessionUpdate::PlanRemoved(PlanRemoved::new("plan-mode")),
        ))
        .unwrap_or_else(|| panic!("removed"));
        let plan = crate::desk::plan_from(&[markdown_plan(), checklist_plan(), removed]);
        assert!(plan.body.is_empty());
        assert_eq!(plan.steps.len(), 1);
        assert_eq!(plan.steps[0].content, "Write the test");
    }

    #[test]
    fn an_empty_legacy_plan_clears_the_document_and_the_todos() {
        let clear = note_to_update(&SessionNotification::new(
            "s",
            SessionUpdate::Plan(Plan::new(vec![])),
        ))
        .unwrap_or_else(|| panic!("clear"));
        assert!(!clear.replace_body);
        assert!(!clear.replace_steps);
        let plan = crate::desk::plan_from(&[markdown_plan(), checklist_plan(), clear]);
        assert!(plan.body.is_empty());
        assert!(plan.steps.is_empty());
    }

    #[test]
    fn a_text_tool_call_has_no_file_change() {
        let note = SessionNotification::new(
            "s",
            SessionUpdate::ToolCall(ToolCall::new("call-2", "Read file").content(vec![
                ToolCallContent::from(ContentBlock::Text(TextContent::new("hello"))),
            ])),
        );
        let update = note_to_update(&note).unwrap_or_else(|| panic!("update"));
        assert!(update.changes.is_empty());
        assert!(update.tool_output.contains("hello"));
    }

    #[test]
    fn a_command_update_is_stored_and_not_a_transcript_line() {
        let note = SessionNotification::new(
            SessionId::new("s"),
            SessionUpdate::AvailableCommandsUpdate(AvailableCommandsUpdate::new(vec![
                AvailableCommand::new("compact", "Summarize this conversation"),
                AvailableCommand::new("review", "Review the diff").input(
                    AvailableCommandInput::Unstructured(UnstructuredCommandInput::new(
                        "what to review",
                    )),
                ),
            ])),
        );
        assert!(note_to_update(&note).is_none());
        let list = commands_from(&note).unwrap_or_else(|| panic!("command list"));
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "compact");
        assert_eq!(list[0].description, "Summarize this conversation");
        assert_eq!(list[0].hint, "");
        assert_eq!(list[1].name, "review");
        assert_eq!(list[1].hint, "what to review");
        let text = SessionNotification::new(
            SessionId::new("s"),
            SessionUpdate::AgentMessageChunk(agent_client_protocol::v1::schema::ContentChunk::new(
                agent_client_protocol::v1::schema::ContentBlock::Text(
                    agent_client_protocol::v1::schema::TextContent::new("hello"),
                ),
            )),
        );
        assert!(commands_from(&text).is_none());
        assert!(note_to_update(&text).is_some());
    }

    #[test]
    fn a_null_command_input_still_lists_the_command() {
        let note: SessionNotification = serde_json::from_value(serde_json::json!({
            "sessionId": "s1",
            "update": {
                "sessionUpdate": "available_commands_update",
                "availableCommands": [
                    {
                        "name": "compact",
                        "description": "Compact the conversation",
                        "input": null
                    },
                    {
                        "name": "review",
                        "description": "Review the diff",
                        "input": { "hint": "[path]" }
                    }
                ]
            }
        }))
        .unwrap_or_else(|error| panic!("command update: {error:?}"));
        let list = commands_from(&note).unwrap_or_else(|| panic!("command list"));
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "compact");
        assert_eq!(list[0].hint, "");
        assert_eq!(list[1].name, "review");
        assert_eq!(list[1].hint, "[path]");
    }

    #[test]
    fn cursor_login_is_the_only_auth_call() {
        let cursor = AuthMethod::Agent(AuthMethodAgent::new("cursor_login", "Cursor Login"));
        let other = AuthMethod::Agent(AuthMethodAgent::new("default-auth", "Default"));
        assert!(offers_cursor_login(&[cursor]));
        assert!(!offers_cursor_login(&[other]));
        assert!(!offers_cursor_login(&[]));
    }

    #[test]
    fn a_missing_delete_capability_stays_local() {
        assert!(!supports_delete(&AgentCapabilities::new()));
        let advertised = AgentCapabilities::new().session_capabilities(
            SessionCapabilities::new().delete(SessionDeleteCapabilities::new()),
        );
        assert!(supports_delete(&advertised));
    }

    #[test]
    fn a_session_request_includes_the_mancer_server() -> Result<(), String> {
        let mcp = McpCommand {
            command: PathBuf::from("/usr/lib/mancer/mancer-mcp"),
            socket: PathBuf::from("/run/user/1000/mancer/mancerd.sock"),
        };
        let created = new_session_request(std::path::Path::new("/work"), Some(&mcp), None);
        let loaded =
            load_session_request("thread", std::path::Path::new("/work"), Some(&mcp), None);
        assert_mancer(&created.mcp_servers, "/usr/lib/mancer/mancer-mcp")?;
        assert_mancer(&loaded.mcp_servers, "/usr/lib/mancer/mancer-mcp")?;
        assert!(created.system_prompt.is_none());
        assert!(loaded.system_prompt.is_none());
        assert!(
            new_session_request(std::path::Path::new("/work"), None, None)
                .mcp_servers
                .is_empty()
        );
        assert!(
            mancer_stdio(
                std::path::Path::new("mancer-mcp"),
                &mcp.socket,
                std::path::Path::new("/work")
            )
            .is_none()
        );
        Ok(())
    }

    fn assert_mancer(servers: &[McpServer], command: &str) -> Result<(), String> {
        assert_eq!(servers.len(), 1);
        let McpServer::Stdio(stdio) = &servers[0] else {
            return Err("the server is not stdio".to_string());
        };
        assert_eq!(stdio.name, "mancer");
        assert!(stdio.command.is_absolute());
        assert_eq!(stdio.command, PathBuf::from(command));
        assert_eq!(
            stdio.args,
            vec![
                "/run/user/1000/mancer/mancerd.sock".to_string(),
                "/work".to_string()
            ]
        );
        Ok(())
    }

    #[test]
    fn a_session_request_carries_the_system_prompt_when_asked() -> Result<(), String> {
        let text = compose_system("Prefer small diffs.");
        assert!(text.contains("The desk is the Mancer window this chat is in."));
        assert!(text.contains("retrieved reference"));
        assert!(text.contains("`mancer_services`"));
        assert!(text.contains("`mancer_reviews`"));
        assert!(text.contains("These tools stay on the coordinating agent."));
        assert!(text.contains("A child does not have them."));
        assert!(text.contains(
            "Start, stop, restart, delete, status, and logs for a desk service use `mancer_services`."
        ));
        assert!(text.contains("The run command must listen on ${port}."));
        assert!(text.contains("Delete stops the service and removes the record."));
        assert!(text.contains("Prefer small diffs."));
        assert!(!compose_system("  ").contains("Prefer small diffs."));
        let Some(prompt) = system_prompt(Some(&text)) else {
            return Err("missing system prompt".to_string());
        };
        assert_eq!(
            prompt.mode,
            agent_client_protocol::v1::schema::SystemPromptMode::Append
        );
        let ContentBlock::Text(block) = &prompt.content[0] else {
            return Err("the block is not text".to_string());
        };
        assert!(block.text.contains("Prefer small diffs."));
        let created = new_session_request(std::path::Path::new("/work"), None, Some(&text));
        let loaded =
            load_session_request("thread", std::path::Path::new("/work"), None, Some(&text));
        assert!(created.system_prompt.is_some());
        assert!(loaded.system_prompt.is_some());
        assert!(system_prompt(None).is_none());
        assert!(system_prompt(Some("  ")).is_none());
        assert!(!offers_system_prompt(&AgentCapabilities::new()));
        let advertised = AgentCapabilities::new().session_capabilities(
            SessionCapabilities::new().system_prompt(
                agent_client_protocol::v1::schema::SessionSystemPromptCapabilities::new(),
            ),
        );
        assert!(offers_system_prompt(&advertised));
        Ok(())
    }

    #[test]
    fn a_method_not_found_stays_local() {
        assert!(unsupported_method(
            &agent_client_protocol::Error::method_not_found()
        ));
        assert!(!unsupported_method(
            &agent_client_protocol::Error::internal_error()
        ));
    }

    #[test]
    fn permission_ask_retains_allow_once_and_allow_always_with_fallback() {
        let call = ToolCallUpdate::new(
            "call-1",
            ToolCallUpdateFields::new()
                .title("Run command")
                .raw_input(serde_json::json!({ "command": "cargo test" })),
        );
        let full = RequestPermissionRequest::new(
            "s-1",
            call.clone(),
            vec![
                PermissionOption::new("opt-once", "Allow once", PermissionOptionKind::AllowOnce),
                PermissionOption::new(
                    "opt-always",
                    "Allow always",
                    PermissionOptionKind::AllowAlways,
                ),
                PermissionOption::new("opt-deny", "Deny", PermissionOptionKind::RejectOnce),
            ],
        );
        let ask = permission_ask(&full);
        assert_eq!(ask.allow_once_id, "opt-once");
        assert_eq!(ask.allow_always_id, "opt-always");
        assert_eq!(ask.deny_id, "opt-deny");
        assert_eq!(ask.command.as_deref(), Some("cargo test"));
        assert!(ask.input.contains("cargo test"));
        assert_eq!(ask.select_option(Decision::Allow), "opt-once");
        assert_eq!(ask.select_option(Decision::AllowAlways), "opt-always");
        assert_eq!(ask.select_option(Decision::Deny), "opt-deny");

        let once_only = RequestPermissionRequest::new(
            "s-1",
            call,
            vec![
                PermissionOption::new("opt-once", "Allow once", PermissionOptionKind::AllowOnce),
                PermissionOption::new("opt-deny", "Deny", PermissionOptionKind::RejectOnce),
            ],
        );
        let fallback_ask = permission_ask(&once_only);
        assert_eq!(fallback_ask.allow_once_id, "opt-once");
        assert!(fallback_ask.allow_always_id.is_empty());
        assert_eq!(
            fallback_ask.select_option(Decision::AllowAlways),
            "opt-once"
        );
        assert!(choice_question_ask(&full).is_none());
        assert!(choice_question_ask(&once_only).is_none());
    }

    #[test]
    fn a_select_permission_becomes_a_choice_question() {
        let call = ToolCallUpdate::new(
            "call-2",
            ToolCallUpdateFields::new().title("Which plan action adds a task?"),
        );
        let request = RequestPermissionRequest::new(
            "s-1",
            call,
            vec![
                PermissionOption::new(
                    "add_task",
                    "Create a new task in the plan",
                    PermissionOptionKind::AllowOnce,
                ),
                PermissionOption::new(
                    "update",
                    "Overwrite the whole plan",
                    PermissionOptionKind::AllowOnce,
                ),
            ],
        );
        let Some(ask) = choice_question_ask(&request) else {
            panic!("choice question");
        };
        assert_eq!(ask.prompt, "Which plan action adds a task?");
        assert_eq!(ask.choices.len(), 2);
        assert_eq!(ask.choices[0].value, "add_task");
        assert_eq!(ask.choices[0].label, "Create a new task in the plan");
    }

    #[test]
    fn a_text_question_keeps_the_prompt() {
        use agent_client_protocol::v1::schema::{
            ElicitationFormMode, ElicitationSchema, ElicitationSessionScope,
        };
        let request = CreateElicitationRequest::new(
            ElicitationFormMode::new(
                ElicitationSessionScope::new("s-1"),
                ElicitationSchema::new().string("answer", true),
            ),
            "What is your favorite color?",
        );
        let Some(ask) = question_ask(&request) else {
            panic!("text form");
        };
        assert_eq!(ask.prompt, "What is your favorite color?");

        let other = CreateElicitationRequest::new(
            ElicitationFormMode::new(
                ElicitationSessionScope::new("s-1"),
                ElicitationSchema::new().boolean("ok", true),
            ),
            "Continue?",
        );
        assert!(question_ask(&other).is_none());
    }

    #[tokio::test]
    async fn cancel_turn_sends_cancel_notification_while_prompt_is_in_flight()
    -> Result<(), AcpError> {
        let prompt_started = Arc::new(Notify::new());
        let cancelled = Arc::new(Notify::new());
        let cancelled_session = Arc::new(Mutex::new(String::new()));

        let agent = Agent
            .v1()
            .on_receive_request(
                async |init: InitializeRequest, responder, _cx| {
                    responder.respond(InitializeResponse::new(init.protocol_version))
                },
                on_receive_request!(),
            )
            .on_receive_request(
                async |_req: NewSessionRequest, responder, _cx| {
                    responder.respond(NewSessionResponse::new("thread-live"))
                },
                on_receive_request!(),
            )
            .on_receive_notification(
                {
                    let cancelled = Arc::clone(&cancelled);
                    let cancelled_session = Arc::clone(&cancelled_session);
                    async move |note: CancelNotification, _cx| {
                        *lock(&cancelled_session) = note.session_id.0.to_string();
                        cancelled.notify_waiters();
                        Ok(())
                    }
                },
                on_receive_notification!(),
            )
            .on_receive_request(
                {
                    let prompt_started = Arc::clone(&prompt_started);
                    let cancelled = Arc::clone(&cancelled);
                    async move |req: PromptRequest, responder, cx| {
                        let prompt_started = Arc::clone(&prompt_started);
                        let cancelled = Arc::clone(&cancelled);
                        let inner_cx = cx.clone();
                        cx.spawn(async move {
                            let ask = RequestPermissionRequest::new(
                                req.session_id.clone(),
                                ToolCallUpdate::new(
                                    "tc-1",
                                    ToolCallUpdateFields::new().title("Run check"),
                                ),
                                vec![
                                    PermissionOption::new(
                                        "once",
                                        "Once",
                                        PermissionOptionKind::AllowOnce,
                                    ),
                                    PermissionOption::new(
                                        "always",
                                        "Always",
                                        PermissionOptionKind::AllowAlways,
                                    ),
                                    PermissionOption::new(
                                        "deny",
                                        "Deny",
                                        PermissionOptionKind::RejectOnce,
                                    ),
                                ],
                            );
                            let perm = inner_cx.send_request(ask).block_task().await?;
                            if perm.outcome
                                != RequestPermissionOutcome::Selected(
                                    agent_client_protocol::v1::schema::SelectedPermissionOutcome::new(
                                        "always",
                                    ),
                                )
                            {
                                return Err(agent_client_protocol::Error::internal_error());
                            }
                            let waiter = cancelled.notified();
                            prompt_started.notify_waiters();
                            waiter.await;
                            responder.respond(PromptResponse::new(StopReason::Cancelled))
                        })
                    }
                },
                on_receive_request!(),
            );

        let handle = AgentHandle::launch_transport(
            agent,
            PathBuf::from("/tmp"),
            None,
            String::new(),
            |_ask| Decision::AllowAlways,
            |_ask| QuestionAnswer::Cancel,
        )
        .await?;

        let started_waiter = prompt_started.notified();
        let prompt_handle = handle.clone();
        let prompt_task =
            tokio::spawn(async move { prompt_handle.prompt_async("hold open", |_u| {}).await });

        started_waiter.await;
        handle.cancel_turn(Some("thread-live")).await?;
        let out = prompt_task
            .await
            .map_err(|error| AcpError::Message(error.to_string()))??;
        assert!(out.assistant.is_empty());
        assert_eq!(lock(&cancelled_session).as_str(), "thread-live");
        Ok(())
    }

    #[test]
    fn usage_update_maps_context_window_and_skips_zero_size() {
        let note = SessionNotification::new(
            "s",
            SessionUpdate::UsageUpdate(agent_client_protocol::v1::schema::UsageUpdate::new(
                68_000, 200_000,
            )),
        );
        let mapped = note_to_update(&note);
        assert_eq!(mapped, Some(crate::AgentUpdate::usage(68_000, 200_000)));
        assert_eq!(crate::UpdateKind::Usage.as_str(), "usage");

        let mut meta = serde_json::Map::new();
        meta.insert(
            "harn".to_string(),
            serde_json::json!({
                "promptTokens": 16_950,
                "cachedTokens": 15_104,
            }),
        );
        let cached = SessionNotification::new(
            "s",
            SessionUpdate::UsageUpdate(
                agent_client_protocol::v1::schema::UsageUpdate::new(16_950, 1_000_000).meta(meta),
            ),
        );
        assert_eq!(
            note_to_update(&cached),
            Some(crate::AgentUpdate::usage_with_cache(
                16_950,
                1_000_000,
                Some(16_950),
                Some(15_104),
            ))
        );

        let empty = SessionNotification::new(
            "s",
            SessionUpdate::UsageUpdate(agent_client_protocol::v1::schema::UsageUpdate::new(
                1_000, 0,
            )),
        );
        assert_eq!(note_to_update(&empty), None);
    }
}
