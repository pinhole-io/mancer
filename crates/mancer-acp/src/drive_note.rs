use super::desk_ask::{answer_permission, answer_question, desk_op, lock, send_ready};
use super::launch_command::{acp_message, commands_from, tool_update};
use super::plan::{
    attach_harness_plan, attach_plan_document, plan_operation, plan_update, removed_plan,
};
use super::thread_model::{create_thread, offers_cursor_login, supports_delete};
use super::types::{DriveSpec, Feed, FeedBox, OpenSession, ReadySlot};
use super::*;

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

pub(crate) async fn drive<T, F, Q>(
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

pub(crate) fn note_to_update(note: &SessionNotification) -> Option<AgentUpdate> {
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
pub(crate) fn cache_from_usage_meta(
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
