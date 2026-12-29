use super::*;

pub(super) fn git_call(
    hub: &Arc<Hub>,
    conn_id: ConnId,
    id: u64,
    session: &SessionId,
    folder: String,
    op: GitOp,
) {
    if let Err((code, message)) = hub.check_session(conn_id, session) {
        hub.send_error(conn_id, Some(id), code, message);
        return;
    }
    let root = PathBuf::from(folder);
    let worker = Arc::clone(hub);
    tokio::task::spawn_blocking(move || match git::run(&root, op) {
        Ok(value) => worker.send_result(conn_id, id, &value),
        Err(message) => worker.send_error(conn_id, Some(id), CODE_INTERNAL, &message),
    });
}

pub(super) fn git_generate_call(
    hub: &Arc<Hub>,
    conn_id: ConnId,
    id: u64,
    session: &SessionId,
    folder: String,
    repo: String,
) {
    if let Err((code, message)) = hub.check_session(conn_id, session) {
        hub.send_error(conn_id, Some(id), code, message);
        return;
    }
    let worker = Arc::clone(hub);
    tokio::spawn(async move {
        let root = PathBuf::from(folder);
        let repo_key = repo.clone();
        let diff = tokio::task::spawn_blocking(move || git::message_diff(&root, &repo_key)).await;
        let message = match diff {
            Ok(Ok(text)) => git::ask_commit_message(&text).await,
            Ok(Err(message)) => Err(message),
            Err(_) => Err("the commit message call stopped".to_string()),
        };
        match message {
            Ok(text) => {
                let value = serde_json::json!({ "repo": repo, "message": text });
                worker.send_result(conn_id, id, &value);
            }
            Err(message) => worker.send_error(conn_id, Some(id), CODE_INTERNAL, &message),
        }
    });
}

pub(super) fn fs_call(
    hub: &Arc<Hub>,
    conn_id: ConnId,
    id: u64,
    session: &SessionId,
    folder: String,
    op: FsOp,
) {
    if let Err((code, message)) = hub.check_session(conn_id, session) {
        hub.send_error(conn_id, Some(id), code, message);
        return;
    }
    let root = PathBuf::from(folder);
    let worker = Arc::clone(hub);
    tokio::task::spawn_blocking(move || match fs::run(&root, op) {
        Ok(value) => worker.send_result(conn_id, id, &value),
        Err(message) => worker.send_error(conn_id, Some(id), CODE_INTERNAL, &message),
    });
}

pub(super) fn terminal_call(
    hub: &Arc<Hub>,
    conn_id: ConnId,
    id: u64,
    session: &SessionId,
    terminals: &Arc<TerminalHost>,
    call: TerminalCall,
) {
    if let Err((code, message)) = hub.check_session(conn_id, session) {
        hub.send_error(conn_id, Some(id), code, message);
        return;
    }
    let result = match call {
        TerminalCall::Open { folder, cols, rows } => {
            terminals.open(session, &PathBuf::from(folder), cols, rows)
        }
        TerminalCall::Write { terminal_id, data } => terminals.write(session, &terminal_id, &data),
        TerminalCall::Resize {
            terminal_id,
            cols,
            rows,
        } => terminals.resize(session, &terminal_id, cols, rows),
        TerminalCall::Close { terminal_id } => terminals.close(session, &terminal_id),
    };
    match result {
        Ok(value) => hub.send_result(conn_id, id, &value),
        Err(message) => hub.send_error(conn_id, Some(id), CODE_INTERNAL, &message),
    }
}

pub(super) fn job_call(
    hub: &Arc<Hub>,
    conn_id: ConnId,
    id: u64,
    session: &SessionId,
    jobs: &Arc<JobHost>,
    lua: &Arc<Runtime>,
    op: JobOp,
) {
    if let Err((code, message)) = hub.check_session(conn_id, session) {
        hub.send_error(conn_id, Some(id), code, message);
        return;
    }
    let worker = Arc::clone(hub);
    let jobs = Arc::clone(jobs);
    let lua = Arc::clone(lua);
    tokio::task::spawn_blocking(move || match jobs.run(&lua, op) {
        Ok(value) => worker.send_result(conn_id, id, &value),
        Err(message) => worker.send_error(conn_id, Some(id), CODE_INTERNAL, &message),
    });
}

