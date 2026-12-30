use super::client_automation::decode_automation_frame;
use super::client_settings::decode_settings_frame;
use super::client_workspace::decode_workspace_frame;
use super::*;

pub fn decode_client_frame(bytes: &[u8]) -> ClientFrame {
    let value: Value = match serde_json::from_slice(bytes) {
        Ok(value) => value,
        Err(source) => {
            return ClientFrame::Reject {
                id: None,
                code: CODE_PARSE,
                message: source.to_string(),
            };
        }
    };
    let id = value.get("id").and_then(Value::as_u64);
    if value.get("method").is_none() {
        return ClientFrame::Reject {
            id,
            code: CODE_INVALID,
            message: "the frame is not a request".to_string(),
        };
    }
    let Some(id) = id else {
        return ClientFrame::Reject {
            id: None,
            code: CODE_INVALID,
            message: "the request has no numeric id".to_string(),
        };
    };
    let method = value["method"].as_str().unwrap_or("");
    let params = value.get("params").cloned().unwrap_or_else(|| json!({}));
    match method {
        METHOD_START => ClientFrame::Start { id },
        METHOD_PROMPT => match prompt_params(&params) {
            Ok((session_id, target, text, resume_user)) => ClientFrame::Prompt {
                id,
                session_id,
                target,
                text,
                resume_user,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_CANCEL => match target_params(&params) {
            Ok((session_id, target)) => ClientFrame::Cancel {
                id,
                session_id,
                target,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_DECIDE => match decide_params(&params) {
            Ok((session_id, request_id, decision)) => ClientFrame::Decide {
                id,
                session_id,
                request_id,
                decision,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_ANSWER => match answer_params(&params) {
            Ok((session_id, request_id, answer)) => ClientFrame::Answer {
                id,
                session_id,
                request_id,
                answer,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_APPROVAL_LIST => match session_params(&params) {
            Ok(session_id) => ClientFrame::ApprovalList { id, session_id },
            Err(message) => reject_params(id, message),
        },
        METHOD_QUESTION_LIST => match session_params(&params) {
            Ok(session_id) => ClientFrame::QuestionList { id, session_id },
            Err(message) => reject_params(id, message),
        },
        METHOD_THREADS => match session_params(&params) {
            Ok(session_id) => ClientFrame::Threads { id, session_id },
            Err(message) => reject_params(id, message),
        },
        METHOD_OPEN => match open_params(&params) {
            Ok((session_id, target, folder, workspace)) => ClientFrame::Open {
                id,
                session_id,
                target,
                folder,
                workspace,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_MODELS => match target_params(&params) {
            Ok((session_id, target)) => ClientFrame::Models {
                id,
                session_id,
                target,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_MODEL => match model_params(&params) {
            Ok((session_id, target, model)) => ClientFrame::Model {
                id,
                session_id,
                target,
                model,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_THINKING => match thinking_params(&params) {
            Ok((session_id, target, level)) => ClientFrame::Thinking {
                id,
                session_id,
                target,
                level,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_DELETE => match target_params(&params) {
            Ok((session_id, target)) => ClientFrame::Delete {
                id,
                session_id,
                target,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_CLEAR => match target_params(&params) {
            Ok((session_id, target)) => ClientFrame::Clear {
                id,
                session_id,
                target,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_PATHS => match path_params(&params) {
            Ok((session_id, folder, query)) => ClientFrame::Paths {
                id,
                session_id,
                folder,
                query,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_SERVICE_LIST
        | METHOD_SERVICE_LOGS
        | METHOD_SERVICE_START
        | METHOD_SERVICE_STOP
        | METHOD_SERVICE_RESTART
        | METHOD_SERVICE_PERSIST
        | METHOD_SERVICE_SET
        | METHOD_REVIEW_LIST
        | METHOD_REVIEW_DIFF
        | METHOD_REVIEW_ACCEPT
        | METHOD_REVIEW_TOSS
        | METHOD_JOB_LIST
        | METHOD_JOB_RUN
        | METHOD_JOB_PAUSE
        | METHOD_JOB_RESUME
        | METHOD_JOB_SAVE
        | METHOD_JOB_REMOVE
        | METHOD_BOT_LIST
        | METHOD_BOT_SAVE
        | METHOD_BOT_DELETE
        | METHOD_BOT_WAKE
        | METHOD_BOT_PAUSE
        | METHOD_BOT_LIVE_VIEW
        | METHOD_BOT_RELEASE_TAKEOVER => decode_automation_frame(id, method, &params),
        METHOD_THREAD_LOG => match thread_log_params(&params) {
            Ok((session_id, target, after, limit)) => ClientFrame::ThreadLog {
                id,
                session_id,
                target,
                after,
                limit,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_THREAD_REWIND => match thread_rewind_params(&params) {
            Ok((session_id, target, seq)) => ClientFrame::ThreadRewind {
                id,
                session_id,
                target,
                seq,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_THREAD_COMMENT => match thread_comment_params(&params) {
            Ok((session_id, target, parent, text)) => ClientFrame::ThreadComment {
                id,
                session_id,
                target,
                parent,
                text,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_THREAD_MOUNT => match target_params(&params) {
            Ok((session_id, target)) => ClientFrame::ThreadMount {
                id,
                session_id,
                target,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_CONFIG_GET
        | METHOD_CONFIG_SET
        | METHOD_FEATURES_GET
        | METHOD_FEATURES_SET
        | METHOD_PERMISSIONS_GET
        | METHOD_PERMISSIONS_SET
        | METHOD_RULES_LIST
        | METHOD_RULES_PUT
        | METHOD_RULES_DELETE
        | METHOD_SETUP_STATUS
        | METHOD_SETUP_SAVE_KEY => decode_settings_frame(id, method, &params),
        METHOD_FS_LIST
        | METHOD_FS_READ
        | METHOD_FS_WRITE
        | METHOD_TERMINAL_OPEN
        | METHOD_TERMINAL_WRITE
        | METHOD_TERMINAL_RESIZE
        | METHOD_TERMINAL_CLOSE
        | METHOD_GIT_REPOS
        | METHOD_GIT_STATUS
        | METHOD_GIT_STAGE
        | METHOD_GIT_UNSTAGE
        | METHOD_GIT_DISCARD
        | METHOD_GIT_DIFF
        | METHOD_GIT_COMMIT
        | METHOD_GIT_SYNC
        | METHOD_GIT_FETCH
        | METHOD_GIT_PULL
        | METHOD_GIT_PUSH
        | METHOD_GIT_BRANCHES
        | METHOD_GIT_CHECKOUT
        | METHOD_GIT_GRAPH
        | METHOD_WORKTREE_GET
        | METHOD_WORKTREE_CLEANUP
        | METHOD_GIT_GENERATE_COMMIT_MESSAGE => decode_workspace_frame(id, method, &params),
        _ => unknown_method(id),
    }
}

pub(super) fn unknown_method(id: u64) -> ClientFrame {
    ClientFrame::Reject {
        id: Some(id),
        code: CODE_METHOD,
        message: "unknown method".to_string(),
    }
}
