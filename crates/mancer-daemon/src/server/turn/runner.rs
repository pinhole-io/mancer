use super::agent::run_agent_exec;
use super::fail::{fail_turn, note_turn};
use super::tool::{
    MAX_CHECKPOINTS, actor_name, current_model_async, emit_notes, emit_update, hook_fields,
    source_name,
};
use super::types::TurnSourceGuard;
use super::*;

pub(super) async fn run_turn_async(hub: Arc<Hub>, job: TurnJob) {
    let TurnJob {
        id,
        conn_id,
        source,
        text,
        lua,
        memory,
        porque,
        turn_runtime,
        job_run,
        job_name,
        jobs,
        live,
        mut reply_tx,
        cancel,
        exec,
    } = job;

    let mut guard = TurnSourceGuard::new(&hub, source.clone());
    if live && !text.is_empty() {
        hub.send_event(ServerNotice::TurnStarted {
            source: source.clone(),
            text: text.chars().take(8_000).collect(),
        });
    }
    let turn_seq = hub.next_turn_id();
    let turn_key = format!("{}:{turn_seq}", crate::porque::source_key(&source));
    let native = !matches!(source, TurnSource::Agent { .. });
    let actor = actor_name(&source);

    let chosen = choose_context_async(&porque, &memory, &turn_key, &source, &text, native).await;
    match lua.reload_if_changed() {
        Ok(Reload::Failed(message)) => {
            hub.send_event(ServerNotice::Error {
                source: Some(source.clone()),
                message: cap(&message),
            });
            hub.send_event(crate::server::lua_config_event(vec![message]));
        }
        Ok(Reload::Applied) => {
            if let Ok(config) = lua.worktrees() {
                crate::worktree::set_settings(config);
            }
            if let Ok(issues) = lua.config_issues() {
                hub.send_event(crate::server::lua_config_event(issues));
            }
        }
        Ok(Reload::Same) | Err(_) => {}
    }

    let (project, unattended, thread_id) = hook_fields(&exec, job_run.is_some());
    let scope = HookScope {
        session: turn_key.clone(),
        agent: actor.clone(),
        native_memory: native,
        source: source_name(&source),
        thread_id,
        project,
        unattended,
    };
    let effect = match lua.prepare_scoped(&scope, &text) {
        Ok(effect) => effect,
        Err(error) => {
            fail_turn(
                &hub,
                conn_id,
                id,
                &source,
                &jobs,
                job_run,
                job_name.as_deref(),
                &mut reply_tx,
                &error.to_string(),
            );
            return;
        }
    };
    emit_notes(&hub, &source, &effect.notes);
    if let Some(message) = effect.aborted {
        fail_turn(
            &hub,
            conn_id,
            id,
            &source,
            &jobs,
            job_run,
            job_name.as_deref(),
            &mut reply_tx,
            &message,
        );
        return;
    }
    if effect.injected && live {
        hub.send_event(ServerNotice::Memory {
            source: source.clone(),
            marker: MemoryMarker::Injected,
            text: "memory injected".to_string(),
        });
    }

    let title_target = match &exec {
        TurnExec::Agent {
            brain,
            agent_name,
            thread_id,
            ..
        } if hub.titles.get(agent_name, thread_id).is_none() => {
            let model = current_model_async(brain).await;
            Some((agent_name.clone(), thread_id.clone(), model))
        }
        _ => None,
    };

    let outcome = match exec {
        TurnExec::Agent {
            roster,
            brain,
            agent_name,
            thread_id,
            folder,
        } => {
            let record_acp = matches!(brain.as_ref(), Brain::Acp { .. });
            brain.set_thread_id(&thread_id);
            let log = crate::agents::logs(&roster);
            let res = run_agent_exec(
                &hub,
                &lua,
                &turn_runtime,
                &source,
                &scope,
                &turn_key,
                &agent_name,
                &thread_id,
                &folder,
                &log,
                &brain,
                &effect.text,
                live,
                cancel,
            )
            .await;
            if record_acp && let Ok(body) = &res {
                crate::agents::note_completed_turn(&roster, &agent_name, &thread_id, &text, body);
            }
            res
        }
        TurnExec::Bot {
            bots,
            bot_id,
            thread_id,
            folder,
            unattended,
            resume_user,
        } => {
            let (done_tx, done_rx) = oneshot::channel::<()>();
            let cancel_bots = Arc::clone(&bots);
            let cancel_bid = bot_id.clone();
            let cancel_tok = cancel.clone();
            tokio::spawn(async move {
                tokio::select! {
                    () = cancel_tok.cancelled() => {
                        let _ = cancel_bots.cancel_turn(&cancel_bid).await;
                    }
                    _ = done_rx => {}
                }
            });
            let res = bots
                .run_prompt(
                    &bot_id,
                    &thread_id,
                    &effect.text,
                    folder.as_deref(),
                    unattended,
                    resume_user,
                )
                .await;
            let _ = done_tx.send(());
            res
        }
        TurnExec::Chief {
            chief,
            thread_id,
            folder,
            unattended,
            resume_user,
        } => {
            chief
                .run_prompt(
                    &thread_id,
                    &effect.text,
                    folder.as_deref(),
                    unattended,
                    resume_user,
                    cancel,
                )
                .await
        }
    };

    let body = match outcome {
        Ok(body) => body,
        Err(message) => {
            fail_turn(
                &hub,
                conn_id,
                id,
                &source,
                &jobs,
                job_run,
                job_name.as_deref(),
                &mut reply_tx,
                &message,
            );
            return;
        }
    };

    if !native && let (Some(state), Some(pkt)) = (&porque, chosen.as_ref()) {
        let _ = crate::porque::store(
            state,
            &AgentScope::Owner,
            "mancerd",
            &source,
            &text,
            &body,
            pkt,
        )
        .await;
    }

    let record = format!("{text}\n{body}");
    let before = memory.writes();
    match lua.finish_scoped(TurnEnd {
        scope: scope.clone(),
        transcript: record,
        prompt: text.clone(),
        reply: body.clone(),
        ok: true,
    }) {
        Ok(finish_effect) => {
            emit_update(&hub, &source, &finish_effect);
            if memory.writes() != before {
                hub.send_event(ServerNotice::Memory {
                    source: source.clone(),
                    marker: MemoryMarker::Saved,
                    text: "memory saved".to_string(),
                });
            }
            if let Some(message) = finish_effect.aborted {
                fail_turn(
                    &hub,
                    conn_id,
                    id,
                    &source,
                    &jobs,
                    job_run,
                    job_name.as_deref(),
                    &mut reply_tx,
                    &message,
                );
                return;
            }
        }
        Err(error) => {
            fail_turn(
                &hub,
                conn_id,
                id,
                &source,
                &jobs,
                job_run,
                job_name.as_deref(),
                &mut reply_tx,
                &error.to_string(),
            );
            return;
        }
    }

    if let Some(tx) = reply_tx.take() {
        let reply_text: String = body.chars().take(4_000).collect();
        let _ = tx.send(Ok(TurnReply {
            thread: source.thread_id().to_string(),
            text: reply_text,
        }));
    }

    if let (Some(run), Some(name)) = (job_run, job_name.as_deref()) {
        note_answer(&jobs, &hub, &source, run, &body);
        hub.send_event(ServerNotice::Job {
            id: name.to_string(),
        });
    } else if let Some(cid) = conn_id {
        hub.send_result(cid, id, &serde_json::json!({}));
    }

    hub.send_event(ServerNotice::TurnEnded {
        source: source.clone(),
    });
    note_turn(&hub, &source, true, "");
    guard.release();

    if let Some((agent_name, thread_id, model)) = title_target
        && let Some(title) = crate::titles::name_message(&model, &text).await
    {
        hub.titles.remember(&agent_name, &thread_id, &title);
    }
}

