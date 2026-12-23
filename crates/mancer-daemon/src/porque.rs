//! Ask Porque which context belongs on the next prompt.

use std::sync::Arc;
use std::time::Duration;

use mancer_protocol::TurnSource;
use porque::config::PorqueConfig;
use porque::local_stack::StackReport;
use porque::turn::TurnContextPacket;
use porque::{AgentScope, AppState};
use uuid::Uuid;

const MANCER_PORQUE_NAMESPACE: Uuid = Uuid::from_u128(0x6d61_6e63_6572_4d45_8d4f_5259_0000_0001);

/// A missing database must not stall the desk. The daemon runs without memory.
const OPEN_WAIT: Duration = Duration::from_secs(2);

pub(crate) async fn open(stack: &StackReport) -> Option<Arc<AppState>> {
    let mut config = PorqueConfig::from_env_for_external_agent().ok()?;
    stack.apply_unset_urls(&mut config);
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

/// Store one interaction signal without blocking the desk.
pub(crate) fn spawn_signal(state: &Arc<AppState>, request: porque::turn::RecordSignalRequest) {
    let state = Arc::clone(state);
    tokio::spawn(async move {
        let session_id = request.session_id;
        if state
            .turn_engine
            .ensure_session(
                &AgentScope::Owner,
                session_id,
                serde_json::json!({ "mancer": true }),
            )
            .await
            .is_err()
        {
            eprintln!("mancerd: porque session unavailable");
            return;
        }
        if let Err(error) = state
            .feedback_handler
            .record_signal(&AgentScope::Owner, request)
            .await
        {
            eprintln!("mancerd: porque signal skipped: {error}");
        }
    });
}

/// Tool name and resource safe to store. Command text and raw input stay out.
#[must_use]
pub(crate) fn redacted_approval(
    request: &mancer_protocol::PermissionRequest,
) -> (String, Option<String>) {
    let tool = request.kind.as_str().to_string();
    let resource = request
        .resource
        .as_deref()
        .or(request.project.as_deref())
        .map(|value| clip_signal(value, 180))
        .filter(|value| !value.is_empty());
    (tool, resource)
}

pub(crate) fn approval_signal(
    request: &mancer_protocol::PermissionRequest,
    decision: mancer_protocol::Decision,
) -> Option<porque::turn::RecordSignalRequest> {
    use mancer_protocol::Decision;
    use porque::turn::{CommandScope, InteractionSignalKind, RecordSignalRequest, SignalDetector};

    let source = request.source.as_turn_source()?;
    let (tool, resource) = redacted_approval(request);
    let kind = match decision {
        Decision::Allow => InteractionSignalKind::CommandApproved {
            tool,
            resource,
            scope: CommandScope::Once,
        },
        Decision::AllowAlways => InteractionSignalKind::CommandApproved {
            tool,
            resource,
            scope: CommandScope::Project,
        },
        Decision::Deny => InteractionSignalKind::CommandDenied {
            tool,
            resource,
            scope: CommandScope::Once,
            reason: None,
        },
    };
    Some(RecordSignalRequest {
        session_id: session_id_for_source(&source),
        turn_id: None,
        kind,
        detector: SignalDetector::Runtime,
        source: "mancer".into(),
        target: "approval".into(),
        confidence: 1.0,
        severity: 0.8,
        domain: None,
    })
}

pub(crate) fn ignored_approval_signal(
    request: &mancer_protocol::PermissionRequest,
) -> Option<porque::turn::RecordSignalRequest> {
    use porque::turn::{InteractionSignalKind, RecordSignalRequest, SignalDetector};

    let source = request.source.as_turn_source()?;
    Some(RecordSignalRequest {
        session_id: session_id_for_source(&source),
        turn_id: None,
        kind: InteractionSignalKind::MessageIgnored {
            note: Some("approval_expired".into()),
        },
        detector: SignalDetector::Runtime,
        source: "mancer".into(),
        target: "approval".into(),
        confidence: 1.0,
        severity: 0.5,
        domain: None,
    })
}

pub(crate) fn cancelled_turn_signal(source: &TurnSource) -> porque::turn::RecordSignalRequest {
    use porque::turn::{InteractionSignalKind, RecordSignalRequest, SignalDetector};

    RecordSignalRequest {
        session_id: session_id_for_source(source),
        turn_id: None,
        kind: InteractionSignalKind::TurnCancelled {
            stage: Some("user".into()),
        },
        detector: SignalDetector::Runtime,
        source: "mancer".into(),
        target: "turn".into(),
        confidence: 1.0,
        severity: 0.6,
        domain: None,
    }
}

fn clip_signal(text: &str, max: usize) -> String {
    text.chars().take(max).filter(|ch| *ch != '\0').collect()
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

    #[test]
    fn approval_signal_drops_command_text_and_input() -> Result<(), String> {
        use mancer_protocol::{Decision, PermissionRequest, RequestId, RequestSource, ToolKind};

        let request = PermissionRequest {
            id: RequestId::new("1").map_err(|error| error.to_string())?,
            source: RequestSource::Chief {
                thread_id: "desk".into(),
            },
            kind: ToolKind::Execute,
            title: "Approve tool call: shell".into(),
            command: Some("rm -rf /secret-token".into()),
            path: Some("/tmp/secret-token".into()),
            project: Some("project://desk".into()),
            resource: None,
            input: "SECRET_INPUT".into(),
            expires_unix: None,
            requires_human: false,
        };
        let signal = super::approval_signal(&request, Decision::Deny).ok_or("missing signal")?;
        let rendered = format!("{:?}", signal.kind);
        if !rendered.contains("execute") || !rendered.contains("project://desk") {
            return Err(rendered);
        }
        if rendered.contains("secret-token") || rendered.contains("SECRET_INPUT") {
            return Err(format!("secret leaked: {rendered}"));
        }
        if super::approval_signal(
            &PermissionRequest {
                source: RequestSource::Mcp {
                    caller: "local".into(),
                },
                ..request
            },
            Decision::Allow,
        )
        .is_some()
        {
            return Err("mcp approval must not become a signal".into());
        }
        Ok(())
    }
}
