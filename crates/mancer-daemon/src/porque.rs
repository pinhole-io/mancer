//! Ask Porque which context belongs on the next prompt.

use std::sync::Arc;
use std::time::Duration;

use porque::app::AppState;
use porque::config::PorqueConfig;
use porque::turn::{TurnContextPacket, TurnEngine};
use uuid::Uuid;

const MANCER_PORQUE_NAMESPACE: Uuid = Uuid::from_u128(0x6d61_6e63_6572_4d45_8d4f_5259_0000_0001);

/// A missing database must not stall the desk. The daemon runs without memory.
const OPEN_WAIT: Duration = Duration::from_secs(2);

pub(crate) async fn open() -> Option<Arc<TurnEngine>> {
    let config = PorqueConfig::from_env_for_external_agent().ok()?;
    let opened = tokio::time::timeout(OPEN_WAIT, AppState::build(config)).await;
    match opened {
        Ok(Ok(state)) => Some(state.turn_engine),
        _ => None,
    }
}

pub(crate) async fn choose(
    engine: &TurnEngine,
    session: &str,
    input: &str,
) -> Option<TurnContextPacket> {
    let session_id = session_id(session);
    engine
        .ensure_session(session_id, serde_json::json!({ "mancer_thread": session }))
        .await
        .ok()?;
    engine
        .prepare_turn_context(session_id, input, "text", None, &[], &[])
        .await
        .ok()
}

pub(crate) async fn store(
    engine: &TurnEngine,
    session: &str,
    input: &str,
    response: &str,
    context: &TurnContextPacket,
) -> bool {
    engine
        .persist_external_turn(session_id(session), input, response, "text", context)
        .await
        .is_ok()
}

fn session_id(session: &str) -> Uuid {
    Uuid::new_v5(&MANCER_PORQUE_NAMESPACE, session.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::session_id;

    #[test]
    fn each_thread_keeps_its_own_session() {
        let one = session_id("thread-a");
        let two = session_id("thread-b");
        assert_ne!(one, two);
        assert_eq!(session_id("thread-a"), one);
    }
}
