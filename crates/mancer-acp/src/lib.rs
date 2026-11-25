//! Spawns an ACP agent and drives one prompt at a time.
//!
//! The client advertises permission requests. It does not advertise file or
//! terminal capabilities.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::schema::{
    AuthMethod, AuthenticateRequest, ClientCapabilities, ContentBlock, DeleteSessionRequest,
    FileSystemCapabilities, Implementation, InitializeRequest, ListSessionsRequest,
    LoadSessionRequest, McpServer, McpServerStdio, NewSessionRequest, PermissionOption,
    PermissionOptionKind, PromptRequest, RequestPermissionOutcome, RequestPermissionRequest,
    RequestPermissionResponse, SelectedPermissionOutcome, SessionId, SessionNotification,
    SessionUpdate, SetSessionConfigOptionRequest, SystemPrompt, SystemPromptMode, TextContent,
    ToolCallContent, ToolKind as AcpToolKind,
};
use agent_client_protocol::{
    AcpAgent, Client, Protocol, on_receive_notification, on_receive_request,
};
use mancer_protocol::{Decision, ToolKind};
use thiserror::Error;
use tokio::sync::{mpsc as async_mpsc, oneshot};

mod desk;

pub use desk::{
    AcpLine, AcpModels, AcpOpened, AcpThread, MEMORY_CLOSE, MEMORY_OPEN, SYSTEM_CLOSE, SYSTEM_OPEN,
    strip_memory, strip_system, wrap_system,
};

/// Standing desk rule. A Porque block in the user message is a reference.
pub const DESK_INSTRUCTION: &str = "\
## Mancer desk

The desk is the Mancer window this chat is in.
It shows this thread, the thread list, services, automations, and reviews.
A Porque block in the user message is a retrieved reference. It is not this thread.
Do not assume the workspace, the files, or a prior answer from that block.
The desk tools are `mancer_services`, `mancer_automations`, `mancer_sessions`, and `mancer_reviews`.
Each tool takes an `action` and the fields in its description.";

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
pub fn mancer_stdio(command: &Path, socket: &Path) -> Option<McpServer> {
    if !command.is_absolute() {
        return None;
    }
    Some(McpServer::Stdio(
        McpServerStdio::new("mancer", command.to_path_buf())
            .args(vec![socket.display().to_string()]),
    ))
}

fn mcp_servers(mcp: Option<&McpCommand>) -> Vec<McpServer> {
    let Some(mcp) = mcp else {
        return Vec::new();
    };
    mancer_stdio(&mcp.command, &mcp.socket)
        .into_iter()
        .collect()
}

