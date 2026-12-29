use super::*;

pub(super) fn bot_call(
    hub: &Arc<Hub>,
    conn_id: ConnId,
    id: u64,
    session: &SessionId,
    bots: &Arc<BotHost>,
    op: BotOp,
) {
    if let Err((code, message)) = hub.check_session(conn_id, session) {
        hub.send_error(conn_id, Some(id), code, message);
        return;
    }
    let worker = Arc::clone(hub);
    let bots = Arc::clone(bots);
    tokio::spawn(async move {
        let result: Result<serde_json::Value, String> = match op {
            BotOp::List => bots
                .list_bots()
                .await
                .and_then(|v| serde_json::to_value(v).map_err(|e| e.to_string())),
            BotOp::Save(cfg) => bots
                .save_bot(cfg)
                .await
                .and_then(|v| serde_json::to_value(v).map_err(|e| e.to_string())),
            BotOp::Delete(bot_id) => bots
                .delete_bot(&bot_id)
                .await
                .map(|()| serde_json::json!({})),
            BotOp::Wake { bot_id, prompt } => bots
                .wake_bot(&bot_id, prompt)
                .await
                .and_then(|v| serde_json::to_value(v).map_err(|e| e.to_string())),
            BotOp::Pause(bot_id) => bots
                .pause_bot(&bot_id)
                .await
                .and_then(|v| serde_json::to_value(v).map_err(|e| e.to_string())),
            BotOp::LiveView {
                bot_id,
                interactive,
            } => bots
                .open_live_view(&bot_id, interactive)
                .await
                .and_then(|v| serde_json::to_value(v).map_err(|e| e.to_string())),
            BotOp::ReleaseTakeover(bot_id) => bots
                .release_takeover(&bot_id)
                .await
                .map(|()| serde_json::json!({})),
        };
        match result {
            Ok(val) => worker.send_result(conn_id, id, &val),
            Err(message) => worker.send_error(conn_id, Some(id), CODE_INTERNAL, &message),
        }
    });
}
