//! Shared types and the local socket client.
//!
//! The desktop client and the daemon both depend on this crate.
//! Closed crates stay out of the client.

mod client;
mod codec;
mod error;
mod memory;
mod message;
mod schedule;
mod socket;

pub use client::Client;
pub use codec::{
    ClientFrame, cap, chmod_socket, decode_client_frame, encode_error, encode_event, encode_result,
    read_frame, write_frame,
};
pub use error::{
    CODE_INTERNAL, CODE_INVALID, CODE_METHOD, CODE_NO_PERMISSION, CODE_NO_SESSION, CODE_PARAMS,
    CODE_PARSE, CODE_SESSION_OPEN, CODE_TURN, ProtocolError,
};
pub use memory::{
    MEMORY_CLOSE, MEMORY_OPEN, SYSTEM_CLOSE, SYSTEM_OPEN, is_memory_marker, strip_memory,
    strip_system, wrap_system,
};
pub use message::{
    AgentConfig, AgentSection, Decision, FsEntry, FsEntryKind, FsFile, FsListing, FsWritten,
    JobList, JobRun, JobSave, JobStatus, LineRole, MAX_AGENT_ARG_BYTES, MAX_AGENT_ARGS, MAX_AGENTS,
    MAX_FS_BYTES, MAX_FS_PATH, MAX_TERMINAL_COLS, MAX_TERMINAL_ROWS, MAX_TERMINAL_WRITE,
    METHOD_CONFIG_GET, METHOD_CONFIG_SET, METHOD_DECIDE, METHOD_DELETE, METHOD_EVENT,
    METHOD_FS_LIST, METHOD_FS_READ, METHOD_FS_WRITE, METHOD_JOB_LIST, METHOD_JOB_PAUSE,
    METHOD_JOB_REMOVE, METHOD_JOB_RESUME, METHOD_JOB_RUN, METHOD_JOB_SAVE, METHOD_MODEL,
    METHOD_MODELS, METHOD_OPEN, METHOD_PATHS, METHOD_PROMPT, METHOD_REVIEW_ACCEPT,
    METHOD_REVIEW_DIFF, METHOD_REVIEW_LIST, METHOD_REVIEW_TOSS, METHOD_SERVICE_LIST,
    METHOD_SERVICE_LOGS, METHOD_SERVICE_PERSIST, METHOD_SERVICE_RESTART, METHOD_SERVICE_START,
    METHOD_SERVICE_STOP, METHOD_START, METHOD_TERMINAL_CLOSE, METHOD_TERMINAL_OPEN,
    METHOD_TERMINAL_RESIZE, METHOD_TERMINAL_WRITE, METHOD_THINKING, METHOD_THREADS,
    MIN_TERMINAL_COLS, MIN_TERMINAL_ROWS, MemoryMarker, ModelList, OpenedThread, PathList,
    PermissionRequest, RequestId, ReviewDiff, ReviewList, ReviewRow, ServerNotice, ServiceList,
    ServiceLogs, ServiceStatus, SessionId, TerminalOpened, ThreadList, ThreadRow, ToolKind,
    TranscriptLine, agent_name_from_program, valid_agent_name, valid_agent_word,
    valid_terminal_grid, valid_terminal_id, valid_workspace_path,
};
pub use schedule::{
    ScheduleLabel, daily_label, every_label, hourly_label, rate_label, read_schedule_label,
    weekdays_label,
};
pub use socket::{
    MAX_FRAME_BYTES, default_socket_dir, default_socket_path, mcp_socket_path, prepare_socket_dir,
    replace_socket,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_regular_file_is_not_unlinked() {
        let path = std::env::temp_dir().join(format!("mancer-not-sock-{}", std::process::id()));
        std::fs::write(&path, b"keep").expect("write");
        let error = replace_socket(&path).expect_err("file");
        assert!(error.to_string().contains("not a socket"));
        assert_eq!(std::fs::read(&path).expect("read"), b"keep");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn ui_crate_does_not_name_closed_crates() -> Result<(), ProtocolError> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../mancer-ui/Cargo.toml");
        let text = std::fs::read_to_string(&path).map_err(|source| ProtocolError::Io {
            path: path.clone(),
            source,
        })?;
        let forbidden = [
            "mancer-daemon",
            "mancer-mcp",
            "mancer-acp",
            "mancer-lua",
            "mancer-services",
            "mancer-schedule",
            "mancer-stub-agent",
        ];
        for line in text.lines() {
            let code = line.split('#').next().unwrap_or("");
            for name in forbidden {
                if code.contains(name) {
                    return Err(ProtocolError::Message(format!(
                        "mancer-ui names closed crate {name}"
                    )));
                }
            }
        }
        Ok(())
    }

    #[test]
    fn every_method_is_in_the_protocol_doc() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/protocol.md");
        let text = std::fs::read_to_string(&path).expect("protocol doc");
        let methods = [
            METHOD_START,
            METHOD_PROMPT,
            METHOD_DECIDE,
            METHOD_THREADS,
            METHOD_OPEN,
            METHOD_MODELS,
            METHOD_MODEL,
            METHOD_THINKING,
            METHOD_PATHS,
            METHOD_DELETE,
            METHOD_SERVICE_LIST,
            METHOD_SERVICE_LOGS,
            METHOD_SERVICE_START,
            METHOD_SERVICE_STOP,
            METHOD_SERVICE_RESTART,
            METHOD_SERVICE_PERSIST,
            METHOD_REVIEW_LIST,
            METHOD_REVIEW_DIFF,
            METHOD_REVIEW_ACCEPT,
            METHOD_REVIEW_TOSS,
            METHOD_JOB_LIST,
            METHOD_JOB_RUN,
            METHOD_JOB_PAUSE,
            METHOD_JOB_RESUME,
            METHOD_JOB_SAVE,
            METHOD_JOB_REMOVE,
            METHOD_CONFIG_GET,
            METHOD_CONFIG_SET,
            METHOD_FS_LIST,
            METHOD_FS_READ,
            METHOD_FS_WRITE,
            METHOD_TERMINAL_OPEN,
            METHOD_TERMINAL_WRITE,
            METHOD_TERMINAL_RESIZE,
            METHOD_TERMINAL_CLOSE,
            METHOD_EVENT,
        ];
        for method in methods {
            assert!(
                text.contains(method),
                "{method} is missing from the protocol doc"
            );
        }
    }

    #[test]
    fn notices_round_trip() -> Result<(), ProtocolError> {
        let notice = ServerNotice::PermissionRequested {
            request: PermissionRequest {
                id: RequestId::new("req-1")?,
                kind: ToolKind::Execute,
                title: "Run echo hello".to_string(),
                command: Some("echo hello".to_string()),
                path: None,
            },
        };
        let bytes = encode_event(&notice)?;
        let parsed: serde_json::Value = serde_json::from_slice(bytes.trim_ascii_end())
            .map_err(|source| ProtocolError::Json(source.to_string()))?;
        assert_eq!(parsed["method"], "session/event");
        assert!(parsed.get("id").is_none());
        assert_eq!(parsed["params"]["type"], "permission_requested");
        assert_eq!(parsed["params"]["request"]["kind"], "execute");
        let review = ServerNotice::Review {
            id: "abc".to_string(),
        };
        let bytes = encode_event(&review)?;
        match crate::codec::decode_server_line(&bytes)? {
            crate::codec::ServerLine::Event(ServerNotice::Review { id }) if id == "abc" => {}
            other => {
                return Err(ProtocolError::Message(format!(
                    "review event did not round-trip: {other:?}"
                )));
            }
        }
        Ok(())
    }
}
