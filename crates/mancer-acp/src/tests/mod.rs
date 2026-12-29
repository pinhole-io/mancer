use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use super::{
    AcpError, AgentHandle, McpCommand, choice_question_ask, commands_from, compose_system,
    load_session_request, lock, mancer_stdio, new_session_request, note_to_update,
    offers_cursor_login, offers_system_prompt, permission_ask, question_ask, supports_delete,
    system_prompt, unsupported_method,
};
use agent_client_protocol::v1::schema::{
    AgentCapabilities, AuthMethod, AuthMethodAgent, AvailableCommand, AvailableCommandInput,
    AvailableCommandsUpdate, CancelNotification, ContentBlock, CreateElicitationRequest,
    InitializeRequest, InitializeResponse, McpServer, NewSessionRequest, NewSessionResponse,
    PermissionOption, PermissionOptionKind, Plan, PlanEntry, PlanEntryPriority, PlanEntryStatus,
    PlanMarkdown, PlanRemoved, PlanUpdate, PlanUpdateContent, PromptRequest, PromptResponse,
    RequestPermissionOutcome, RequestPermissionRequest, SessionCapabilities,
    SessionDeleteCapabilities, SessionId, SessionNotification, SessionUpdate, StopReason,
    TextContent, ToolCall, ToolCallContent, ToolCallUpdate, ToolCallUpdateFields,
    UnstructuredCommandInput,
};
use agent_client_protocol::{Agent, on_receive_notification, on_receive_request};
use mancer_protocol::{Decision, QuestionAnswer};
use tokio::sync::Notify;

mod prompt_tests;

#[test]
fn a_diff_tool_call_keeps_the_edited_line() {
    let diff = agent_client_protocol::v1::schema::Diff::new("/work/src/main.rs", "fn main() {}\n")
        .old_text("fn main() { panic!(\"x\") }\n");
    let note = SessionNotification::new(
        "s",
        SessionUpdate::ToolCall(
            ToolCall::new("call-1", "Edit main").content(vec![ToolCallContent::from(diff)]),
        ),
    );
    let update = note_to_update(&note).unwrap_or_else(|| panic!("update"));
    assert_eq!(update.changes.len(), 1);
    assert_eq!(update.changes[0].path, "/work/src/main.rs");
    assert!(
        update.changes[0].diff.contains("panic"),
        "{}",
        update.changes[0].diff
    );
    assert!(update.changes[0].diff.contains("+fn main() {}"));
}

#[test]
fn a_plan_update_keeps_every_entry() {
    let note = SessionNotification::new(
        "s",
        SessionUpdate::Plan(Plan::new(vec![
            PlanEntry::new(
                "Add the route",
                PlanEntryPriority::High,
                PlanEntryStatus::Pending,
            ),
            PlanEntry::new(
                "Write the test",
                PlanEntryPriority::Low,
                PlanEntryStatus::Completed,
            ),
        ])),
    );
    let update = note_to_update(&note).unwrap_or_else(|| panic!("update"));
    assert_eq!(update.kind, crate::UpdateKind::Plan);
    assert_eq!(update.plan.len(), 2);
    assert_eq!(update.plan[0].content, "Add the route");
    assert_eq!(update.plan[0].priority, "high");
    assert_eq!(update.plan[0].status, "pending");
    assert_eq!(update.plan[1].content, "Write the test");
    assert_eq!(update.plan[1].priority, "low");
    assert_eq!(update.plan[1].status, "completed");
    assert!(crate::desk::lines_from(std::slice::from_ref(&update)).is_empty());
    assert_eq!(
        crate::desk::plan_from(std::slice::from_ref(&update))
            .steps
            .len(),
        2
    );
}

fn markdown_plan() -> crate::AgentUpdate {
    let note = SessionNotification::new(
        "s",
        SessionUpdate::PlanUpdate(PlanUpdate::new(PlanUpdateContent::markdown(
            "plan-mode",
            "# Test plan\n\nShip it.\n",
        ))),
    );
    note_to_update(&note).unwrap_or_else(|| panic!("markdown plan"))
}

fn checklist_plan() -> crate::AgentUpdate {
    let note = SessionNotification::new(
        "s",
        SessionUpdate::PlanUpdate(PlanUpdate::new(PlanUpdateContent::items(
            "plan",
            vec![PlanEntry::new(
                "Write the test",
                PlanEntryPriority::High,
                PlanEntryStatus::Pending,
            )],
        ))),
    );
    note_to_update(&note).unwrap_or_else(|| panic!("checklist"))
}

#[test]
fn a_claude_plan_file_write_opens_the_document() {
    let note = SessionNotification::new(
        "s",
        SessionUpdate::ToolCall(
            ToolCall::new("call-plan", "Write").raw_input(serde_json::json!({
                "file_path": "/home/nick/.claude/plans/humble-greeting-yeti.md",
                "content": "# Test plan\n\nShip it.\n"
            })),
        ),
    );
    let update = note_to_update(&note).unwrap_or_else(|| panic!("update"));
    assert_eq!(update.plan_title, "Test plan");
    assert!(update.plan_body.contains("Ship it."));
    assert!(update.replace_body);
    let plan = crate::desk::plan_from(std::slice::from_ref(&update));
    assert!(plan.body.contains("Ship it."));
}