impl TurnState {
    pub(super) fn flush(&mut self) {
        let Some(kind) = self.pending_kind.take() else {
            return;
        };
        let text = std::mem::take(&mut self.pending);
        if text.is_empty() {
            return;
        }
        let actor = if kind == LogKind::User {
            "user".to_string()
        } else {
            self.agent.clone()
        };
        let _ = self.append_as(&actor, kind, &text, "", &[]);
    }

    pub(super) fn append_changes(
        &mut self,
        kind: LogKind,
        text: &str,
        tool_id: &str,
        changes: &[FileChange],
    ) -> Result<(), String> {
        let actor = if kind == LogKind::User {
            "user".to_string()
        } else {
            self.agent.clone()
        };
        self.append_as(&actor, kind, text, tool_id, changes)
    }

    pub(super) fn append_as(
        &mut self,
        actor: &str,
        kind: LogKind,
        text: &str,
        tool_id: &str,
        changes: &[FileChange],
    ) -> Result<(), String> {
        self.log.append(
            &self.agent,
            &self.thread_id,
            crate::thread_log::LogDraft {
                actor: actor.to_string(),
                kind,
                text: text.to_string(),
                tool_id: tool_id.to_string(),
                paths: Vec::new(),
                commit: String::new(),
                parent: 0,
                changes: changes.to_vec(),
            },
        )?;
        Ok(())
    }

    pub(super) fn checkpoint(&mut self) {
        if self.review_id.is_empty() || self.checkpoints >= MAX_CHECKPOINTS {
            return;
        }
        let Ok(Some(captured)) =
            crate::checkpoint::capture(&self.folder, &self.review_id, &self.agent)
        else {
            return;
        };
        self.checkpoints += 1;
        let _ =
            crate::thread_ops::record_capture(&self.log, &self.agent, &self.thread_id, &captured);
    }
}
