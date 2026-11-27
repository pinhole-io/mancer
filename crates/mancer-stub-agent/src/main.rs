//! A tiny ACP agent used to prove the core loop.
//!
//! On each prompt it asks to execute `echo` plus the prompt text, then replies with that text.

use std::sync::atomic::{AtomicU64, Ordering};

use agent_client_protocol::v1::schema::{
    AgentCapabilities, ContentBlock, ContentChunk, InitializeRequest, InitializeResponse,
    NewSessionRequest, NewSessionResponse, PermissionOption, PermissionOptionKind, PromptRequest,
    PromptResponse, RequestPermissionRequest, SessionCapabilities, SessionId, SessionNotification,
    SessionSystemPromptCapabilities, SessionUpdate, StopReason, ToolCallStatus, ToolCallUpdate,
    ToolCallUpdateFields, ToolKind,
};
use agent_client_protocol::{Agent, Stdio, on_receive_request};

static NEXT_SESSION: AtomicU64 = AtomicU64::new(1);

#[tokio::main(flavor = "current_thread")]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("mancer-stub-agent: {error}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), agent_client_protocol::Error> {
    Agent
        .v1()
        .name("stub")
        .on_receive_request(
            async |request: InitializeRequest, responder, _connection| {
                let capabilities = AgentCapabilities::new().session_capabilities(
                    SessionCapabilities::new()
                        .system_prompt(SessionSystemPromptCapabilities::new()),
                );
                responder
                    .respond(InitializeResponse::new(request.protocol_version).agent_capabilities(capabilities))
            },
            on_receive_request!(),
        )
        .on_receive_request(
            async |_request: NewSessionRequest, responder, _connection| {
                let seq = NEXT_SESSION.fetch_add(1, Ordering::Relaxed);
                let id = format!("stub-{}-{seq}", std::process::id());
                responder.respond(NewSessionResponse::new(SessionId::new(id)))
            },
            on_receive_request!(),
        )
        .on_receive_request(
            async |request: PromptRequest, responder, connection| {
                let session_id = request.session_id.clone();
                let prompt = prompt_text(&request);
                let command = echo_command(&prompt);
                let connection = connection.clone();
                connection
                    .send_request(RequestPermissionRequest::new(
                        session_id.clone(),
                        ToolCallUpdate::new(
                            "echo",
                            ToolCallUpdateFields::new()
                                .title(format!("Run {command}"))
                                .kind(ToolKind::Execute)
                                .status(ToolCallStatus::Pending)
                                .raw_input(serde_json::json!({ "command": command })),
                        ),
                        vec![
                            PermissionOption::new("allow", "Allow", PermissionOptionKind::AllowOnce),
                            PermissionOption::new(
                                "allow_always",
                                "Allow Always",
                                PermissionOptionKind::AllowAlways,
                            ),
                            PermissionOption::new("deny", "Deny", PermissionOptionKind::RejectOnce),
                        ],
                    ))
                    .on_receiving_result(async move |permission| {
                        let permission = permission?;
                        let allowed = matches!(
                            &permission.outcome,
                            agent_client_protocol::v1::schema::RequestPermissionOutcome::Selected(selected)
                                if matches!(selected.option_id.0.as_ref(), "allow" | "allow_always")
                        );
                        let text = if allowed {
                            prompt
                        } else {
                            format!("{prompt} was denied.")
                        };
                        connection.send_notification(SessionNotification::new(
                            session_id,
                            SessionUpdate::AgentMessageChunk(ContentChunk::new(text.into())),
                        ))?;
                        responder.respond(PromptResponse::new(StopReason::EndTurn))
                    })?;
                Ok(())
            },
            on_receive_request!(),
        )
        .connect_to(Stdio::new())
        .await
}

const COMMAND_TEXT_LIMIT: usize = 200;

fn prompt_text(request: &PromptRequest) -> String {
    let mut text = String::new();
    for block in &request.prompt {
        let ContentBlock::Text(chunk) = block else {
            continue;
        };
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&chunk.text);
    }
    text
}

fn echo_command(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let end = flat.floor_char_boundary(COMMAND_TEXT_LIMIT.min(flat.len()));
    if end == 0 {
        return "echo".to_string();
    }
    format!("echo {}", &flat[..end])
}
