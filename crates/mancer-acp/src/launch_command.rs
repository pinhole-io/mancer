use super::desk_ask::{lock, send_ready};
use super::drive_note::drive;
use super::types::DriveSpec;
use super::*;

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

    pub(crate) async fn launch_transport<T, F, Q>(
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
}

pub(crate) fn command_text(raw: Option<&serde_json::Value>) -> Option<String> {
    let value = raw?;
    value
        .get("command")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
        .or_else(|| value.as_str().map(str::to_string))
}

pub(crate) fn map_kind(kind: Option<AcpToolKind>) -> ToolKind {
    match kind {
        Some(AcpToolKind::Read) => ToolKind::Read,
        Some(AcpToolKind::Edit) | Some(AcpToolKind::Delete) | Some(AcpToolKind::Move) => {
            ToolKind::Edit
        }
        Some(AcpToolKind::Fetch) | Some(AcpToolKind::Search) => ToolKind::Fetch,
        _ => ToolKind::Execute,
    }
}

pub(crate) fn json_body(value: Option<&serde_json::Value>) -> String {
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

pub(crate) fn tool_body(raw: Option<&serde_json::Value>, content: &[ToolCallContent]) -> String {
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

pub(crate) fn clip_body(text: String) -> String {
    const MAX: usize = 4_000;
    if text.chars().count() <= MAX {
        return text;
    }
    let mut out = text.chars().take(MAX).collect::<String>();
    out.push('\n');
    out.push('…');
    out
}

pub(crate) fn tool_update(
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

/// The full command list from one `available_commands_update`. Other notes return `None`.
pub(crate) fn commands_from(note: &SessionNotification) -> Option<Vec<desk::AcpCommand>> {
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

pub(crate) fn command_hint(input: Option<&AvailableCommandInput>) -> String {
    match input {
        Some(AvailableCommandInput::Unstructured(input)) => input.hint.clone(),
        _ => String::new(),
    }
}

pub(crate) fn acp_message(error: impl ToString) -> AcpError {
    AcpError::Message(error.to_string())
}
