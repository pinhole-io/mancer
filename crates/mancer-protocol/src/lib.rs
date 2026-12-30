//! Shared types and the local socket client.
//!
//! The desktop client and the daemon both depend on this crate.
//! Closed crates stay out of the client.

mod client;
mod codec;
mod error;
mod git;
mod memory;
mod message;
mod schedule;
mod socket;

pub use client::Client;
pub use codec::{
    ClientFrame, ServerLine, cap, chmod_socket, decode_client_frame, decode_server_line,
    encode_error, encode_event, encode_request, encode_result, read_frame, write_frame,
};
pub use error::{
    CODE_INTERNAL, CODE_INVALID, CODE_METHOD, CODE_NO_PERMISSION, CODE_NO_SESSION, CODE_PARAMS,
    CODE_PARSE, CODE_SESSION_OPEN, CODE_TURN, ProtocolError,
};
pub use git::{
    GitBranch, GitBranchList, GitChangeKind, GitCommitMessage, GitDiff, GitFileChange, GitGraph,
    GitGraphCommit, GitGraphEdge, GitRepoInfo, GitRepoKind, GitRepoList, GitStatus,
    MAX_COMMIT_MESSAGE, MAX_GIT_COMMITS, MAX_GIT_DIFF, MAX_GIT_PATHS, MAX_GIT_REF, MAX_GIT_REPOS,
    valid_commit_message, valid_git_ref, valid_git_sha,
};
pub use memory::{
    MEMORY_CLOSE, MEMORY_OPEN, SYSTEM_CLOSE, SYSTEM_OPEN, is_memory_marker, strip_memory,
    strip_system, visible_user_text, wrap_system,
};
pub use message::{
    AgentConfig, AgentSection, ApprovalList, AskMode, BotConfig, BotId, BotList, BotPresence,
    BotSummary, BotVmMode, ContextUsage, Decision, DeletedThread, FeatureFlags, FileChange,
    FsEntry, FsEntryKind, FsFile, FsListing, FsWritten, JobList, JobRun, JobSave, JobStatus,
    LineRole, LiveViewOpened, LogKind, LogRecord, MAX_AGENT_ARG_BYTES, MAX_AGENT_ARGS, MAX_AGENTS,
    MAX_FS_BYTES, MAX_FS_PATH, MAX_HOST_FOLDER, MAX_LOG_PAGE, MAX_LOG_TEXT, MAX_PLAN_BODY,
    MAX_PLAN_TITLE, MAX_QUESTION_ANSWER, MAX_QUESTION_CHOICE_LABEL, MAX_QUESTION_CHOICE_VALUE,
    MAX_QUESTION_CHOICES, MAX_QUESTION_PROMPT, MAX_TERMINAL_COLS, MAX_TERMINAL_ROWS,
    MAX_TERMINAL_WRITE, METHOD_ANSWER, METHOD_APPROVAL_LIST, METHOD_BOT_DELETE, METHOD_BOT_LIST,
    METHOD_BOT_LIVE_VIEW, METHOD_BOT_PAUSE, METHOD_BOT_RELEASE_TAKEOVER, METHOD_BOT_SAVE,
    METHOD_BOT_WAKE, METHOD_CANCEL, METHOD_CLEAR, METHOD_CONFIG_GET, METHOD_CONFIG_SET,
    METHOD_DECIDE, METHOD_DELETE, METHOD_EVENT, METHOD_FEATURES_GET, METHOD_FEATURES_SET,
    METHOD_FS_LIST, METHOD_FS_READ, METHOD_FS_WRITE, METHOD_GIT_BRANCHES, METHOD_GIT_CHECKOUT,
    METHOD_GIT_COMMIT, METHOD_GIT_DIFF, METHOD_GIT_DISCARD, METHOD_GIT_FETCH,
    METHOD_GIT_GENERATE_COMMIT_MESSAGE, METHOD_GIT_GRAPH, METHOD_GIT_PULL, METHOD_GIT_PUSH,
    METHOD_GIT_REPOS, METHOD_GIT_STAGE, METHOD_GIT_STATUS, METHOD_GIT_SYNC, METHOD_GIT_UNSTAGE,
    METHOD_JOB_LIST, METHOD_JOB_PAUSE, METHOD_JOB_REMOVE, METHOD_JOB_RESUME, METHOD_JOB_RUN,
    METHOD_JOB_SAVE, METHOD_MODEL, METHOD_MODELS, METHOD_OPEN, METHOD_PATHS,
    METHOD_PERMISSIONS_GET, METHOD_PERMISSIONS_SET, METHOD_PROMPT, METHOD_QUESTION_LIST,
    METHOD_REVIEW_ACCEPT, METHOD_REVIEW_DIFF, METHOD_REVIEW_LIST, METHOD_REVIEW_TOSS,
    METHOD_RULES_DELETE, METHOD_RULES_LIST, METHOD_RULES_PUT, METHOD_SERVICE_LIST,
    METHOD_SERVICE_LOGS, METHOD_SERVICE_PERSIST, METHOD_SERVICE_RESTART, METHOD_SERVICE_SET,
    METHOD_SERVICE_START, METHOD_SERVICE_STOP, METHOD_SETUP_SAVE_KEY, METHOD_SETUP_STATUS,
    METHOD_START, METHOD_TERMINAL_CLOSE, METHOD_TERMINAL_OPEN, METHOD_TERMINAL_RESIZE,
    METHOD_TERMINAL_WRITE, METHOD_THINKING, METHOD_THREAD_COMMENT, METHOD_THREAD_LOG,
    METHOD_THREAD_MOUNT, METHOD_THREAD_REWIND, METHOD_THREADS, METHOD_WORKTREE_CLEANUP,
    METHOD_WORKTREE_GET, MIN_TERMINAL_COLS, MIN_TERMINAL_ROWS, MemoryMarker, ModelList, OpenTarget,
    OpenedThread, PathList, PermissionRequest, PlanStep, PromptRule, QuestionAnswer,
    QuestionChoice, QuestionList, QuestionRequest, RequestId, RequestSource, ReviewDiff,
    ReviewList, ReviewRow, RuleApply, ServerNotice, ServiceList, ServiceLogs, ServiceRestart,
    ServiceStatus, SessionId, SessionStarted, SetupKey, SetupProvider, SetupStatus, SlashCommand,
    TerminalOpened, ThreadList, ThreadLogPage, ThreadMount, ThreadRewind, ThreadRow, ToolKind,
    TranscriptLine, TurnSource, WorkspacePlan, WorktreeConfig, agent_name_from_program,
    clip_plan_text, parse_setup_key, valid_agent_name, valid_agent_word, valid_bot_id,
    valid_host_folder, valid_job_target, valid_question_answer, valid_question_choice_label,
    valid_question_choices, valid_question_prompt, valid_question_reply, valid_terminal_grid,
    valid_terminal_id, valid_thread_id, valid_workspace_path,
};
pub use schedule::{
    ScheduleLabel, daily_label, every_label, hourly_label, rate_label, read_schedule_label,
    weekdays_label,
};
pub use socket::{
    MAX_FRAME_BYTES, MCP_FOLDER_PREFIX, default_socket_dir, default_socket_path, mcp_folder_line,
    mcp_socket_path, parse_mcp_folder_line, prepare_socket_dir, replace_socket,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_regular_file_is_not_unlinked() -> Result<(), ProtocolError> {
        let path = std::env::temp_dir().join(format!("mancer-not-sock-{}", std::process::id()));
        std::fs::write(&path, b"keep").map_err(|source| ProtocolError::Io {
            path: path.clone(),
            source,
        })?;
        let Err(error) = replace_socket(&path) else {
            let _ = std::fs::remove_file(&path);
            return Err(ProtocolError::Message(
                "regular file was unlinked".to_string(),
            ));
        };
        assert!(error.to_string().contains("not a socket"));
        let contents = std::fs::read(&path).map_err(|source| ProtocolError::Io {
            path: path.clone(),
            source,
        })?;
        assert_eq!(contents, b"keep");
        let _ = std::fs::remove_file(&path);
        Ok(())
    }

    #[test]
    fn ui_crate_does_not_name_closed_crates() -> Result<(), ProtocolError> {
        let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let manifests = [
            ("mancer-ui", manifest_dir.join("../mancer-ui/Cargo.toml")),
            ("mancer-protocol", manifest_dir.join("./Cargo.toml")),
        ];
        let forbidden = [
            "mancer-daemon",
            "mancer-mcp",
            "mancer-acp",
            "mancer-lua",
            "mancer-services",
            "mancer-schedule",
            "mancer-stub-agent",
            "coven",
            "coven-tools",
            "kevin",
            "kevin-proto",
            "charlotte",
            "lockbox",
            "porque",
            "jig",
            "harn",
        ];
        for (crate_name, path) in manifests {
            let text = std::fs::read_to_string(&path).map_err(|source| ProtocolError::Io {
                path: path.clone(),
                source,
            })?;
            for line in text.lines() {
                let code = line.split('#').next().unwrap_or("");
                for name in forbidden {
                    if code.contains(name) {
                        return Err(ProtocolError::Message(format!(
                            "{crate_name} names closed crate {name}"
                        )));
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn every_method_is_in_the_protocol_doc() -> Result<(), ProtocolError> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/protocol.md");
        let text =
            std::fs::read_to_string(&path).map_err(|source| ProtocolError::Io { path, source })?;
        let methods = [
            METHOD_START,
            METHOD_PROMPT,
            METHOD_CANCEL,
            METHOD_DECIDE,
            METHOD_ANSWER,
            METHOD_APPROVAL_LIST,
            METHOD_QUESTION_LIST,
            METHOD_THREADS,
            METHOD_OPEN,
            METHOD_MODELS,
            METHOD_MODEL,
            METHOD_THINKING,
            METHOD_PATHS,
            METHOD_CLEAR,
            METHOD_DELETE,
            METHOD_SERVICE_LIST,
            METHOD_SERVICE_LOGS,
            METHOD_SERVICE_START,
            METHOD_SERVICE_STOP,
            METHOD_SERVICE_RESTART,
            METHOD_SERVICE_SET,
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
            METHOD_BOT_LIST,
            METHOD_BOT_SAVE,
            METHOD_BOT_DELETE,
            METHOD_BOT_WAKE,
            METHOD_BOT_PAUSE,
            METHOD_BOT_LIVE_VIEW,
            METHOD_BOT_RELEASE_TAKEOVER,
            METHOD_CONFIG_GET,
            METHOD_CONFIG_SET,
            METHOD_FEATURES_GET,
            METHOD_FEATURES_SET,
            METHOD_SETUP_STATUS,
            METHOD_SETUP_SAVE_KEY,
            METHOD_FS_LIST,
            METHOD_FS_READ,
            METHOD_FS_WRITE,
            METHOD_TERMINAL_OPEN,
            METHOD_TERMINAL_WRITE,
            METHOD_TERMINAL_RESIZE,
            METHOD_TERMINAL_CLOSE,
            METHOD_GIT_REPOS,
            METHOD_GIT_STATUS,
            METHOD_GIT_STAGE,
            METHOD_GIT_UNSTAGE,
            METHOD_GIT_DISCARD,
            METHOD_GIT_DIFF,
            METHOD_GIT_COMMIT,
            METHOD_GIT_SYNC,
            METHOD_GIT_FETCH,
            METHOD_GIT_PULL,
            METHOD_GIT_PUSH,
            METHOD_GIT_BRANCHES,
            METHOD_GIT_CHECKOUT,
            METHOD_GIT_GRAPH,
            METHOD_GIT_GENERATE_COMMIT_MESSAGE,
            METHOD_THREAD_LOG,
            METHOD_THREAD_REWIND,
            METHOD_THREAD_COMMENT,
            METHOD_THREAD_MOUNT,
            METHOD_EVENT,
        ];
        for method in methods {
            assert!(
                text.contains(method),
                "{method} is missing from the protocol doc"
            );
        }
        Ok(())
    }

    #[test]
    fn notices_and_sources_round_trip() -> Result<(), ProtocolError> {
        let bot_turn = TurnSource::Bot {
            bot_id: BotId::new("qa-bot")?,
            thread_id: "t-42".to_string(),
        };
        let req_source = RequestSource::from(bot_turn.clone());
        assert_eq!(req_source.as_turn_source(), Some(bot_turn));
        let mcp_source = RequestSource::Mcp {
            caller: "claude".to_string(),
        };
        assert_eq!(mcp_source.as_turn_source(), None);

        let notice = ServerNotice::PermissionRequested {
            request: PermissionRequest {
                id: RequestId::new("req-1")?,
                source: req_source,
                kind: ToolKind::Execute,
                title: "Run echo hello".to_string(),
                command: Some("echo hello".to_string()),
                path: None,
                project: Some("/tmp/proj".to_string()),
                resource: None,
                input: "{\"command\":\"echo hello\"}".to_string(),
                expires_unix: Some(1_700_000_030),
                requires_human: true,
            },
        };
        let bytes = encode_event(&notice)?;
        let parsed: serde_json::Value = serde_json::from_slice(bytes.trim_ascii_end())
            .map_err(|source| ProtocolError::Json(source.to_string()))?;
        assert_eq!(parsed["method"], "session/event");
        assert!(parsed.get("id").is_none());
        assert_eq!(parsed["params"]["type"], "permission_requested");
        assert_eq!(parsed["params"]["request"]["kind"], "execute");
        assert_eq!(parsed["params"]["request"]["source"]["kind"], "bot");
        assert_eq!(parsed["params"]["request"]["source"]["bot_id"], "qa-bot");

        let resolved = ServerNotice::ApprovalResolved {
            request_id: RequestId::new("req-1")?,
            decision: Decision::AllowAlways,
        };
        let bytes = encode_event(&resolved)?;
        match decode_server_line(&bytes)? {
            ServerLine::Event(ServerNotice::ApprovalResolved {
                request_id,
                decision: Decision::AllowAlways,
            }) if request_id.as_str() == "req-1" => {}
            other => {
                return Err(ProtocolError::Message(format!(
                    "approval_resolved did not round-trip: {other:?}"
                )));
            }
        }

        let takeover = ServerNotice::TakeoverRequested {
            bot_id: BotId::new("qa-bot")?,
            thread_id: "t-42".to_string(),
            reason: "Solve login challenge".to_string(),
            view_url: "http://127.0.0.1:42000/view".to_string(),
            ws_url: "ws://127.0.0.1:42000/ws".to_string(),
        };
        let bytes = encode_event(&takeover)?;
        match decode_server_line(&bytes)? {
            ServerLine::Event(ServerNotice::TakeoverRequested { bot_id, .. })
                if bot_id.as_str() == "qa-bot" => {}
            other => {
                return Err(ProtocolError::Message(format!(
                    "takeover_requested did not round-trip: {other:?}"
                )));
            }
        }

        let lua_config = ServerNotice::LuaConfig {
            issues: vec!["config.lua: syntax error".to_string()],
        };
        let bytes = encode_event(&lua_config)?;
        let parsed: serde_json::Value = serde_json::from_slice(bytes.trim_ascii_end())
            .map_err(|source| ProtocolError::Json(source.to_string()))?;
        assert_eq!(parsed["params"]["type"], "lua_config");
        assert_eq!(parsed["params"]["issues"][0], "config.lua: syntax error");
        match decode_server_line(&bytes)? {
            ServerLine::Event(ServerNotice::LuaConfig { issues })
                if issues == ["config.lua: syntax error"] => {}
            other => {
                return Err(ProtocolError::Message(format!(
                    "lua_config did not round-trip: {other:?}"
                )));
            }
        }
        let cleared = ServerNotice::LuaConfig { issues: Vec::new() };
        let bytes = encode_event(&cleared)?;
        match decode_server_line(&bytes)? {
            ServerLine::Event(ServerNotice::LuaConfig { issues }) if issues.is_empty() => {}
            other => {
                return Err(ProtocolError::Message(format!(
                    "an empty lua_config did not round-trip: {other:?}"
                )));
            }
        }
        Ok(())
    }

    #[test]
    fn an_opened_thread_without_commands_decodes_empty() {
        let raw = r#"{"target":{"kind":"agent","agent":"harn","thread_id":"t-1"},"model":"m","thinking":"none","lines":[]}"#;
        let opened: OpenedThread =
            serde_json::from_str(raw).unwrap_or_else(|error| panic!("{error}"));
        assert!(opened.commands.is_empty());
        assert!(opened.plan.is_empty());
    }
}
