use super::*;

pub(in super::super) fn spawn_event_forwarder(
    mut rx: broadcast::Receiver<BotTurnEvent>,
    store: BotStore,
    hub: Arc<Hub>,
    active_threads: Arc<StdMutex<HashMap<String, (BotId, String)>>>,
    cancel: CancellationToken,
) {
    tokio::spawn(async move {
        loop {
            let event = tokio::select! {
                biased;
                () = cancel.cancelled() => break,
                recv = rx.recv() => match recv {
                    Ok(ev) => ev,
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                },
            };

            match event {
                BotTurnEvent::TurnStarted {
                    bot_id, thread_id, ..
                } => {
                    if let Some(pid) = from_coven_id(&bot_id) {
                        active_threads
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .insert(
                                bot_id.as_str().to_string(),
                                (pid.clone(), thread_id.clone()),
                            );
                        hub.send_event(ServerNotice::TurnStarted {
                            source: TurnSource::Bot {
                                bot_id: pid,
                                thread_id,
                            },
                            text: String::new(),
                        });
                    }
                }
                BotTurnEvent::TextDelta { bot_id, delta } => {
                    if delta.is_empty() {
                        continue;
                    }
                    if let Some(source) = lookup_source(&active_threads, &bot_id) {
                        hub.send_event(ServerNotice::Assistant {
                            source,
                            text: clip_chars(&delta, 8_000),
                        });
                    }
                }
                BotTurnEvent::ReasoningDelta { bot_id, delta } => {
                    if delta.is_empty() {
                        continue;
                    }
                    if let Some(source) = lookup_source(&active_threads, &bot_id) {
                        hub.send_event(ServerNotice::Thinking {
                            source,
                            text: clip_chars(&delta, 8_000),
                        });
                    }
                }
                BotTurnEvent::ToolCallStarted {
                    bot_id,
                    call_id,
                    tool_name,
                    arguments,
                } => {
                    if let Some(source) = lookup_source(&active_threads, &bot_id) {
                        hub.send_event(ServerNotice::Tool {
                            source,
                            id: call_id,
                            text: clip_chars(&tool_name, 500),
                            input: arguments,
                            output: String::new(),
                            changes: Vec::new(),
                        });
                    }
                }
                BotTurnEvent::ToolCallFinished {
                    bot_id,
                    call_id,
                    tool_name,
                    ok,
                    result,
                    error,
                } => {
                    if let Some(source) = lookup_source(&active_threads, &bot_id) {
                        let output = if ok { result } else { error };
                        hub.send_event(ServerNotice::Tool {
                            source,
                            id: call_id,
                            text: clip_chars(&tool_name, 500),
                            input: String::new(),
                            output,
                            changes: Vec::new(),
                        });
                    }
                }
                BotTurnEvent::PresenceChanged { bot_id, presence } => {
                    if let coven::BotPresence::Errored { message } = &presence
                        && let Some(source) = lookup_source(&active_threads, &bot_id)
                        && !hub.is_source_busy(&source)
                    {
                        hub.push_bus(
                            "bot.errored",
                            mancer_lua::EventPayload {
                                source: "bot".to_string(),
                                bot_id: bot_id.as_str().to_string(),
                                error: message.chars().take(500).collect(),
                                ok: false,
                                ..mancer_lua::EventPayload::default()
                            },
                        );
                        hub.send_event(ServerNotice::Error {
                            source: Some(source.clone()),
                            message: cap(message),
                        });
                        hub.send_event(ServerNotice::TurnEnded { source });
                    }
                    if let Ok(summary) = store.get_bot(&bot_id).await
                        && let Some(proto) = from_coven_summary(&summary)
                    {
                        hub.send_event(ServerNotice::BotChanged { bot: proto });
                    }
                }
                BotTurnEvent::TakeoverRequested { bot_id, notice } => {
                    if let Some((pid, thread_id)) = lookup_pair(&active_threads, &bot_id) {
                        hub.push_bus(
                            "bot.takeover",
                            mancer_lua::EventPayload {
                                source: "bot".to_string(),
                                bot_id: pid.as_str().to_string(),
                                thread_id: thread_id.clone(),
                                ..mancer_lua::EventPayload::default()
                            },
                        );
                        hub.send_event(ServerNotice::TakeoverRequested {
                            bot_id: pid,
                            thread_id,
                            reason: notice.reason,
                            view_url: notice.view_url,
                            ws_url: notice.ws_url,
                        });
                    }
                }
                BotTurnEvent::TurnFinished {
                    bot_id, thread_id, ..
                } => {
                    active_threads
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .remove(bot_id.as_str());
                    if let Some(pid) = from_coven_id(&bot_id) {
                        let source = TurnSource::Bot {
                            bot_id: pid,
                            thread_id,
                        };
                        if !hub.is_source_busy(&source) {
                            hub.send_event(ServerNotice::TurnEnded { source });
                        }
                    }
                }
                BotTurnEvent::ApprovalRequested { .. } | BotTurnEvent::TakeoverReleased { .. } => {}
            }
        }
    });
}

pub(super) fn lookup_pair(
    active_threads: &StdMutex<HashMap<String, (BotId, String)>>,
    bot_id: &coven::BotId,
) -> Option<(BotId, String)> {
    let guard = active_threads.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(pair) = guard.get(bot_id.as_str()) {
        return Some(pair.clone());
    }
    drop(guard);
    from_coven_id(bot_id).map(|pid| (pid, coven::DEFAULT_THREAD_ID.to_string()))
}

pub(super) fn lookup_source(
    active_threads: &StdMutex<HashMap<String, (BotId, String)>>,
    bot_id: &coven::BotId,
) -> Option<TurnSource> {
    lookup_pair(active_threads, bot_id).map(|(pid, thread_id)| TurnSource::Bot {
        bot_id: pid,
        thread_id,
    })
}

pub(super) fn clip_chars(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}