#[test]
fn a_cursor_plan_field_opens_the_document_and_the_todos() {
    let note = SessionNotification::new(
        "s",
        SessionUpdate::ToolCall(ToolCall::new("call-plan", "Create plan").raw_input(
            serde_json::json!({
                "plan": "# Add the route\n\n## Overview\n\nShip the route.\n",
                "todos": [{ "content": "Add the route", "status": "pending" }]
            }),
        )),
    );
    let update = note_to_update(&note).unwrap_or_else(|| panic!("update"));
    assert_eq!(update.plan_title, "Add the route");
    assert!(update.plan_body.contains("Ship the route."));
    assert_eq!(update.plan.len(), 1);
    assert_eq!(update.plan[0].content, "Add the route");
}

#[test]
fn a_workspace_plans_file_opens_the_document() {
    let note = SessionNotification::new(
        "s",
        SessionUpdate::ToolCall(
            ToolCall::new("call-plan", "Write").raw_input(serde_json::json!({
                "file_path": "docs/plans/test-plan.md",
                "content": "# Test Plan (scratch)\n\nDo not implement it.\n"
            })),
        ),
    );
    let update = note_to_update(&note).unwrap_or_else(|| panic!("update"));
    assert_eq!(update.plan_title, "Test Plan (scratch)");
    assert!(update.plan_body.contains("Do not implement it."));
}

#[test]
fn an_ordinary_write_does_not_open_a_plan() {
    let note = SessionNotification::new(
        "s",
        SessionUpdate::ToolCall(
            ToolCall::new("call-1", "Write").raw_input(serde_json::json!({
                "file_path": "/work/src/main.rs",
                "content": "# Not a plan\n"
            })),
        ),
    );
    let update = note_to_update(&note).unwrap_or_else(|| panic!("update"));
    assert!(update.plan_body.is_empty());
    assert!(!update.replace_body);
}

#[test]
fn a_plan_file_update_reads_the_plan_directory() {
    let dir = std::env::temp_dir().join(".cursor").join("plans");
    std::fs::create_dir_all(&dir).unwrap_or_else(|error| panic!("dir: {error:?}"));
    let path = dir.join("route.md");
    std::fs::write(&path, "# Route\n\nShip it.\n")
        .unwrap_or_else(|error| panic!("write: {error:?}"));
    let note = SessionNotification::new(
        "s",
        SessionUpdate::PlanUpdate(PlanUpdate::new(PlanUpdateContent::Markdown(
            PlanMarkdown::new("plan-mode", "").path(path.clone()),
        ))),
    );
    let update = note_to_update(&note).unwrap_or_else(|| panic!("file plan"));
    assert_eq!(update.plan_title, "Route");
    assert!(update.plan_body.contains("Ship it."));
    let _ = std::fs::remove_file(path);
}

#[test]
fn a_markdown_plan_keeps_the_document_and_an_empty_list() {
    let update = markdown_plan();
    assert!(update.replace_body);
    assert!(!update.replace_steps);
    assert!(update.plan.is_empty());
    assert_eq!(update.plan_title, "Test plan");
    assert!(update.plan_body.contains("Ship it."));
    let plan = crate::desk::plan_from(std::slice::from_ref(&update));
    assert!(plan.steps.is_empty());
    assert!(plan.body.contains("Ship it."));
}

#[test]
fn an_items_plan_replaces_the_todos_and_keeps_the_document() {
    let plan = crate::desk::plan_from(&[markdown_plan(), checklist_plan()]);
    assert_eq!(plan.steps.len(), 1);
    assert_eq!(plan.steps[0].content, "Write the test");
    assert!(plan.body.contains("Ship it."));
}

#[test]
fn removing_the_document_keeps_the_todos() {
    let removed = note_to_update(&SessionNotification::new(
        "s",
        SessionUpdate::PlanRemoved(PlanRemoved::new("plan-mode")),
    ))
    .unwrap_or_else(|| panic!("removed"));
    let plan = crate::desk::plan_from(&[markdown_plan(), checklist_plan(), removed]);
    assert!(plan.body.is_empty());
    assert_eq!(plan.steps.len(), 1);
    assert_eq!(plan.steps[0].content, "Write the test");
}

#[test]
fn an_empty_legacy_plan_clears_the_document_and_the_todos() {
    let clear = note_to_update(&SessionNotification::new(
        "s",
        SessionUpdate::Plan(Plan::new(vec![])),
    ))
    .unwrap_or_else(|| panic!("clear"));
    assert!(!clear.replace_body);
    assert!(!clear.replace_steps);
    let plan = crate::desk::plan_from(&[markdown_plan(), checklist_plan(), clear]);
    assert!(plan.body.is_empty());
    assert!(plan.steps.is_empty());
}