pub(super) fn agent_name(target: &TurnSource) -> String {
    match target {
        TurnSource::Agent { agent, .. } => agent.clone(),
        TurnSource::Bot { bot_id, .. } => bot_id.as_str().to_string(),
        TurnSource::Chief { .. } => "chief".to_string(),
    }
}

pub(super) fn thread_call(
    call: ThreadCall<'_>,
    op: crate::thread_ops::ThreadOp,
    target: TurnSource,
) {
    let ThreadCall {
        hub,
        conn_id,
        id,
        session,
        roster,
        busy,
    } = call;
    if let Err((code, message)) = hub.check_session(conn_id, session) {
        hub.send_error(conn_id, Some(id), code, message);
        return;
    }
    if let Err(message) = crate::thread_ops::agent_of(&target) {
        hub.send_error(conn_id, Some(id), CODE_INTERNAL, &message);
        return;
    }
    let worker = Arc::clone(hub);
    let roster = Arc::clone(roster);
    tokio::task::spawn_blocking(move || match crate::thread_ops::run(&roster, busy, op) {
        Ok(value) => worker.send_result(conn_id, id, &value),
        Err(message) => worker.send_error(conn_id, Some(id), CODE_INTERNAL, &message),
    });
}

pub(super) fn toss_review(
    hub: &Arc<Hub>,
    conn_id: ConnId,
    id: u64,
    session: &SessionId,
    roster: &Arc<Mutex<crate::agents::Roster>>,
    folder: String,
    review_id: String,
) {
    if let Err((code, message)) = hub.check_session(conn_id, session) {
        hub.send_error(conn_id, Some(id), code, message);
        return;
    }
    let worker = Arc::clone(hub);
    let roster = Arc::clone(roster);
    let root = PathBuf::from(folder);
    let tossed = review_id.clone();
    tokio::task::spawn_blocking(
        move || match review::run(&root, ReviewOp::Toss(review_id)) {
            Ok(value) => {
                crate::thread_ops::archive_for_review(&roster, &tossed);
                worker.push_bus(
                    "review.tossed",
                    mancer_lua::EventPayload {
                        review_id: tossed,
                        ..mancer_lua::EventPayload::default()
                    },
                );
                worker.send_result(conn_id, id, &value)
            }
            Err(message) => worker.send_error(conn_id, Some(id), CODE_INTERNAL, &message),
        },
    );
}

pub(super) fn reviews_off(parts: &SharedParts) -> bool {
    !parts.services.reviews_enabled()
}

pub(super) fn review_call(
    hub: &Arc<Hub>,
    conn_id: ConnId,
    id: u64,
    session: &SessionId,
    folder: String,
    op: ReviewOp,
) {
    if let Err((code, message)) = hub.check_session(conn_id, session) {
        hub.send_error(conn_id, Some(id), code, message);
        return;
    }
    let event = match &op {
        ReviewOp::Accept(review_id) => Some(("review.accepted", review_id.clone())),
        ReviewOp::Toss(review_id) => Some(("review.tossed", review_id.clone())),
        ReviewOp::List | ReviewOp::Diff(_) | ReviewOp::Open => None,
    };
    let worker = Arc::clone(hub);
    let root = PathBuf::from(folder);
    tokio::task::spawn_blocking(move || match review::run(&root, op) {
        Ok(value) => {
            if let Some((name, review_id)) = event {
                worker.push_bus(
                    name,
                    mancer_lua::EventPayload {
                        review_id,
                        ..mancer_lua::EventPayload::default()
                    },
                );
            }
            worker.send_result(conn_id, id, &value)
        }
        Err(message) => worker.send_error(conn_id, Some(id), CODE_INTERNAL, &message),
    });
}

pub(super) fn service_call(
    hub: &Arc<Hub>,
    conn_id: ConnId,
    id: u64,
    session: &SessionId,
    services: &Arc<ServiceHost>,
    lua: &Arc<Runtime>,
    op: ServiceOp,
) {
    if let Err((code, message)) = hub.check_session(conn_id, session) {
        hub.send_error(conn_id, Some(id), code, message);
        return;
    }
    let worker = Arc::clone(hub);
    let services = Arc::clone(services);
    let lua = Arc::clone(lua);
    tokio::task::spawn_blocking(move || match services::run(&services, &lua, op) {
        Ok(value) => worker.send_result(conn_id, id, &value),
        Err(message) => worker.send_error(conn_id, Some(id), CODE_INTERNAL, &message),
    });
}
