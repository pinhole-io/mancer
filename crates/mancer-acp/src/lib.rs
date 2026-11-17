//! Spawns an ACP agent and drives one prompt at a time.
//!
//! The client advertises permission requests. It does not advertise file or
//! terminal capabilities.

use std::path::PathBuf;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::schema::{
    ClientCapabilities, ContentBlock, FileSystemCapabilities, Implementation, InitializeRequest,
    NewSessionRequest, PermissionOption, PermissionOptionKind, PromptRequest,
    RequestPermissionOutcome, RequestPermissionRequest, RequestPermissionResponse,
    SelectedPermissionOutcome, SessionNotification, SessionUpdate, TextContent,
    ToolKind as AcpToolKind,
};
use agent_client_protocol::{
    AcpAgent, Client, Protocol, on_receive_notification, on_receive_request,
};
use mancer_protocol::{Decision, ToolKind};
use thiserror::Error;
use tokio::sync::{mpsc as async_mpsc, oneshot};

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
    pub path: Option<String>,
    pub allow_id: String,
    pub deny_id: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateKind {
    Assistant,
    ToolCall,
    Thinking,
    Plan,
    Other,
}

impl UpdateKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Assistant => "assistant",
            Self::ToolCall => "tool_call",
            Self::Thinking => "thinking",
            Self::Plan => "plan",
            Self::Other => "other",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentUpdate {
    pub kind: UpdateKind,
    pub text: String,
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

pub struct AgentHandle {
    jobs: async_mpsc::Sender<PromptJob>,
}

impl AgentHandle {
    pub async fn launch<F>(
        argv: Vec<String>,
        cwd: PathBuf,
        on_permission: F,
    ) -> Result<Self, AcpError>
    where
        F: Fn(PermissionAsk) -> Decision + Send + Sync + 'static,
    {
        if argv.is_empty() {
            return Err(AcpError::Message("the agent argv is empty".to_string()));
        }
        let (jobs_tx, jobs_rx) = async_mpsc::channel(4);
        let (ready_tx, ready_rx) = oneshot::channel();
        let ready = Arc::new(Mutex::new(Some(ready_tx)));
        let ready_task = Arc::clone(&ready);
        tokio::spawn(async move {
            let result = drive(argv, cwd, on_permission, jobs_rx, Arc::clone(&ready_task)).await;
            if let Err(error) = result {
                send_ready(&ready_task, Err(error));
            }
        });
        ready_rx
            .await
            .map_err(|_| AcpError::Message("the agent task stopped".to_string()))??;
        Ok(Self { jobs: jobs_tx })
    }

    pub fn prompt<F>(&self, text: &str, mut on_update: F) -> Result<TurnOutput, AcpError>
    where
        F: FnMut(AgentUpdate) + Send + 'static,
    {
        let (updates_tx, updates_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        self.jobs
            .blocking_send(PromptJob {
                text: text.to_string(),
                updates: updates_tx,
                done: done_tx,
            })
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

async fn drive<F>(
    argv: Vec<String>,
    cwd: PathBuf,
    on_permission: F,
    mut jobs: async_mpsc::Receiver<PromptJob>,
    ready: ReadySlot,
) -> Result<(), AcpError>
where
    F: Fn(PermissionAsk) -> Decision + Send + Sync + 'static,
{
    let agent = AcpAgent::from_args(argv).map_err(|error| AcpError::Message(error.to_string()))?;
    let on_permission = Arc::new(on_permission);
    let ready_for_session = Arc::clone(&ready);
    let updates: Arc<Mutex<Option<Sender<AgentUpdate>>>> = Arc::new(Mutex::new(None));
    let result = Client
        .v1()
        .name("mancerd")
        .on_receive_notification(
            {
                let updates = Arc::clone(&updates);
                async move |notification: SessionNotification, _connection| {
                    if let Some(update) = note_to_update(&notification) {
                        let sender = lock(&updates).clone();
                        if let Some(sender) = sender {
                            let _ = sender.send(update);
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
            connection.send_request(init).block_task().await?;
            let created = connection
                .send_request(NewSessionRequest::new(cwd))
                .block_task()
                .await?;
            send_ready(&ready_for_session, Ok(()));
            while let Some(job) = jobs.recv().await {
                *lock(&updates) = Some(job.updates);
                let response = connection
                    .send_request(PromptRequest::new(
                        created.session_id.clone(),
                        vec![ContentBlock::Text(TextContent::new(job.text))],
                    ))
                    .block_task()
                    .await;
                *lock(&updates) = None;
                let result = match response {
                    Ok(_) => Ok(TurnOutput {
                        assistant: String::new(),
                    }),
                    Err(error) => Err(AcpError::Message(error.to_string())),
                };
                let _ = job.done.send(result);
            }
            Ok(())
        })
        .await;
    result.map_err(acp_message)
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
    let decision = on_permission(ask);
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
        path: fields.locations.as_ref().and_then(|locations| {
            locations
                .first()
                .map(|location| location.path.display().to_string())
        }),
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

fn note_to_update(note: &SessionNotification) -> Option<AgentUpdate> {
    match &note.update {
        SessionUpdate::AgentMessageChunk(chunk) => match &chunk.content {
            ContentBlock::Text(text) => Some(AgentUpdate {
                kind: UpdateKind::Assistant,
                text: text.text.clone(),
            }),
            _ => None,
        },
        SessionUpdate::AgentThoughtChunk(chunk) => match &chunk.content {
            ContentBlock::Text(text) => Some(AgentUpdate {
                kind: UpdateKind::Thinking,
                text: text.text.clone(),
            }),
            _ => None,
        },
        SessionUpdate::ToolCall(call) => Some(AgentUpdate {
            kind: UpdateKind::ToolCall,
            text: call.title.clone(),
        }),
        SessionUpdate::ToolCallUpdate(update) => Some(AgentUpdate {
            kind: UpdateKind::ToolCall,
            text: update.fields.title.clone().unwrap_or_default(),
        }),
        SessionUpdate::Plan(_) => Some(AgentUpdate {
            kind: UpdateKind::Plan,
            text: String::new(),
        }),
        _ => None,
    }
}

fn acp_message(error: impl ToString) -> AcpError {
    AcpError::Message(error.to_string())
}
