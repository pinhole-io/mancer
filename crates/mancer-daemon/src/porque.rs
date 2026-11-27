//! Ask Porque which context belongs on the next prompt.

use std::sync::Arc;
use std::time::Duration;

use mancer_protocol::TurnSource;
use porque::config::PorqueConfig;
use porque::turn::TurnContextPacket;
use porque::{AgentScope, AppState};
use uuid::Uuid;

const MANCER_PORQUE_NAMESPACE: Uuid = Uuid::from_u128(0x6d61_6e63_6572_4d45_8d4f_5259_0000_0001);

/// A missing database must not stall the desk. The daemon runs without memory.
const OPEN_WAIT: Duration = Duration::from_secs(2);

pub(crate) async fn open() -> Option<Arc<AppState>> {
    let config = PorqueConfig::from_env_for_external_agent().ok()?;
    let opened = tokio::time::timeout(OPEN_WAIT, AppState::build(config)).await;
    match opened {
        Ok(Ok(state)) => Some(Arc::new(state)),
        _ => None,
    }
}

pub(crate) fn source_key(source: &TurnSource) -> String {
    match source {
        TurnSource::Agent { agent, thread_id } => format!("agent:{agent}:{thread_id}"),
        TurnSource::Bot { bot_id, thread_id } => format!("bot:{bot_id}:{thread_id}"),
        TurnSource::Chief { thread_id } => format!("chief:{thread_id}"),
    }
}

pub(crate) async fn choose(
    state: &AppState,
    scope: &AgentScope,
    source: &TurnSource,
    input: &str,
) -> Option<TurnContextPacket> {
    let key = source_key(source);
    let session_id = session_id_for_source(source);
    state
        .turn_engine
        .ensure_session(
            scope,
            session_id,
            serde_json::json!({ "mancer_thread": key }),
        )
        .await
        .ok()?;
    state
        .turn_engine
        .prepare_turn_context(scope, session_id, input, "text", None, &[], &[])
        .await
        .ok()
}

pub(crate) async fn store(
    state: &AppState,
    scope: &AgentScope,
    external_agent: &str,
    source: &TurnSource,
    input: &str,
    response: &str,
    context: &TurnContextPacket,
) -> bool {
    state
        .turn_engine
        .persist_external_turn(
            scope,
            session_id_for_source(source),
            external_agent,
            input,
            response,
            "text",
            context,
        )
        .await
        .is_ok()
}

pub(crate) fn session_id_for_source(source: &TurnSource) -> Uuid {
    let key = source_key(source);
    Uuid::new_v5(&MANCER_PORQUE_NAMESPACE, key.as_bytes())
}

#[cfg(test)]
mod tests {
    use mancer_protocol::{BotId, TurnSource};

    use super::{session_id_for_source, source_key};

    #[test]
    fn each_turn_source_hashes_without_collision() -> Result<(), String> {
        let agent_a = TurnSource::Agent {
            agent: "harn".to_string(),
            thread_id: "t-1".to_string(),
        };
        let agent_b = TurnSource::Agent {
            agent: "claude".to_string(),
            thread_id: "t-1".to_string(),
        };
        let bot = TurnSource::Bot {
            bot_id: BotId::new("qa-1").map_err(|err| err.to_string())?,
            thread_id: "t-1".to_string(),
        };
        let chief = TurnSource::Chief {
            thread_id: "t-1".to_string(),
        };
        assert_eq!(source_key(&agent_a), "agent:harn:t-1");
        assert_eq!(source_key(&bot), "bot:qa-1:t-1");
        assert_eq!(source_key(&chief), "chief:t-1");

        let id_agent_a = session_id_for_source(&agent_a);
        let id_agent_b = session_id_for_source(&agent_b);
        let id_bot = session_id_for_source(&bot);
        let id_chief = session_id_for_source(&chief);
        assert_ne!(id_agent_a, id_agent_b);
        assert_ne!(id_agent_a, id_bot);
        assert_ne!(id_agent_a, id_chief);
        assert_ne!(id_bot, id_chief);
        assert_eq!(session_id_for_source(&agent_a), id_agent_a);
        Ok(())
    }
}
