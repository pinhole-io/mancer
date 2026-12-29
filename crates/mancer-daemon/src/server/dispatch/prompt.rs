use super::*;

pub(super) fn dispatch_prompt(
    conn_id: ConnId,
    id: u64,
    session_id: &SessionId,
    target: TurnSource,
    text: String,
    resume_user: Option<u32>,
    parts: &SharedParts,
) {
    if let Err((code, message)) = parts.hub.check_session(conn_id, session_id) {
        parts.hub.send_error(conn_id, Some(id), code, message);
        return;
    }
    if resume_user.is_some() && matches!(target, TurnSource::Agent { .. }) {
        parts.hub.send_error(
            conn_id,
            Some(id),
            CODE_PARAMS,
            "resume_user is only supported on chief and bot threads",
        );
        return;
    }
    let shared = parts.clone();
    tokio::spawn(async move {
        let exec = match &target {
            TurnSource::Agent { agent, thread_id } => {
                wait_boot_async(&shared.roster).await;
                let agent_key = agent.clone();
                let thread_key = thread_id.clone();
                let prompt = text.clone();
                let made = tokio::task::spawn_blocking(move || {
                    crate::worktree::materialize(&agent_key, &thread_key, &prompt)
                })
                .await;
                if let Ok(Ok(Some(row))) = made {
                    agents::retarget_folder(
                        &shared.roster,
                        agent,
                        thread_id,
                        std::path::Path::new(&row.path),
                        &row.id,
                    );
                }
                let (name, brain, folder) = {
                    let mut guard = lock(&shared.roster);
                    let res = guard.thread_brain(Some(agent), thread_id);
                    if let Ok((ref n, _, _)) = res {
                        guard.touch(n, thread_id);
                    }
                    match res {
                        Ok(tuple) => tuple,
                        Err(message) => {
                            shared
                                .hub
                                .send_error(conn_id, Some(id), CODE_TURN, &message);
                            return;
                        }
                    }
                };
                TurnExec::Agent {
                    roster: Arc::clone(&shared.roster),
                    brain,
                    agent_name: name,
                    thread_id: thread_id.clone(),
                    folder,
                }
            }
            TurnSource::Bot { bot_id, thread_id } => TurnExec::Bot {
                bots: Arc::clone(&shared.bots),
                bot_id: bot_id.clone(),
                thread_id: thread_id.clone(),
                folder: None,
                unattended: false,
                resume_user,
            },
            TurnSource::Chief { thread_id } => TurnExec::Chief {
                chief: Arc::clone(&shared.chief),
                thread_id: thread_id.clone(),
                folder: None,
                unattended: false,
                resume_user,
            },
        };

        let cancel = match shared.hub.try_begin_turn(target.clone(), None) {
            Ok(token) => token,
            Err(message) => {
                shared.hub.send_error(conn_id, Some(id), CODE_TURN, message);
                return;
            }
        };

        spawn_turn_task(
            Arc::clone(&shared.hub),
            TurnJob {
                id,
                conn_id: Some(conn_id),
                source: target,
                text,
                lua: Arc::clone(&shared.lua),
                memory: Arc::clone(&shared.memory),
                porque: shared.porque.clone(),
                turn_runtime: shared.turn_runtime.clone(),
                job_run: None,
                job_name: None,
                jobs: Arc::clone(&shared.jobs),
                live: true,
                reply_tx: None,
                cancel,
                exec,
            },
        );
    });
}

pub(super) fn dispatch_cancel(
    conn_id: ConnId,
    id: u64,
    session_id: &SessionId,
    target: TurnSource,
    parts: &SharedParts,
) {
    if let Err((code, message)) = parts.hub.check_session(conn_id, session_id) {
        parts.hub.send_error(conn_id, Some(id), code, message);
        return;
    }
    let hub = Arc::clone(&parts.hub);
    let bots = Arc::clone(&parts.bots);
    hub.note_signal(Some(crate::porque::cancelled_turn_signal(&target)));
    tokio::spawn(async move {
        if let Some((_tok, acp_cancel)) = hub.cancel_turn_source(&target)
            && let Some((handle, tid)) = acp_cancel
        {
            let _ = handle.cancel_turn(Some(&tid)).await;
        }
        if let TurnSource::Bot { bot_id, .. } = &target {
            let _ = bots.cancel_turn(bot_id).await;
        }
        hub.send_result(conn_id, id, &serde_json::json!({}));
    });
}
