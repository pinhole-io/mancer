use super::desk_frames::{dispatch_desk_frame, dispatch_thread_frame};
use super::host_frames::{dispatch_bot_frame, dispatch_job_frame, dispatch_service_frame};
use super::settings_frames::dispatch_settings_frame;
use super::workspace_frames::{
    dispatch_git_frame, dispatch_review_frame, dispatch_workspace_frame,
};
use super::*;

pub(in super::super) fn dispatch(conn_id: ConnId, bytes: &[u8], parts: &SharedParts) {
    let hub = &parts.hub;
    match decode_client_frame(bytes) {
        ClientFrame::Start { id } => {
            hub.start_session(conn_id, id);
            if let Ok(issues) = parts.lua.config_issues()
                && !issues.is_empty()
            {
                hub.send_notice_to_conn(conn_id, lua_config_event(issues));
            }
        }
        ClientFrame::Prompt {
            id,
            session_id,
            target,
            text,
            resume_user,
        } => dispatch_prompt(conn_id, id, &session_id, target, text, resume_user, parts),
        ClientFrame::Cancel {
            id,
            session_id,
            target,
        } => dispatch_cancel(conn_id, id, &session_id, target, parts),
        ClientFrame::Decide {
            id,
            session_id,
            request_id,
            decision,
        } => hub.answer(conn_id, id, &session_id, &request_id, decision),
        ClientFrame::Answer {
            id,
            session_id,
            request_id,
            answer,
        } => hub.answer_question(conn_id, id, &session_id, &request_id, answer),
        ClientFrame::ApprovalList { id, session_id } => {
            if let Err((code, message)) = hub.check_session(conn_id, &session_id) {
                hub.send_error(conn_id, Some(id), code, message);
                return;
            }
            let list = hub.list_approvals();
            match serde_json::to_value(&list) {
                Ok(val) => hub.send_result(conn_id, id, &val),
                Err(err) => hub.send_error(conn_id, Some(id), CODE_INTERNAL, &err.to_string()),
            }
        }
        ClientFrame::QuestionList { id, session_id } => {
            if let Err((code, message)) = hub.check_session(conn_id, &session_id) {
                hub.send_error(conn_id, Some(id), code, message);
                return;
            }
            let list = hub.list_questions();
            match serde_json::to_value(&list) {
                Ok(val) => hub.send_result(conn_id, id, &val),
                Err(err) => hub.send_error(conn_id, Some(id), CODE_INTERNAL, &err.to_string()),
            }
        }
        frame @ (ClientFrame::Threads { .. }
        | ClientFrame::Open { .. }
        | ClientFrame::Models { .. }
        | ClientFrame::Model { .. }
        | ClientFrame::Thinking { .. }
        | ClientFrame::Paths { .. }
        | ClientFrame::Delete { .. }
        | ClientFrame::Clear { .. }) => dispatch_desk_frame(conn_id, frame, parts),
        frame @ (ClientFrame::ConfigGet { .. }
        | ClientFrame::ConfigSet { .. }
        | ClientFrame::FeaturesGet { .. }
        | ClientFrame::FeaturesSet { .. }
        | ClientFrame::PermissionsGet { .. }
        | ClientFrame::PermissionsSet { .. }
        | ClientFrame::RulesList { .. }
        | ClientFrame::RulesPut { .. }
        | ClientFrame::RulesDelete { .. }
        | ClientFrame::SetupStatus { .. }
        | ClientFrame::SetupSaveKey { .. }) => dispatch_settings_frame(conn_id, frame, parts),
        frame @ (ClientFrame::ServiceList { .. }
        | ClientFrame::ServiceLogs { .. }
        | ClientFrame::ServiceStart { .. }
        | ClientFrame::ServiceStop { .. }
        | ClientFrame::ServiceRestart { .. }
        | ClientFrame::ServicePersist { .. }
        | ClientFrame::ServiceSet { .. }) => dispatch_service_frame(conn_id, frame, parts),
        frame @ (ClientFrame::JobList { .. }
        | ClientFrame::JobRun { .. }
        | ClientFrame::JobPause { .. }
        | ClientFrame::JobResume { .. }
        | ClientFrame::JobSave { .. }
        | ClientFrame::JobRemove { .. }) => dispatch_job_frame(conn_id, frame, parts),
        frame @ (ClientFrame::BotList { .. }
        | ClientFrame::BotSave { .. }
        | ClientFrame::BotDelete { .. }
        | ClientFrame::BotWake { .. }
        | ClientFrame::BotPause { .. }
        | ClientFrame::BotLiveView { .. }
        | ClientFrame::BotReleaseTakeover { .. }) => dispatch_bot_frame(conn_id, frame, parts),
        frame @ (ClientFrame::ReviewList { .. }
        | ClientFrame::ReviewDiff { .. }
        | ClientFrame::ReviewAccept { .. }
        | ClientFrame::ReviewToss { .. }) => dispatch_review_frame(conn_id, frame, parts),
        frame @ (ClientFrame::ThreadLog { .. }
        | ClientFrame::ThreadRewind { .. }
        | ClientFrame::ThreadComment { .. }
        | ClientFrame::ThreadMount { .. }) => dispatch_thread_frame(conn_id, frame, parts),
        frame @ (ClientFrame::GitRepos { .. }
        | ClientFrame::GitStatus { .. }
        | ClientFrame::GitStage { .. }
        | ClientFrame::GitUnstage { .. }
        | ClientFrame::GitDiscard { .. }
        | ClientFrame::GitDiff { .. }
        | ClientFrame::GitCommit { .. }
        | ClientFrame::GitSync { .. }
        | ClientFrame::GitFetch { .. }
        | ClientFrame::GitPull { .. }
        | ClientFrame::GitPush { .. }
        | ClientFrame::GitBranches { .. }
        | ClientFrame::GitCheckout { .. }
        | ClientFrame::GitGraph { .. }
        | ClientFrame::GitGenerateCommitMessage { .. }) => {
            dispatch_git_frame(conn_id, frame, parts)
        }
        frame @ (ClientFrame::FsList { .. }
        | ClientFrame::FsRead { .. }
        | ClientFrame::FsWrite { .. }
        | ClientFrame::TerminalOpen { .. }
        | ClientFrame::TerminalWrite { .. }
        | ClientFrame::TerminalResize { .. }
        | ClientFrame::TerminalClose { .. }) => dispatch_workspace_frame(conn_id, frame, parts),
        ClientFrame::WorktreeGet { id, session_id } => {
            if let Err((code, message)) = hub.check_session(conn_id, &session_id) {
                hub.send_error(conn_id, Some(id), code, message);
            } else {
                match serde_json::to_value(crate::worktree::settings()) {
                    Ok(value) => hub.send_result(conn_id, id, &value),
                    Err(error) => {
                        hub.send_error(conn_id, Some(id), CODE_INTERNAL, &error.to_string())
                    }
                }
            }
        }
        ClientFrame::WorktreeCleanup { id, session_id } => {
            if let Err((code, message)) = hub.check_session(conn_id, &session_id) {
                hub.send_error(conn_id, Some(id), code, message);
            } else {
                let worker = Arc::clone(hub);
                tokio::task::spawn_blocking(move || {
                    let busy = |key: &str| worker_busy(&worker, key);
                    match crate::worktree::cleanup(busy) {
                        Ok(removed) => worker.send_result(
                            conn_id,
                            id,
                            &serde_json::json!({ "removed": removed }),
                        ),
                        Err(message) => {
                            worker.send_error(conn_id, Some(id), CODE_INTERNAL, &message)
                        }
                    }
                });
            }
        }
        ClientFrame::Reject { id, code, message } => hub.send_error(conn_id, id, code, &message),
    }
}