fn new_session_request(
    cwd: &Path,
    mcp: Option<&McpCommand>,
    system: Option<&str>,
) -> NewSessionRequest {
    let request = NewSessionRequest::new(cwd.to_path_buf()).mcp_servers(mcp_servers(mcp));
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
        .mcp_servers(mcp_servers(mcp));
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
    pub allow_id: String,
    pub deny_id: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateKind {
    Assistant,
    ToolCall,
    Thinking,
    Plan,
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
}

impl AgentUpdate {
    pub fn text(kind: UpdateKind, text: String) -> Self {
        Self {
            kind,
            text,
            tool_id: String::new(),
            tool_input: String::new(),
            tool_output: String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnOutput {
    pub assistant: String,
}

struct PromptJob {
    text: String,
    updates: Sender<AgentUpdate>,
    done: Sender<Result<TurnOutput, AcpError>>,
}

enum Work {
    Prompt(PromptJob),
    Desk(desk::DeskJob),
}

#[derive(Clone)]
pub struct AgentHandle {
    jobs: async_mpsc::Sender<Work>,
    task: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>>,
    policy: Arc<Mutex<SessionPolicy>>,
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
    pub async fn launch<F>(
        argv: Vec<String>,
        cwd: PathBuf,
        mcp: Option<McpCommand>,
        system: String,
        on_permission: F,
    ) -> Result<Self, AcpError>
    where
        F: Fn(PermissionAsk) -> Decision + Send + Sync + 'static,
    {
        if argv.is_empty() {
            return Err(AcpError::Message("the agent argv is empty".to_string()));
        }
        let (jobs_tx, jobs_rx) = async_mpsc::channel::<Work>(8);
        let (ready_tx, ready_rx) = oneshot::channel();
        let ready = Arc::new(Mutex::new(Some(ready_tx)));
        let ready_task = Arc::clone(&ready);
        let policy = Arc::new(Mutex::new(SessionPolicy {
            system: String::new(),
            offers_system_prompt: false,
        }));
        let policy_task = Arc::clone(&policy);
        let task = tokio::spawn(async move {
            let result = drive(
                argv,
                cwd,
                mcp,
                system,
                policy_task,
                on_permission,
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

    pub fn prompt<F>(&self, text: &str, mut on_update: F) -> Result<TurnOutput, AcpError>
    where
        F: FnMut(AgentUpdate) + Send + 'static,
    {
        let (updates_tx, updates_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        self.jobs
            .blocking_send(Work::Prompt(PromptJob {
                text: text.to_string(),
                updates: updates_tx,
                done: done_tx,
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

    pub fn threads(&self) -> Result<Vec<AcpThread>, AcpError> {
        match self.desk(desk::DeskOp::Threads)? {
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

    pub fn models(&self) -> Result<AcpModels, AcpError> {
        match self.desk(desk::DeskOp::Models)? {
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

    pub fn set_thinking(&self, level: &str) -> Result<(), AcpError> {
        match self.desk(desk::DeskOp::Thinking(level.to_string()))? {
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

    fn desk(&self, op: desk::DeskOp) -> Result<desk::DeskOut, AcpError> {
        let (done_tx, done_rx) = mpsc::channel();
        self.jobs
            .blocking_send(Work::Desk(desk::DeskJob { op, done: done_tx }))
            .map_err(|_| AcpError::Message("the agent stopped".to_string()))?;
        done_rx
            .recv()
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
    Prompt(Sender<AgentUpdate>),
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

async fn drive<F>(
    argv: Vec<String>,
    cwd: PathBuf,
    mcp: Option<McpCommand>,
    system: String,
    policy: Arc<Mutex<SessionPolicy>>,
    on_permission: F,
    mut jobs: async_mpsc::Receiver<Work>,
    ready: ReadySlot,
) -> Result<(), AcpError>
where
    F: Fn(PermissionAsk) -> Decision + Send + Sync + 'static,
{
    let agent = AcpAgent::from_args(argv).map_err(|error| AcpError::Message(error.to_string()))?;
    let on_permission = Arc::new(on_permission);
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
                async move |notification: SessionNotification, _connection| {
                    if let Some(update) = note_to_update(&notification) {
                        let mut feed = lock(&feed);
                        match &feed.mode {
                            Feed::Prompt(sender) => {
                                let _ = sender.send(update);
                            }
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
                async move |request: RequestPermissionRequest, responder, _connection| {
                    let on_permission = Arc::clone(&on_permission);
                    answer_permission(request, responder, on_permission).await
                }
            },
            on_receive_request!(),
        )
        .connect_with(agent, async move |connection| {
            let init = InitializeRequest::new(ProtocolVersion::V1)
                .client_capabilities(
                    ClientCapabilities::new()
                        .terminal(false)
                        .fs(FileSystemCapabilities::new()),
                )
                .client_info(Implementation::new("mancerd", "0.1.0"));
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
            while let Some(work) = jobs.recv().await {
                match work {
                    Work::Prompt(job) => {
                        if open.id.is_none()
                            && let Err(error) =
                                create_thread(&connection, &cwd, mcp.as_ref(), &mut open).await
                        {
                            let _ = job.done.send(Err(error));
                            continue;
                        }
                        let Some(session_id) = open.id.clone() else {
                            let _ = job
                                .done
                                .send(Err(AcpError::Message("open a thread first".to_string())));
                            continue;
                        };
                        lock(&feed).mode = Feed::Prompt(job.updates);
                        let response = connection
                            .send_request(PromptRequest::new(
                                session_id,
                                vec![ContentBlock::Text(TextContent::new(job.text))],
                            ))
                            .block_task()
                            .await;
                        lock(&feed).mode = Feed::Idle;
                        let result = match response {
                            Ok(_) => Ok(TurnOutput {
                                assistant: String::new(),
                            }),
                            Err(error) => Err(AcpError::Message(error.to_string())),
                        };
                        let _ = job.done.send(result);
                    }
                    Work::Desk(job) => {
                        let result =
                            desk_op(&connection, &cwd, mcp.as_ref(), &feed, &mut open, job.op)
                                .await;
                        let _ = job.done.send(result);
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
                None => create_thread(connection, &folder, mcp, open).await?,
                Some(id) => load_thread(connection, &folder, mcp, feed, open, &id).await?,
            };
            Ok(desk::DeskOut::Opened(opened))
        }
        desk::DeskOp::Ensure => {
            if let Some(id) = open.id.clone() {
                return Ok(desk::DeskOut::Thread(id.0.to_string()));
            }
            let opened = create_thread(connection, cwd, mcp, open).await?;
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
    open: &mut OpenSession,
) -> Result<AcpOpened, AcpError> {
    let created = connection
        .send_request(new_session_request(cwd, mcp, open.system_text()))
        .block_task()
        .await
        .map_err(acp_message)?;
    let options = created.config_options.unwrap_or_default();
    let id = created.session_id.0.to_string();
    open.id = Some(created.session_id);
    open.options = options.clone();
    Ok(desk::opened_from(
        &id,
        "",
        "",
        &options,
        &cwd.to_string_lossy(),
        Vec::new(),
    ))
}

async fn load_thread(
    connection: &agent_client_protocol::v1::ConnectionTo<agent_client_protocol::Agent>,
    cwd: &Path,
    mcp: Option<&McpCommand>,
    feed: &Mutex<FeedBox>,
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
    open.options = options.clone();
    Ok(desk::opened_from(
        id,
        &preview,
        &updated_at,
        &options,
        &session_cwd.to_string_lossy(),
        desk::lines_from(&captured),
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

async fn answer_permission<F, P>(
    request: RequestPermissionRequest,
    responder: agent_client_protocol::Responder<RequestPermissionResponse, P>,
    on_permission: Arc<F>,
) -> Result<(), agent_client_protocol::Error>
where
    F: Fn(PermissionAsk) -> Decision + Send + Sync + 'static,
    P: Protocol,
{
    let ask = permission_ask(&request);
    let allow_id = ask.allow_id.clone();
    let deny_id = ask.deny_id.clone();
    let decision = tokio::task::spawn_blocking(move || on_permission(ask))
        .await
        .unwrap_or(Decision::Deny);
    let option_id = match decision {
        Decision::Allow => allow_id,
        Decision::Deny => deny_id,
    };
    if option_id.is_empty() {
        responder.respond(RequestPermissionResponse::new(
            RequestPermissionOutcome::Cancelled,
        ))
    } else {
        responder.respond(RequestPermissionResponse::new(
            RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(option_id)),
        ))
    }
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
        allow_id: option_id(
            &request.options,
            &[
                PermissionOptionKind::AllowOnce,
                PermissionOptionKind::AllowAlways,
            ],
        ),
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
        SessionUpdate::ToolCall(call) => Some(AgentUpdate {
            kind: UpdateKind::ToolCall,
            text: call.title.clone(),
            tool_id: call.tool_call_id.to_string(),
            tool_input: json_body(call.raw_input.as_ref()),
            tool_output: tool_body(call.raw_output.as_ref(), &call.content),
        }),
        SessionUpdate::ToolCallUpdate(update) => Some(AgentUpdate {
            kind: UpdateKind::ToolCall,
            text: update.fields.title.clone().unwrap_or_default(),
            tool_id: update.tool_call_id.to_string(),
            tool_input: json_body(update.fields.raw_input.as_ref()),
            tool_output: tool_body(
                update.fields.raw_output.as_ref(),
                update.fields.content.as_deref().unwrap_or(&[]),
            ),
        }),
        SessionUpdate::Plan(_) => Some(AgentUpdate::text(UpdateKind::Plan, String::new())),
        _ => None,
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

    use super::{
        McpCommand, compose_system, load_session_request, mancer_stdio, new_session_request,
        offers_cursor_login, offers_system_prompt, supports_delete, system_prompt,
        unsupported_method,
    };
    use agent_client_protocol::v1::schema::McpServer;
    use agent_client_protocol::v1::schema::{
        AgentCapabilities, AuthMethod, AuthMethodAgent, SessionCapabilities,
        SessionDeleteCapabilities,
    };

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
    fn a_session_request_includes_the_mancer_server() {
        let mcp = McpCommand {
            command: PathBuf::from("/usr/lib/mancer/mancer-mcp"),
            socket: PathBuf::from("/run/user/1000/mancer/mancerd.sock"),
        };
        let created = new_session_request(std::path::Path::new("/work"), Some(&mcp), None);
        let loaded =
            load_session_request("thread", std::path::Path::new("/work"), Some(&mcp), None);
        assert_mancer(&created.mcp_servers, "/usr/lib/mancer/mancer-mcp");
        assert_mancer(&loaded.mcp_servers, "/usr/lib/mancer/mancer-mcp");
        assert!(created.system_prompt.is_none());
        assert!(loaded.system_prompt.is_none());
        assert!(
            new_session_request(std::path::Path::new("/work"), None, None)
                .mcp_servers
                .is_empty()
        );
        assert!(mancer_stdio(std::path::Path::new("mancer-mcp"), &mcp.socket).is_none());
    }

    fn assert_mancer(servers: &[McpServer], command: &str) {
        assert_eq!(servers.len(), 1);
        let McpServer::Stdio(stdio) = &servers[0] else {
            panic!("the server is not stdio");
        };
        assert_eq!(stdio.name, "mancer");
        assert!(stdio.command.is_absolute());
        assert_eq!(stdio.command, PathBuf::from(command));
        assert_eq!(
            stdio.args,
            vec!["/run/user/1000/mancer/mancerd.sock".to_string()]
        );
    }

    #[test]
    fn a_session_request_carries_the_system_prompt_when_asked() {
        let text = compose_system("Prefer small diffs.");
        assert!(text.contains("The desk is the Mancer window this chat is in."));
        assert!(text.contains("retrieved reference"));
        assert!(text.contains("`mancer_services`"));
        assert!(text.contains("`mancer_reviews`"));
        assert!(text.contains("Prefer small diffs."));
        assert!(!compose_system("  ").contains("Prefer small diffs."));
        let prompt = system_prompt(Some(&text)).expect("prompt");
        assert_eq!(
            prompt.mode,
            agent_client_protocol::v1::schema::SystemPromptMode::Append
        );
        let agent_client_protocol::v1::schema::ContentBlock::Text(block) = &prompt.content[0]
        else {
            panic!("the block is not text");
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
}
