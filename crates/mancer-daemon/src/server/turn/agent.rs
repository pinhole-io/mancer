use super::tool::{observe, remember_assistant};
use super::types::TurnLog;
use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) async fn run_agent_exec(
    hub: &Arc<Hub>,
    lua: &Arc<Runtime>,
    turn_runtime: &Handle,
    source: &TurnSource,
    scope: &HookScope,
    _turn_key: &str,
    _agent_name: &str,
    thread_id: &str,
    folder: &Path,
    log: &crate::thread_log::ThreadLog,
    brain: &Brain,
    prompt_text: &str,
    live: bool,
    cancel: CancellationToken,
) -> Result<String, String> {
    let harn_limit = matches!(brain, Brain::Harn(_)) || _agent_name == "harn";
    let prompt_text = if harn_limit {
        fit_harn_prompt(prompt_text).map_err(str::to_string)?
    } else {
        prompt_text.to_string()
    };
    let prompt_text = prompt_text.as_str();
    let failed = Arc::new(Mutex::new(None));
    let transcript = Arc::new(Mutex::new(String::new()));
    let after_tool = Arc::new(Mutex::new(false));
    let turn_log = TurnLog::open(log, _agent_name, thread_id, folder, prompt_text);

    match brain {
        Brain::Acp { handle, .. } => {
            hub.set_acp_cancel(source, handle.clone(), thread_id.to_string());
            let prompt = if handle.needs_system_fallback() {
                mancer_acp::wrap_system(&handle.system_text(), prompt_text)
            } else {
                prompt_text.to_string()
            };
            let prompt = if harn_limit {
                fit_harn_prompt(&prompt).map_err(str::to_string)?
            } else {
                prompt
            };
            let update_failed = Arc::clone(&failed);
            let update_transcript = Arc::clone(&transcript);
            let update_after_tool = Arc::clone(&after_tool);
            let update_hub = Arc::clone(hub);
            let update_lua = Arc::clone(lua);
            let update_source = source.clone();
            let update_scope = scope.clone();
            let update_log = turn_log.clone();
            let update_folder = folder.to_path_buf();

            let mut prompt_fut = Box::pin(handle.prompt_async(&prompt, move |update| {
                let shown = observe(
                    &update_lua,
                    &update_hub,
                    &update_source,
                    &update_scope,
                    &update,
                    &update_failed,
                );
                match update.kind {
                    UpdateKind::Assistant if !shown.is_empty() => {
                        remember_assistant(
                            &update_transcript,
                            &update_after_tool,
                            &update_hub,
                            &update_source,
                            &shown,
                            live,
                        );
                        update_log.push(LogKind::Assistant, &shown);
                    }
                    UpdateKind::ToolCall
                        if live
                            && (!shown.is_empty()
                                || !update.tool_input.is_empty()
                                || !update.tool_output.is_empty()
                                || !update.changes.is_empty()) =>
                    {
                        *lock(&update_after_tool) = true;
                        let changes = placed_changes(&update_folder, &update.changes);
                        update_hub.send_event(ServerNotice::Tool {
                            source: update_source.clone(),
                            id: update.tool_id.clone(),
                            text: clip(&shown, 500),
                            input: update.tool_input.clone(),
                            output: update.tool_output.clone(),
                            changes: changes.clone(),
                        });
                        update_log.tool(
                            &shown,
                            &update.tool_id,
                            &update.tool_input,
                            &update.tool_output,
                            &changes,
                        );
                    }
                    UpdateKind::Thinking if live && !shown.is_empty() => {
                        update_hub.send_event(ServerNotice::Thinking {
                            source: update_source.clone(),
                            text: clip(&shown, 8_000),
                        });
                        update_log.push(LogKind::Thinking, &shown);
                    }
                    UpdateKind::Plan => {
                        send_plan(
                            &update_hub,
                            update_source.clone(),
                            update.plan.clone(),
                            &update.plan_title,
                            &update.plan_body,
                            update.replace_body,
                            update.replace_steps,
                        );
                    }
                    UpdateKind::Usage => {
                        if let Some(usage) = update.usage
                            && usage.size > 0
                        {
                            update_hub.send_event(ServerNotice::Usage {
                                source: update_source.clone(),
                                used: usage.used,
                                size: usage.size,
                                prompt: usage.prompt,
                                cached: usage.cached,
                            });
                        }
                    }
                    UpdateKind::ToolCall => {
                        *lock(&update_after_tool) = true;
                    }
                    UpdateKind::Assistant
                    | UpdateKind::Thinking
                    | UpdateKind::User
                    | UpdateKind::Other => {}
                }
                if !update.plan_body.is_empty() && update.kind != UpdateKind::Plan {
                    send_plan(
                        &update_hub,
                        update_source.clone(),
                        update.plan.clone(),
                        &update.plan_title,
                        &update.plan_body,
                        false,
                        false,
                    );
                }
            }));

            let output = tokio::select! {
                biased;
                () = cancel.cancelled() => {
                    let _ = handle.cancel_turn(Some(thread_id)).await;
                    match tokio::time::timeout(Duration::from_secs(2), &mut prompt_fut).await {
                        Ok(Ok(out)) => Ok(out),
                        Ok(Err(err)) => Err(err.to_string()),
                        Err(_) => Err("the turn was cancelled".to_string()),
                    }
                }
                res = &mut prompt_fut => res.map_err(|err| err.to_string()),
            }?;

            if let Some(message) = lock(&failed).clone() {
                return Err(message);
            }
            let assistant = lock(&transcript).clone();
            if assistant.is_empty() {
                Ok(output.assistant)
            } else {
                Ok(assistant)
            }
        }
        Brain::Harn(session) => {
            let ask_lua = Arc::clone(lua);
            let ask_hub = Arc::clone(hub);
            let ask_handle = turn_runtime.clone();
            let ask_source = RequestSource::from(source.clone());
            let project = folder.to_path_buf();

            let update_failed = Arc::clone(&failed);
            let update_transcript = Arc::clone(&transcript);
            let update_after_tool = Arc::clone(&after_tool);
            let update_hub = Arc::clone(hub);
            let update_lua = Arc::clone(lua);
            let update_source = source.clone();
            let update_scope = scope.clone();
            let update_log = turn_log.clone();

            let prompt_fut = session.prompt(
                prompt_text,
                move |trace| match trace {
                    TurnTrace::Text(text) => {
                        if text.is_empty() {
                            return;
                        }
                        let update = mancer_acp::AgentUpdate::text(UpdateKind::Assistant, text);
                        let shown = observe(
                            &update_lua,
                            &update_hub,
                            &update_source,
                            &update_scope,
                            &update,
                            &update_failed,
                        );
                        if shown.is_empty() {
                            return;
                        }
                        remember_assistant(
                            &update_transcript,
                            &update_after_tool,
                            &update_hub,
                            &update_source,
                            &shown,
                            live,
                        );
                        update_log.push(LogKind::Assistant, &shown);
                    }
                    TurnTrace::Thinking(text) => {
                        if text.is_empty() {
                            return;
                        }
                        let update = mancer_acp::AgentUpdate::text(UpdateKind::Thinking, text);
                        let shown = observe(
                            &update_lua,
                            &update_hub,
                            &update_source,
                            &update_scope,
                            &update,
                            &update_failed,
                        );
                        if shown.is_empty() {
                            return;
                        }
                        update_log.push(LogKind::Thinking, &shown);
                        if !live {
                            return;
                        }
                        update_hub.send_event(ServerNotice::Thinking {
                            source: update_source.clone(),
                            text: clip(&shown, 8_000),
                        });
                    }
                    TurnTrace::Plan(draw) => {
                        let entries = draw
                            .steps
                            .into_iter()
                            .map(|step| PlanStep {
                                content: step.content,
                                priority: step.priority,
                                status: step.status,
                            })
                            .collect();
                        send_plan(
                            &update_hub,
                            update_source.clone(),
                            entries,
                            &draw.title,
                            &draw.body,
                            false,
                            false,
                        );
                    }
                    TurnTrace::Usage {
                        used,
                        size,
                        prompt,
                        cached,
                    } => {
                        if live && size > 0 {
                            update_hub.send_event(ServerNotice::Usage {
                                source: update_source.clone(),
                                used,
                                size,
                                prompt,
                                cached,
                            });
                        }
                    }
                    TurnTrace::Tool(text) => {
                        *lock(&update_after_tool) = true;
                        if text.is_empty() {
                            return;
                        }
                        let update = mancer_acp::AgentUpdate::text(UpdateKind::ToolCall, text);
                        let shown = observe(
                            &update_lua,
                            &update_hub,
                            &update_source,
                            &update_scope,
                            &update,
                            &update_failed,
                        );
                        if shown.is_empty() {
                            return;
                        }
                        update_log.tool(&shown, "", "", "", &[]);
                        if !live {
                            return;
                        }
                        update_hub.send_event(ServerNotice::Tool {
                            source: update_source.clone(),
                            id: String::new(),
                            text: clip(&shown, 500),
                            input: String::new(),
                            output: String::new(),
                            changes: Vec::new(),
                        });
                    }
                },
                move |ask| {
                    tool_decision(
                        &ask_lua,
                        &ask_hub,
                        &ask_handle,
                        ask_source.clone(),
                        &project,
                        ask,
                    )
                },
            );

            let reply = tokio::select! {
                biased;
                () = cancel.cancelled() => return Err("the turn was cancelled".to_string()),
                res = prompt_fut => res.map_err(|err| err.to_string())?,
            };

            if let Some(message) = lock(&failed).clone() {
                return Err(message);
            }
            if !reply.streamed && !reply.text.is_empty() {
                remember_assistant(&transcript, &after_tool, hub, source, &reply.text, live);
            }
            Ok(reply.text)
        }
    }
}
