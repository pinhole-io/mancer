use super::launch_command::{acp_message, command_text, json_body, map_kind};
use super::thread_model::{create_thread, delete_thread, list_sessions, load_thread};
use super::types::{FeedBox, OpenSession, ReadySlot};
use super::*;

impl AgentHandle {
    pub(crate) fn desk(&self, op: desk::DeskOp) -> Result<desk::DeskOut, AcpError> {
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

    pub(crate) async fn desk_async(&self, op: desk::DeskOp) -> Result<desk::DeskOut, AcpError> {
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

pub(crate) fn send_ready(slot: &ReadySlot, result: Result<(), AcpError>) {
    if let Some(sender) = slot
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .take()
    {
        let _ = sender.send(result);
    }
}

pub(crate) async fn desk_op(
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

/// A mode that decides alone becomes the mode that asks the client.
///
/// A failed `session/set_config_option` leaves the session in the agent mode.
pub(crate) async fn pin_ask_mode(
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

pub(crate) async fn set_option(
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

pub(crate) async fn answer_permission<F, Q, P>(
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

pub(crate) async fn answer_question<Q, P>(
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
pub(crate) fn question_ask(request: &CreateElicitationRequest) -> Option<QuestionAsk> {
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
pub(crate) fn choice_question_ask(request: &RequestPermissionRequest) -> Option<QuestionAsk> {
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

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

pub(crate) fn permission_ask(request: &RequestPermissionRequest) -> PermissionAsk {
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

pub(crate) fn option_id(options: &[PermissionOption], kinds: &[PermissionOptionKind]) -> String {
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
