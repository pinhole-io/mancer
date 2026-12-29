use super::tool::source_name;
use super::*;

pub(super) fn note_turn(hub: &Hub, source: &TurnSource, ok: bool, error: &str) {
    let (agent, bot_id) = match source {
        TurnSource::Agent { agent, .. } => (agent.clone(), String::new()),
        TurnSource::Bot { bot_id, .. } => (String::new(), bot_id.as_str().to_string()),
        TurnSource::Chief { .. } => (String::new(), String::new()),
    };
    hub.push_bus(
        "turn.finished",
        EventPayload {
            source: source_name(source),
            agent,
            bot_id,
            thread_id: source.thread_id().to_string(),
            error: error.chars().take(500).collect(),
            ok,
            ..EventPayload::default()
        },
    );
}

#[allow(clippy::too_many_arguments)]
pub(super) fn fail_turn(
    hub: &Hub,
    conn_id: Option<ConnId>,
    id: u64,
    source: &TurnSource,
    jobs: &JobHost,
    run: Option<u64>,
    name: Option<&str>,
    reply_tx: &mut Option<oneshot::Sender<Result<TurnReply, String>>>,
    message: &str,
) {
    crate::log_line(&format!("turn failed: {message}"));
    if let Some(tx) = reply_tx.take() {
        let _ = tx.send(Err(message.to_string()));
    }
    if let (Some(run), Some(name)) = (run, name) {
        note_answer(jobs, hub, source, run, message);
        hub.send_event(ServerNotice::Job {
            id: name.to_string(),
        });
        hub.send_event(ServerNotice::Error {
            source: Some(source.clone()),
            message: cap(message),
        });
        hub.send_event(ServerNotice::TurnEnded {
            source: source.clone(),
        });
        note_turn(hub, source, false, message);
        return;
    }
    if message == "the turn was cancelled" {
        hub.send_event(ServerNotice::TurnEnded {
            source: source.clone(),
        });
        note_turn(hub, source, false, message);
        if let Some(cid) = conn_id {
            hub.send_result(cid, id, &serde_json::json!({}));
        }
        return;
    }
    hub.send_event(ServerNotice::Error {
        source: Some(source.clone()),
        message: cap(message),
    });
    hub.send_event(ServerNotice::TurnEnded {
        source: source.clone(),
    });
    note_turn(hub, source, false, message);
    if let Some(cid) = conn_id {
        hub.send_error(cid, Some(id), CODE_TURN, "the turn failed");
    }
}