#[test]
fn a_text_tool_call_has_no_file_change() {
    let note = SessionNotification::new(
        "s",
        SessionUpdate::ToolCall(ToolCall::new("call-2", "Read file").content(vec![
            ToolCallContent::from(ContentBlock::Text(TextContent::new("hello"))),
        ])),
    );
    let update = note_to_update(&note).unwrap_or_else(|| panic!("update"));
    assert!(update.changes.is_empty());
    assert!(update.tool_output.contains("hello"));
}

#[test]
fn a_command_update_is_stored_and_not_a_transcript_line() {
    let note = SessionNotification::new(
        SessionId::new("s"),
        SessionUpdate::AvailableCommandsUpdate(AvailableCommandsUpdate::new(vec![
            AvailableCommand::new("compact", "Summarize this conversation"),
            AvailableCommand::new("review", "Review the diff").input(
                AvailableCommandInput::Unstructured(UnstructuredCommandInput::new(
                    "what to review",
                )),
            ),
        ])),
    );
    assert!(note_to_update(&note).is_none());
    let list = commands_from(&note).unwrap_or_else(|| panic!("command list"));
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].name, "compact");
    assert_eq!(list[0].description, "Summarize this conversation");
    assert_eq!(list[0].hint, "");
    assert_eq!(list[1].name, "review");
    assert_eq!(list[1].hint, "what to review");
    let text = SessionNotification::new(
        SessionId::new("s"),
        SessionUpdate::AgentMessageChunk(agent_client_protocol::v1::schema::ContentChunk::new(
            agent_client_protocol::v1::schema::ContentBlock::Text(
                agent_client_protocol::v1::schema::TextContent::new("hello"),
            ),
        )),
    );
    assert!(commands_from(&text).is_none());
    assert!(note_to_update(&text).is_some());
}

#[test]
fn a_null_command_input_still_lists_the_command() {
    let note: SessionNotification = serde_json::from_value(serde_json::json!({
        "sessionId": "s1",
        "update": {
            "sessionUpdate": "available_commands_update",
            "availableCommands": [
                {
                    "name": "compact",
                    "description": "Compact the conversation",
                    "input": null
                },
                {
                    "name": "review",
                    "description": "Review the diff",
                    "input": { "hint": "[path]" }
                }
            ]
        }
    }))
    .unwrap_or_else(|error| panic!("command update: {error:?}"));
    let list = commands_from(&note).unwrap_or_else(|| panic!("command list"));
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].name, "compact");
    assert_eq!(list[0].hint, "");
    assert_eq!(list[1].name, "review");
    assert_eq!(list[1].hint, "[path]");
}

#[test]
fn cursor_login_is_the_only_auth_call() {
    let cursor = AuthMethod::Agent(AuthMethodAgent::new("cursor_login", "Cursor Login"));
    let other = AuthMethod::Agent(AuthMethodAgent::new("default-auth", "Default"));
    assert!(offers_cursor_login(&[cursor]));
    assert!(!offers_cursor_login(&[other]));
    assert!(!offers_cursor_login(&[]));
}

#[test]
fn a_missing_delete_capability_stays_local() {
    assert!(!supports_delete(&AgentCapabilities::new()));
    let advertised = AgentCapabilities::new()
        .session_capabilities(SessionCapabilities::new().delete(SessionDeleteCapabilities::new()));
    assert!(supports_delete(&advertised));
}

#[test]
fn a_session_request_includes_the_mancer_server() -> Result<(), String> {
    let mcp = McpCommand {
        command: PathBuf::from("/usr/lib/mancer/mancer-mcp"),
        socket: PathBuf::from("/run/user/1000/mancer/mancerd.sock"),
    };
    let created = new_session_request(std::path::Path::new("/work"), Some(&mcp), None);
    let loaded = load_session_request("thread", std::path::Path::new("/work"), Some(&mcp), None);
    assert_mancer(&created.mcp_servers, "/usr/lib/mancer/mancer-mcp")?;
    assert_mancer(&loaded.mcp_servers, "/usr/lib/mancer/mancer-mcp")?;
    assert!(created.system_prompt.is_none());
    assert!(loaded.system_prompt.is_none());
    assert!(
        new_session_request(std::path::Path::new("/work"), None, None)
            .mcp_servers
            .is_empty()
    );
    assert!(
        mancer_stdio(
            std::path::Path::new("mancer-mcp"),
            &mcp.socket,
            std::path::Path::new("/work")
        )
        .is_none()
    );
    Ok(())
}

fn assert_mancer(servers: &[McpServer], command: &str) -> Result<(), String> {
    assert_eq!(servers.len(), 1);
    let McpServer::Stdio(stdio) = &servers[0] else {
        return Err("the server is not stdio".to_string());
    };
    assert_eq!(stdio.name, "mancer");
    assert!(stdio.command.is_absolute());
    assert_eq!(stdio.command, PathBuf::from(command));
    assert_eq!(
        stdio.args,
        vec![
            "/run/user/1000/mancer/mancerd.sock".to_string(),
            "/work".to_string()
        ]
    );
    Ok(())
}
