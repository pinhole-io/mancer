use std::io::{BufRead, Write};

use serde::Serialize;
use serde_json::{Value, json};

use crate::error::{CODE_INVALID, CODE_METHOD, CODE_PARAMS, CODE_PARSE, ProtocolError};
use crate::git::{
    MAX_COMMIT_MESSAGE, MAX_GIT_PATHS, valid_commit_message, valid_git_ref, valid_git_sha,
};
use crate::message::{
    AgentConfig, AskMode, BotConfig, BotId, Decision, FeatureFlags, JobSave, MAX_AGENT_ARGS,
    MAX_AGENTS, MAX_FS_BYTES, MAX_HOST_FOLDER, MAX_LOG_TEXT, MAX_TERMINAL_WRITE, METHOD_ANSWER,
    METHOD_APPROVAL_LIST, METHOD_BOT_DELETE, METHOD_BOT_LIST, METHOD_BOT_LIVE_VIEW,
    METHOD_BOT_PAUSE, METHOD_BOT_RELEASE_TAKEOVER, METHOD_BOT_SAVE, METHOD_BOT_WAKE, METHOD_CANCEL,
    METHOD_CLEAR, METHOD_CONFIG_GET, METHOD_CONFIG_SET, METHOD_DECIDE, METHOD_DELETE, METHOD_EVENT,
    METHOD_FEATURES_GET, METHOD_FEATURES_SET, METHOD_FS_LIST, METHOD_FS_READ, METHOD_FS_WRITE,
    METHOD_GIT_BRANCHES, METHOD_GIT_CHECKOUT, METHOD_GIT_COMMIT, METHOD_GIT_DIFF,
    METHOD_GIT_DISCARD, METHOD_GIT_FETCH, METHOD_GIT_GENERATE_COMMIT_MESSAGE, METHOD_GIT_GRAPH,
    METHOD_GIT_PULL, METHOD_GIT_PUSH, METHOD_GIT_REPOS, METHOD_GIT_STAGE, METHOD_GIT_STATUS,
    METHOD_GIT_SYNC, METHOD_GIT_UNSTAGE, METHOD_JOB_LIST, METHOD_JOB_PAUSE, METHOD_JOB_REMOVE,
    METHOD_JOB_RESUME, METHOD_JOB_RUN, METHOD_JOB_SAVE, METHOD_MODEL, METHOD_MODELS, METHOD_OPEN,
    METHOD_PATHS, METHOD_PERMISSIONS_GET, METHOD_PERMISSIONS_SET, METHOD_PROMPT,
    METHOD_QUESTION_LIST, METHOD_REVIEW_ACCEPT, METHOD_REVIEW_DIFF, METHOD_REVIEW_LIST,
    METHOD_REVIEW_TOSS, METHOD_RULES_DELETE, METHOD_RULES_LIST, METHOD_RULES_PUT,
    METHOD_SERVICE_LIST, METHOD_SERVICE_LOGS, METHOD_SERVICE_PERSIST, METHOD_SERVICE_RESTART,
    METHOD_SERVICE_START, METHOD_SERVICE_STOP, METHOD_SETUP_SAVE_KEY, METHOD_SETUP_STATUS,
    METHOD_START, METHOD_TERMINAL_CLOSE, METHOD_TERMINAL_OPEN, METHOD_TERMINAL_RESIZE,
    METHOD_TERMINAL_WRITE, METHOD_THINKING, METHOD_THREAD_COMMENT, METHOD_THREAD_LOG,
    METHOD_THREAD_MOUNT, METHOD_THREAD_REWIND, METHOD_THREADS, METHOD_WORKTREE_CLEANUP,
    METHOD_WORKTREE_GET, OpenTarget, RequestId, RuleApply, ServerNotice, SessionId, SetupKey,
    TurnSource, WorkspacePlan, parse_setup_key, valid_agent_name, valid_agent_word,
    valid_host_folder, valid_job_target, valid_terminal_grid, valid_terminal_id, valid_thread_id,
    valid_workspace_path,
};
use crate::socket::{MAX_FRAME_BYTES, set_mode};

#[derive(Debug)]
pub enum ClientFrame {
    Start {
        id: u64,
    },
    Prompt {
        id: u64,
        session_id: SessionId,
        target: TurnSource,
        text: String,
        resume_user: Option<u32>,
    },
    Cancel {
        id: u64,
        session_id: SessionId,
        target: TurnSource,
    },
    Decide {
        id: u64,
        session_id: SessionId,
        request_id: RequestId,
        decision: Decision,
    },
    Answer {
        id: u64,
        session_id: SessionId,
        request_id: RequestId,
        answer: crate::message::QuestionAnswer,
    },
    ApprovalList {
        id: u64,
        session_id: SessionId,
    },
    QuestionList {
        id: u64,
        session_id: SessionId,
    },
    Threads {
        id: u64,
        session_id: SessionId,
    },
    Open {
        id: u64,
        session_id: SessionId,
        target: OpenTarget,
        folder: Option<String>,
        workspace: Option<WorkspacePlan>,
    },
    Models {
        id: u64,
        session_id: SessionId,
        target: TurnSource,
    },
    Model {
        id: u64,
        session_id: SessionId,
        target: TurnSource,
        model: String,
    },
    Thinking {
        id: u64,
        session_id: SessionId,
        target: TurnSource,
        level: String,
    },
    Paths {
        id: u64,
        session_id: SessionId,
        folder: String,
        query: String,
    },
    Delete {
        id: u64,
        session_id: SessionId,
        target: TurnSource,
    },
    Clear {
        id: u64,
        session_id: SessionId,
        target: TurnSource,
    },
    ServiceList {
        id: u64,
        session_id: SessionId,
    },
    ServiceLogs {
        id: u64,
        session_id: SessionId,
        service_id: String,
    },
    ServiceStart {
        id: u64,
        session_id: SessionId,
        name: String,
        project: String,
        run: String,
    },
    ServiceStop {
        id: u64,
        session_id: SessionId,
        service_id: String,
    },
    ServiceRestart {
        id: u64,
        session_id: SessionId,
        service_id: String,
    },
    ServicePersist {
        id: u64,
        session_id: SessionId,
        service_id: String,
    },
    ReviewList {
        id: u64,
        session_id: SessionId,
        folder: String,
    },
    ReviewDiff {
        id: u64,
        session_id: SessionId,
        folder: String,
        review_id: String,
    },
    ReviewAccept {
        id: u64,
        session_id: SessionId,
        folder: String,
        review_id: String,
    },
    ReviewToss {
        id: u64,
        session_id: SessionId,
        folder: String,
        review_id: String,
    },
    JobList {
        id: u64,
        session_id: SessionId,
    },
    JobRun {
        id: u64,
        session_id: SessionId,
        job_id: String,
    },
    JobPause {
        id: u64,
        session_id: SessionId,
        job_id: String,
    },
    JobResume {
        id: u64,
        session_id: SessionId,
        job_id: String,
    },
    JobSave {
        id: u64,
        session_id: SessionId,
        draft: JobSave,
    },
    JobRemove {
        id: u64,
        session_id: SessionId,
        job_id: String,
    },
    BotList {
        id: u64,
        session_id: SessionId,
    },
    BotSave {
        id: u64,
        session_id: SessionId,
        bot: BotConfig,
    },
    BotDelete {
        id: u64,
        session_id: SessionId,
        bot_id: BotId,
    },
    BotWake {
        id: u64,
        session_id: SessionId,
        bot_id: BotId,
        prompt: Option<String>,
    },
    BotPause {
        id: u64,
        session_id: SessionId,
        bot_id: BotId,
    },
    BotLiveView {
        id: u64,
        session_id: SessionId,
        bot_id: BotId,
        interactive: bool,
    },
    BotReleaseTakeover {
        id: u64,
        session_id: SessionId,
        bot_id: BotId,
    },
    ConfigGet {
        id: u64,
        session_id: SessionId,
        section: String,
    },
    ConfigSet {
        id: u64,
        session_id: SessionId,
        section: String,
        agents: Vec<AgentConfig>,
    },
    FeaturesGet {
        id: u64,
        session_id: SessionId,
    },
    FeaturesSet {
        id: u64,
        session_id: SessionId,
        flags: FeatureFlags,
    },
    PermissionsGet {
        id: u64,
        session_id: SessionId,
    },
    PermissionsSet {
        id: u64,
        session_id: SessionId,
        mode: AskMode,
    },
    RulesList {
        id: u64,
        session_id: SessionId,
    },
    RulesPut {
        id: u64,
        session_id: SessionId,
        rule_id: String,
        previous_id: Option<String>,
        mode: RuleApply,
        description: String,
        paths: Vec<String>,
        body: String,
    },
    RulesDelete {
        id: u64,
        session_id: SessionId,
        rule_id: String,
    },
    SetupStatus {
        id: u64,
        session_id: SessionId,
    },
    SetupSaveKey {
        id: u64,
        session_id: SessionId,
        key: SetupKey,
    },
    FsList {
        id: u64,
        session_id: SessionId,
        folder: String,
        path: String,
    },
    FsRead {
        id: u64,
        session_id: SessionId,
        folder: String,
        path: String,
    },
    FsWrite {
        id: u64,
        session_id: SessionId,
        folder: String,
        path: String,
        text: String,
        expected_version: Option<String>,
    },
    TerminalOpen {
        id: u64,
        session_id: SessionId,
        folder: String,
        cols: u16,
        rows: u16,
    },
    TerminalWrite {
        id: u64,
        session_id: SessionId,
        terminal_id: String,
        data: Vec<u8>,
    },
    TerminalResize {
        id: u64,
        session_id: SessionId,
        terminal_id: String,
        cols: u16,
        rows: u16,
    },
    TerminalClose {
        id: u64,
        session_id: SessionId,
        terminal_id: String,
    },
    GitRepos {
        id: u64,
        session_id: SessionId,
        folder: String,
    },
    GitStatus {
        id: u64,
        session_id: SessionId,
        folder: String,
        repo: String,
    },
    GitStage {
        id: u64,
        session_id: SessionId,
        folder: String,
        repo: String,
        paths: Vec<String>,
    },
    GitUnstage {
        id: u64,
        session_id: SessionId,
        folder: String,
        repo: String,
        paths: Vec<String>,
    },
    GitDiscard {
        id: u64,
        session_id: SessionId,
        folder: String,
        repo: String,
        paths: Vec<String>,
    },
    GitDiff {
        id: u64,
        session_id: SessionId,
        folder: String,
        repo: String,
        path: String,
        staged: bool,
        sha: String,
    },
    GitCommit {
        id: u64,
        session_id: SessionId,
        folder: String,
        repo: String,
        message: String,
        amend: bool,
        stage_all: bool,
    },
    GitSync {
        id: u64,
        session_id: SessionId,
        folder: String,
        repo: String,
    },
    GitFetch {
        id: u64,
        session_id: SessionId,
        folder: String,
        repo: String,
    },
    GitPull {
        id: u64,
        session_id: SessionId,
        folder: String,
        repo: String,
    },
    GitPush {
        id: u64,
        session_id: SessionId,
        folder: String,
        repo: String,
    },
    GitBranches {
        id: u64,
        session_id: SessionId,
        folder: String,
        repo: String,
    },
    GitCheckout {
        id: u64,
        session_id: SessionId,
        folder: String,
        repo: String,
        name: String,
        create: bool,
    },
    GitGraph {
        id: u64,
        session_id: SessionId,
        folder: String,
        repo: String,
        filter: String,
    },
    GitGenerateCommitMessage {
        id: u64,
        session_id: SessionId,
        folder: String,
        repo: String,
    },
    ThreadLog {
        id: u64,
        session_id: SessionId,
        target: TurnSource,
        after: u64,
        limit: u32,
    },
    ThreadRewind {
        id: u64,
        session_id: SessionId,
        target: TurnSource,
        seq: u64,
    },
    ThreadComment {
        id: u64,
        session_id: SessionId,
        target: TurnSource,
        parent: u64,
        text: String,
    },
    ThreadMount {
        id: u64,
        session_id: SessionId,
        target: TurnSource,
    },
    WorktreeGet {
        id: u64,
        session_id: SessionId,
    },
    WorktreeCleanup {
        id: u64,
        session_id: SessionId,
    },
    Reject {
        id: Option<u64>,
        code: i64,
        message: String,
    },
}

pub fn read_frame(reader: &mut impl BufRead) -> Result<Vec<u8>, ProtocolError> {
    let mut buf = Vec::new();
    loop {
        let available = reader.fill_buf().map_err(|source| ProtocolError::Io {
            path: std::path::PathBuf::from("socket"),
            source,
        })?;
        if available.is_empty() {
            if buf.is_empty() {
                return Err(ProtocolError::Disconnected);
            }
            return Err(ProtocolError::Message(
                "the frame has no newline".to_string(),
            ));
        }
        if let Some(pos) = available.iter().position(|byte| *byte == b'\n') {
            if buf.len().saturating_add(pos) > MAX_FRAME_BYTES {
                reader.consume(pos.saturating_add(1));
                return Err(ProtocolError::FrameTooLarge);
            }
            buf.extend_from_slice(&available[..=pos]);
            reader.consume(pos.saturating_add(1));
            pop_newline(&mut buf);
            return Ok(buf);
        }
        if buf.len().saturating_add(available.len()) > MAX_FRAME_BYTES {
            drain_until_newline(reader)?;
            return Err(ProtocolError::FrameTooLarge);
        }
        let count = available.len();
        buf.extend_from_slice(available);
        reader.consume(count);
    }
}

fn drain_until_newline(reader: &mut impl BufRead) -> Result<(), ProtocolError> {
    loop {
        let available = reader.fill_buf().map_err(|source| ProtocolError::Io {
            path: std::path::PathBuf::from("socket"),
            source,
        })?;
        if available.is_empty() {
            return Ok(());
        }
        if let Some(pos) = available.iter().position(|byte| *byte == b'\n') {
            reader.consume(pos.saturating_add(1));
            return Ok(());
        }
        let count = available.len();
        reader.consume(count);
    }
}

fn pop_newline(buf: &mut Vec<u8>) {
    if buf.last() == Some(&b'\n') {
        buf.pop();
    }
    if buf.last() == Some(&b'\r') {
        buf.pop();
    }
}

pub fn write_frame(writer: &mut impl Write, bytes: &[u8]) -> Result<(), ProtocolError> {
    if bytes.len() > MAX_FRAME_BYTES {
        return Err(ProtocolError::FrameTooLarge);
    }
    writer
        .write_all(bytes)
        .and_then(|_| writer.write_all(b"\n"))
        .and_then(|_| writer.flush())
        .map_err(|source| ProtocolError::Io {
            path: std::path::PathBuf::from("socket"),
            source,
        })
}

pub fn encode_result(id: u64, result: &impl Serialize) -> Result<Vec<u8>, ProtocolError> {
    encode(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result,
    }))
}

pub fn encode_error(id: Option<u64>, code: i64, message: &str) -> Result<Vec<u8>, ProtocolError> {
    let mut body = json!({
        "jsonrpc": "2.0",
        "error": { "code": code, "message": cap(message) },
    });
    if let Some(id) = id {
        body["id"] = json!(id);
    }
    encode(&body)
}

pub fn encode_event(notice: &ServerNotice) -> Result<Vec<u8>, ProtocolError> {
    encode(&json!({
        "jsonrpc": "2.0",
        "method": METHOD_EVENT,
        "params": notice,
    }))
}

pub fn encode_request(id: u64, method: &str, params: Value) -> Result<Vec<u8>, ProtocolError> {
    encode(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params,
    }))
}

fn encode(value: &Value) -> Result<Vec<u8>, ProtocolError> {
    serde_json::to_vec(value).map_err(|source| ProtocolError::Json(source.to_string()))
}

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
        METHOD_SERVICE_LIST => match session_params(&params) {
            Ok(session_id) => ClientFrame::ServiceList { id, session_id },
            Err(message) => reject_params(id, message),
        },
        METHOD_SERVICE_LOGS => match service_id_params(&params) {
            Ok((session_id, service_id)) => ClientFrame::ServiceLogs {
                id,
                session_id,
                service_id,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_SERVICE_START => match service_start_params(&params) {
            Ok((session_id, name, project, run)) => ClientFrame::ServiceStart {
                id,
                session_id,
                name,
                project,
                run,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_SERVICE_STOP => match service_id_params(&params) {
            Ok((session_id, service_id)) => ClientFrame::ServiceStop {
                id,
                session_id,
                service_id,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_SERVICE_RESTART => match service_id_params(&params) {
            Ok((session_id, service_id)) => ClientFrame::ServiceRestart {
                id,
                session_id,
                service_id,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_SERVICE_PERSIST => match service_id_params(&params) {
            Ok((session_id, service_id)) => ClientFrame::ServicePersist {
                id,
                session_id,
                service_id,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_REVIEW_LIST => match folder_params(&params) {
            Ok((session_id, folder)) => ClientFrame::ReviewList {
                id,
                session_id,
                folder,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_REVIEW_DIFF => match review_id_params(&params) {
            Ok((session_id, folder, review_id)) => ClientFrame::ReviewDiff {
                id,
                session_id,
                folder,
                review_id,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_REVIEW_ACCEPT => match review_id_params(&params) {
            Ok((session_id, folder, review_id)) => ClientFrame::ReviewAccept {
                id,
                session_id,
                folder,
                review_id,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_REVIEW_TOSS => match review_id_params(&params) {
            Ok((session_id, folder, review_id)) => ClientFrame::ReviewToss {
                id,
                session_id,
                folder,
                review_id,
            },
            Err(message) => reject_params(id, message),
        },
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
        METHOD_JOB_LIST => match session_params(&params) {
            Ok(session_id) => ClientFrame::JobList { id, session_id },
            Err(message) => reject_params(id, message),
        },
        METHOD_JOB_RUN => match job_id_params(&params) {
            Ok((session_id, job_id)) => ClientFrame::JobRun {
                id,
                session_id,
                job_id,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_JOB_PAUSE => match job_id_params(&params) {
            Ok((session_id, job_id)) => ClientFrame::JobPause {
                id,
                session_id,
                job_id,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_JOB_RESUME => match job_id_params(&params) {
            Ok((session_id, job_id)) => ClientFrame::JobResume {
                id,
                session_id,
                job_id,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_JOB_SAVE => match job_save_params(&params) {
            Ok((session_id, draft)) => ClientFrame::JobSave {
                id,
                session_id,
                draft,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_JOB_REMOVE => match job_id_params(&params) {
            Ok((session_id, job_id)) => ClientFrame::JobRemove {
                id,
                session_id,
                job_id,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_BOT_LIST => match session_params(&params) {
            Ok(session_id) => ClientFrame::BotList { id, session_id },
            Err(message) => reject_params(id, message),
        },
        METHOD_BOT_SAVE => match bot_save_params(&params) {
            Ok((session_id, bot)) => ClientFrame::BotSave {
                id,
                session_id,
                bot,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_BOT_DELETE => match bot_id_params(&params) {
            Ok((session_id, bot_id)) => ClientFrame::BotDelete {
                id,
                session_id,
                bot_id,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_BOT_WAKE => match bot_wake_params(&params) {
            Ok((session_id, bot_id, prompt)) => ClientFrame::BotWake {
                id,
                session_id,
                bot_id,
                prompt,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_BOT_PAUSE => match bot_id_params(&params) {
            Ok((session_id, bot_id)) => ClientFrame::BotPause {
                id,
                session_id,
                bot_id,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_BOT_LIVE_VIEW => match bot_live_view_params(&params) {
            Ok((session_id, bot_id, interactive)) => ClientFrame::BotLiveView {
                id,
                session_id,
                bot_id,
                interactive,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_BOT_RELEASE_TAKEOVER => match bot_id_params(&params) {
            Ok((session_id, bot_id)) => ClientFrame::BotReleaseTakeover {
                id,
                session_id,
                bot_id,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_CONFIG_GET => match config_get_params(&params) {
            Ok((session_id, section)) => ClientFrame::ConfigGet {
                id,
                session_id,
                section,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_CONFIG_SET => match config_set_params(&params) {
            Ok((session_id, section, agents)) => ClientFrame::ConfigSet {
                id,
                session_id,
                section,
                agents,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_FEATURES_GET => match session_params(&params) {
            Ok(session_id) => ClientFrame::FeaturesGet { id, session_id },
            Err(message) => reject_params(id, message),
        },
        METHOD_FEATURES_SET => match features_params(&params) {
            Ok((session_id, flags)) => ClientFrame::FeaturesSet {
                id,
                session_id,
                flags,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_PERMISSIONS_GET => match session_params(&params) {
            Ok(session_id) => ClientFrame::PermissionsGet { id, session_id },
            Err(message) => reject_params(id, message),
        },
        METHOD_PERMISSIONS_SET => match permissions_params(&params) {
            Ok((session_id, mode)) => ClientFrame::PermissionsSet {
                id,
                session_id,
                mode,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_RULES_LIST => match session_params(&params) {
            Ok(session_id) => ClientFrame::RulesList { id, session_id },
            Err(message) => reject_params(id, message),
        },
        METHOD_RULES_PUT => match rules_put_params(&params) {
            Ok(RulesPutParams {
                session_id,
                rule_id,
                previous_id,
                mode,
                description,
                paths,
                body,
            }) => ClientFrame::RulesPut {
                id,
                session_id,
                rule_id,
                previous_id,
                mode,
                description,
                paths,
                body,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_RULES_DELETE => match rules_delete_params(&params) {
            Ok((session_id, rule_id)) => ClientFrame::RulesDelete {
                id,
                session_id,
                rule_id,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_SETUP_STATUS => match session_params(&params) {
            Ok(session_id) => ClientFrame::SetupStatus { id, session_id },
            Err(message) => reject_params(id, message),
        },
        METHOD_SETUP_SAVE_KEY => match setup_key_params(&params) {
            Ok((session_id, key)) => ClientFrame::SetupSaveKey {
                id,
                session_id,
                key,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_FS_LIST => match fs_path_params(&params) {
            Ok((session_id, folder, path)) => ClientFrame::FsList {
                id,
                session_id,
                folder,
                path,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_FS_READ => match fs_path_params(&params) {
            Ok((session_id, folder, path)) => ClientFrame::FsRead {
                id,
                session_id,
                folder,
                path,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_FS_WRITE => match fs_write_params(&params) {
            Ok((session_id, folder, path, text, expected_version)) => ClientFrame::FsWrite {
                id,
                session_id,
                folder,
                path,
                text,
                expected_version,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_TERMINAL_OPEN => match terminal_open_params(&params) {
            Ok((session_id, folder, cols, rows)) => ClientFrame::TerminalOpen {
                id,
                session_id,
                folder,
                cols,
                rows,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_TERMINAL_WRITE => match terminal_write_params(&params) {
            Ok((session_id, terminal_id, data)) => ClientFrame::TerminalWrite {
                id,
                session_id,
                terminal_id,
                data,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_TERMINAL_RESIZE => match terminal_resize_params(&params) {
            Ok((session_id, terminal_id, cols, rows)) => ClientFrame::TerminalResize {
                id,
                session_id,
                terminal_id,
                cols,
                rows,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_TERMINAL_CLOSE => match terminal_id_params(&params) {
            Ok((session_id, terminal_id)) => ClientFrame::TerminalClose {
                id,
                session_id,
                terminal_id,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_GIT_REPOS => match folder_params(&params) {
            Ok((session_id, folder)) => ClientFrame::GitRepos {
                id,
                session_id,
                folder,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_GIT_STATUS => match git_repo_params(&params) {
            Ok((session_id, folder, repo)) => ClientFrame::GitStatus {
                id,
                session_id,
                folder,
                repo,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_GIT_STAGE => match git_paths_params(&params) {
            Ok((session_id, folder, repo, paths)) => ClientFrame::GitStage {
                id,
                session_id,
                folder,
                repo,
                paths,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_GIT_UNSTAGE => match git_paths_params(&params) {
            Ok((session_id, folder, repo, paths)) => ClientFrame::GitUnstage {
                id,
                session_id,
                folder,
                repo,
                paths,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_GIT_DISCARD => match git_paths_params(&params) {
            Ok((session_id, folder, repo, paths)) => ClientFrame::GitDiscard {
                id,
                session_id,
                folder,
                repo,
                paths,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_GIT_DIFF => match git_diff_params(&params) {
            Ok((session_id, folder, repo, path, staged, sha)) => ClientFrame::GitDiff {
                id,
                session_id,
                folder,
                repo,
                path,
                staged,
                sha,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_GIT_COMMIT => match git_commit_params(&params) {
            Ok((session_id, folder, repo, message, amend, stage_all)) => ClientFrame::GitCommit {
                id,
                session_id,
                folder,
                repo,
                message,
                amend,
                stage_all,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_GIT_SYNC => match git_repo_params(&params) {
            Ok((session_id, folder, repo)) => ClientFrame::GitSync {
                id,
                session_id,
                folder,
                repo,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_GIT_FETCH => match git_repo_params(&params) {
            Ok((session_id, folder, repo)) => ClientFrame::GitFetch {
                id,
                session_id,
                folder,
                repo,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_GIT_PULL => match git_repo_params(&params) {
            Ok((session_id, folder, repo)) => ClientFrame::GitPull {
                id,
                session_id,
                folder,
                repo,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_GIT_PUSH => match git_repo_params(&params) {
            Ok((session_id, folder, repo)) => ClientFrame::GitPush {
                id,
                session_id,
                folder,
                repo,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_GIT_BRANCHES => match git_repo_params(&params) {
            Ok((session_id, folder, repo)) => ClientFrame::GitBranches {
                id,
                session_id,
                folder,
                repo,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_GIT_CHECKOUT => match git_checkout_params(&params) {
            Ok((session_id, folder, repo, name, create)) => ClientFrame::GitCheckout {
                id,
                session_id,
                folder,
                repo,
                name,
                create,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_GIT_GRAPH => match git_graph_params(&params) {
            Ok((session_id, folder, repo, filter)) => ClientFrame::GitGraph {
                id,
                session_id,
                folder,
                repo,
                filter,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_WORKTREE_GET => match session_params(&params) {
            Ok(session_id) => ClientFrame::WorktreeGet { id, session_id },
            Err(message) => reject_params(id, message),
        },
        METHOD_WORKTREE_CLEANUP => match session_params(&params) {
            Ok(session_id) => ClientFrame::WorktreeCleanup { id, session_id },
            Err(message) => reject_params(id, message),
        },
        METHOD_GIT_GENERATE_COMMIT_MESSAGE => match git_repo_params(&params) {
            Ok((session_id, folder, repo)) => ClientFrame::GitGenerateCommitMessage {
                id,
                session_id,
                folder,
                repo,
            },
            Err(message) => reject_params(id, message),
        },
        _ => ClientFrame::Reject {
            id: Some(id),
            code: CODE_METHOD,
            message: "unknown method".to_string(),
        },
    }
}

fn setup_key_params(params: &Value) -> Result<(SessionId, SetupKey), String> {
    let session_id = session_params(params)?;
    let provider = required_str(params, "provider")?;
    let api_key = required_str(params, "api_key")?;
    let base_url = params.get("base_url").and_then(Value::as_str);
    let key = parse_setup_key(&provider, &api_key, base_url).map_err(str::to_string)?;
    Ok((session_id, key))
}

fn session_params(params: &Value) -> Result<SessionId, String> {
    SessionId::new(required_str(params, "session_id")?).map_err(|error| error.to_string())
}

fn turn_source_field(params: &Value, key: &str) -> Result<TurnSource, String> {
    let raw = params
        .get(key)
        .cloned()
        .ok_or_else(|| format!("missing {key}"))?;
    let target: TurnSource =
        serde_json::from_value(raw).map_err(|_| "invalid target".to_string())?;
    if !target.is_valid() {
        return Err("invalid target".to_string());
    }
    Ok(target)
}

fn target_params(params: &Value) -> Result<(SessionId, TurnSource), String> {
    let session_id = session_params(params)?;
    let target = turn_source_field(params, "target")?;
    Ok((session_id, target))
}

fn optional_u64(params: &Value, key: &str) -> Result<u64, String> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(0),
        Some(Value::Number(number)) => number.as_u64().ok_or_else(|| format!("invalid {key}")),
        _ => Err(format!("invalid {key}")),
    }
}

fn thread_log_params(params: &Value) -> Result<(SessionId, TurnSource, u64, u32), String> {
    let (session_id, target) = target_params(params)?;
    let after = optional_u64(params, "after")?;
    let limit = match params.get("limit") {
        None | Some(Value::Null) => 200,
        Some(Value::Number(number)) => {
            let value = number.as_u64().ok_or_else(|| "invalid limit".to_string())?;
            if value == 0 || value > 200 {
                return Err("the limit is too large".to_string());
            }
            value as u32
        }
        _ => return Err("invalid limit".to_string()),
    };
    Ok((session_id, target, after, limit))
}

fn thread_rewind_params(params: &Value) -> Result<(SessionId, TurnSource, u64), String> {
    let (session_id, target) = target_params(params)?;
    let seq = params
        .get("seq")
        .and_then(Value::as_u64)
        .ok_or_else(|| "missing seq".to_string())?;
    Ok((session_id, target, seq))
}

fn thread_comment_params(params: &Value) -> Result<(SessionId, TurnSource, u64, String), String> {
    let (session_id, target) = target_params(params)?;
    let parent = optional_u64(params, "parent")?;
    let text = required_str(params, "text")?;
    if text.chars().count() > MAX_LOG_TEXT || text.contains('\0') || text.trim().is_empty() {
        return Err("the comment is empty or too large".to_string());
    }
    Ok((session_id, target, parent, text))
}

fn prompt_params(params: &Value) -> Result<(SessionId, TurnSource, String, Option<u32>), String> {
    let (session_id, target) = target_params(params)?;
    let text = required_str(params, "text")?;
    if text.len() > MAX_FRAME_BYTES || text.contains('\0') {
        return Err("the prompt is too large".to_string());
    }
    let resume_user = match params.get("resume_user") {
        None | Some(Value::Null) => None,
        Some(Value::Number(number)) => {
            let value = number
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or_else(|| "invalid resume_user".to_string())?;
            Some(value)
        }
        Some(_) => return Err("invalid resume_user".to_string()),
    };
    Ok((session_id, target, text, resume_user))
}

fn open_params(
    params: &Value,
) -> Result<(SessionId, OpenTarget, Option<String>, Option<WorkspacePlan>), String> {
    let session_id = session_params(params)?;
    let raw = params
        .get("target")
        .cloned()
        .ok_or_else(|| "missing target".to_string())?;
    let target: OpenTarget =
        serde_json::from_value(raw).map_err(|_| "invalid target".to_string())?;
    let target = normalize_open_target(target)?;
    let folder = optional_folder(params)?;
    let workspace = optional_workspace(params)?;
    Ok((session_id, target, folder, workspace))
}

fn optional_workspace(params: &Value) -> Result<Option<WorkspacePlan>, String> {
    let Some(value) = params.get("workspace") else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    let plan: WorkspacePlan =
        serde_json::from_value(value.clone()).map_err(|_| "invalid workspace".to_string())?;
    match plan.mode.as_str() {
        "folder" | "branch" | "checkout" | "attach" => {}
        _ => return Err("invalid workspace".to_string()),
    }
    if !plan.base.is_empty() && !valid_git_ref(&plan.base) {
        return Err("invalid branch".to_string());
    }
    if !plan.branch.is_empty() && !valid_git_ref(&plan.branch) {
        return Err("invalid branch".to_string());
    }
    if plan.repos.len() > 32 {
        return Err("invalid workspace".to_string());
    }
    for repo in &plan.repos {
        if !repo.is_empty() && !valid_workspace_path(repo) {
            return Err("invalid workspace".to_string());
        }
    }
    if plan.prompt.len() > MAX_LOG_TEXT {
        return Err("the prompt is too large".to_string());
    }
    Ok(Some(plan))
}

fn normalize_open_target(target: OpenTarget) -> Result<OpenTarget, String> {
    match target {
        OpenTarget::Agent { agent, thread_id } => {
            let agent = agent.filter(|name| !name.is_empty());
            if let Some(name) = &agent
                && !valid_agent_name(name)
            {
                return Err("invalid agent".to_string());
            }
            let thread_id = clean_optional_thread(thread_id)?;
            Ok(OpenTarget::Agent { agent, thread_id })
        }
        OpenTarget::Bot { bot_id, thread_id } => {
            let thread_id = clean_optional_thread(thread_id)?;
            Ok(OpenTarget::Bot { bot_id, thread_id })
        }
        OpenTarget::Chief { thread_id } => {
            let thread_id = clean_optional_thread(thread_id)?;
            Ok(OpenTarget::Chief { thread_id })
        }
    }
}

fn clean_optional_thread(thread_id: Option<String>) -> Result<Option<String>, String> {
    let thread_id = thread_id.filter(|id| !id.is_empty());
    if let Some(id) = &thread_id
        && !valid_thread_id(id)
    {
        return Err("invalid thread id".to_string());
    }
    Ok(thread_id)
}

fn optional_folder(params: &Value) -> Result<Option<String>, String> {
    let Some(value) = params.get("folder") else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    let folder = value
        .as_str()
        .ok_or_else(|| "invalid folder".to_string())?
        .trim();
    if folder.is_empty() {
        return Ok(None);
    }
    if !valid_host_folder(folder) {
        return Err("invalid folder".to_string());
    }
    Ok(Some(folder.to_string()))
}

fn required_folder(params: &Value) -> Result<String, String> {
    let folder = required_str(params, "folder")?;
    if !valid_host_folder(&folder) {
        return Err("invalid folder".to_string());
    }
    Ok(folder)
}

fn folder_params(params: &Value) -> Result<(SessionId, String), String> {
    let session_id = session_params(params)?;
    let folder = required_folder(params)?;
    Ok((session_id, folder))
}

fn model_params(params: &Value) -> Result<(SessionId, TurnSource, String), String> {
    let (session_id, target) = target_params(params)?;
    let model = required_str(params, "model")?;
    if model.is_empty() || model.len() > 200 || model.contains(['\0', '\n', '\r']) {
        return Err("invalid model".to_string());
    }
    Ok((session_id, target, model))
}

fn thinking_params(params: &Value) -> Result<(SessionId, TurnSource, String), String> {
    let (session_id, target) = target_params(params)?;
    let level = required_str(params, "level")?;
    if level.is_empty() || level.len() > 16 || level.contains(['\0', '\n', '\r']) {
        return Err("invalid thinking level".to_string());
    }
    Ok((session_id, target, level))
}

const MAX_RULE_BODY: usize = 64 * 1024;
const MAX_RULE_DESCRIPTION: usize = 512;
const MAX_RULE_PATHS: usize = 32;
const MAX_RULE_PATH: usize = 256;

struct RulesPutParams {
    session_id: SessionId,
    rule_id: String,
    previous_id: Option<String>,
    mode: RuleApply,
    description: String,
    paths: Vec<String>,
    body: String,
}

fn rules_put_params(params: &Value) -> Result<RulesPutParams, String> {
    let session_id = session_params(params)?;
    let rule_id = rule_id_param(params, "id")?;
    let previous_id = optional_rule_id(params, "previous_id")?;
    let mode = required_str(params, "mode")?;
    let mode = RuleApply::parse(&mode).ok_or_else(|| "unknown rule mode".to_string())?;
    let description = required_str(params, "description")?;
    if description.len() > MAX_RULE_DESCRIPTION || description.chars().any(char::is_control) {
        return Err("invalid rule description".to_string());
    }
    let paths = rule_paths(params)?;
    let body = required_str(params, "body")?;
    if body.trim().is_empty() || body.len() > MAX_RULE_BODY || body.contains('\0') {
        return Err("invalid rule text".to_string());
    }
    Ok(RulesPutParams {
        session_id,
        rule_id,
        previous_id,
        mode,
        description,
        paths,
        body,
    })
}

fn rules_delete_params(params: &Value) -> Result<(SessionId, String), String> {
    let session_id = session_params(params)?;
    let rule_id = rule_id_param(params, "id")?;
    Ok((session_id, rule_id))
}

fn rule_id_param(params: &Value, key: &str) -> Result<String, String> {
    let id = required_str(params, key)?;
    if !valid_rule_id(&id) {
        return Err("invalid rule id".to_string());
    }
    Ok(id)
}

fn optional_rule_id(params: &Value, key: &str) -> Result<Option<String>, String> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) if value.is_empty() => Ok(None),
        Some(Value::String(value)) if valid_rule_id(value) => Ok(Some(value.clone())),
        Some(_) => Err("invalid rule id".to_string()),
    }
}

fn valid_rule_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && !id.starts_with('.')
        && !id.contains("..")
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
}

fn rule_paths(params: &Value) -> Result<Vec<String>, String> {
    let Some(value) = params.get("paths") else {
        return Ok(Vec::new());
    };
    let Value::Array(items) = value else {
        return Err("invalid rule paths".to_string());
    };
    if items.len() > MAX_RULE_PATHS {
        return Err("invalid rule paths".to_string());
    }
    let mut paths = Vec::new();
    for item in items {
        let Some(path) = item.as_str() else {
            return Err("invalid rule paths".to_string());
        };
        if path.is_empty() || path.len() > MAX_RULE_PATH || path.chars().any(char::is_control) {
            return Err("invalid rule paths".to_string());
        }
        paths.push(path.to_string());
    }
    Ok(paths)
}

fn permissions_params(params: &Value) -> Result<(SessionId, AskMode), String> {
    let session_id = session_params(params)?;
    let mode = required_str(params, "mode")?;
    let mode = AskMode::parse(&mode).ok_or_else(|| "unknown permission mode".to_string())?;
    Ok((session_id, mode))
}

fn features_params(params: &Value) -> Result<(SessionId, FeatureFlags), String> {
    let session_id = session_params(params)?;
    Ok((
        session_id,
        FeatureFlags {
            services: required_bool(params, "services")?,
            reviews: required_bool(params, "reviews")?,
            jobs: required_bool(params, "jobs")?,
            bots: required_bool(params, "bots")?,
        },
    ))
}

fn config_get_params(params: &Value) -> Result<(SessionId, String), String> {
    let session_id = session_params(params)?;
    let section = required_str(params, "section")?;
    known_section(&section)?;
    Ok((session_id, section))
}

fn config_set_params(params: &Value) -> Result<(SessionId, String, Vec<AgentConfig>), String> {
    let session_id = session_params(params)?;
    let section = required_str(params, "section")?;
    known_section(&section)?;
    let list = params
        .get("agents")
        .and_then(Value::as_array)
        .ok_or_else(|| "missing agents".to_string())?;
    if list.is_empty() {
        return Err("the list needs at least one agent".to_string());
    }
    if list.len() > MAX_AGENTS {
        return Err("too many agents".to_string());
    }
    let mut agents = Vec::new();
    let mut seen = Vec::new();
    for item in list {
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| "missing name".to_string())?;
        if !valid_agent_name(name) {
            return Err("invalid agent name".to_string());
        }
        if seen.iter().any(|current: &String| current == name) {
            return Err("duplicate agent name".to_string());
        }
        seen.push(name.to_string());
        let words = item
            .get("argv")
            .and_then(Value::as_array)
            .ok_or_else(|| "missing argv".to_string())?;
        if words.is_empty() {
            return Err("agent argv is empty".to_string());
        }
        if words.len() > MAX_AGENT_ARGS {
            return Err("too many arguments".to_string());
        }
        let mut argv = Vec::new();
        for word in words {
            let word = word
                .as_str()
                .ok_or_else(|| "invalid argument".to_string())?;
            if !valid_agent_word(word) {
                return Err("invalid argument".to_string());
            }
            argv.push(word.to_string());
        }
        agents.push(AgentConfig {
            name: name.to_string(),
            argv,
            state: String::new(),
            error: String::new(),
        });
    }
    Ok((session_id, section, agents))
}

fn known_section(section: &str) -> Result<(), String> {
    if section == "agents" {
        Ok(())
    } else {
        Err("unknown section".to_string())
    }
}

fn path_params(params: &Value) -> Result<(SessionId, String, String), String> {
    let (session_id, folder) = folder_params(params)?;
    let query = params
        .get("query")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if query.len() > 200 || query.contains(['\0', '\n', '\r']) {
        return Err("invalid path query".to_string());
    }
    Ok((session_id, folder, query))
}

fn review_id_params(params: &Value) -> Result<(SessionId, String, String), String> {
    let (session_id, folder) = folder_params(params)?;
    let review_id = required_str(params, "id")?;
    if !valid_review_id(&review_id) {
        return Err("invalid review id".to_string());
    }
    Ok((session_id, folder, review_id))
}

fn valid_review_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
}

fn job_save_params(params: &Value) -> Result<(SessionId, JobSave), String> {
    let session_id = session_params(params)?;
    let name = required_str(params, "name")?;
    let when = required_str(params, "when")?;
    let catch_up = required_str(params, "catch_up")?;
    let overlap = required_str(params, "overlap")?;
    let rate = required_str(params, "rate")?;
    let prompt = required_str(params, "prompt")?;
    let project = required_str(params, "project")?;
    let agent = required_str(params, "agent")?;
    let worktree = match params.get("worktree") {
        None => false,
        Some(Value::Bool(flag)) => *flag,
        Some(_) => return Err("invalid worktree".to_string()),
    };
    let previous = params
        .get("previous")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if !valid_review_id(&name) || (!previous.is_empty() && !valid_review_id(&previous)) {
        return Err("invalid job id".to_string());
    }
    if !valid_job_target(&agent) {
        return Err("invalid job agent".to_string());
    }
    if when.len() > 64 || rate.len() > 16 || prompt.len() > 4_096 || project.len() > MAX_HOST_FOLDER
    {
        return Err("a job field is too long".to_string());
    }
    if project.contains(['\0', '\n', '\r']) || prompt.contains('\0') {
        return Err("invalid job field".to_string());
    }
    if !matches!(catch_up.as_str(), "skip" | "once" | "all") {
        return Err("catch_up is skip, once, or all".to_string());
    }
    if !matches!(overlap.as_str(), "skip" | "queue" | "parallel") {
        return Err("overlap is skip, queue, or parallel".to_string());
    }
    Ok((
        session_id,
        JobSave {
            name,
            when,
            catch_up,
            overlap,
            rate,
            prompt,
            project,
            agent,
            worktree,
            previous,
        },
    ))
}

fn job_id_params(params: &Value) -> Result<(SessionId, String), String> {
    let session_id = session_params(params)?;
    let job_id = required_str(params, "id")?;
    if !valid_review_id(&job_id) {
        return Err("invalid job id".to_string());
    }
    Ok((session_id, job_id))
}

fn bot_id_params(params: &Value) -> Result<(SessionId, BotId), String> {
    let session_id = session_params(params)?;
    let bot_id = BotId::new(required_str(params, "bot_id")?).map_err(|error| error.to_string())?;
    Ok((session_id, bot_id))
}

fn bot_save_params(params: &Value) -> Result<(SessionId, BotConfig), String> {
    let session_id = session_params(params)?;
    let raw = params
        .get("bot")
        .cloned()
        .ok_or_else(|| "missing bot".to_string())?;
    let mut bot: BotConfig = serde_json::from_value(raw).map_err(|error| error.to_string())?;
    if bot.name.trim().is_empty() || bot.name.len() > 128 || bot.name.contains(['\0', '\n', '\r']) {
        return Err("invalid bot name".to_string());
    }
    if bot.role_prompt.len() > 32_768 || bot.role_prompt.contains('\0') {
        return Err("invalid bot role prompt".to_string());
    }
    if bot.model.len() > 200 || bot.model.contains(['\0', '\n', '\r']) {
        return Err("invalid bot model".to_string());
    }
    if bot.thinking.len() > 16 || bot.thinking.contains(['\0', '\n', '\r']) {
        return Err("invalid bot thinking".to_string());
    }
    bot.profile_id = bot.profile_id.filter(|id| !id.is_empty());
    if let Some(profile_id) = &bot.profile_id
        && (profile_id.len() > 128 || profile_id.contains(['\0', '\n', '\r']))
    {
        return Err("invalid bot profile".to_string());
    }
    if bot.credential_aliases.len() > 32
        || bot.credential_aliases.iter().any(|alias| {
            alias.is_empty() || alias.len() > 128 || alias.contains(['\0', '\n', '\r'])
        })
    {
        return Err("invalid bot credential alias".to_string());
    }
    bot.project = bot.project.filter(|folder| !folder.is_empty());
    if let Some(project) = &bot.project
        && !valid_host_folder(project)
    {
        return Err("invalid bot project".to_string());
    }
    Ok((session_id, bot))
}

fn bot_wake_params(params: &Value) -> Result<(SessionId, BotId, Option<String>), String> {
    let (session_id, bot_id) = bot_id_params(params)?;
    let prompt = match params.get("prompt") {
        None | Some(Value::Null) => None,
        Some(value) => {
            let text = value
                .as_str()
                .ok_or_else(|| "invalid prompt".to_string())?
                .to_string();
            if text.len() > MAX_FRAME_BYTES || text.contains('\0') {
                return Err("invalid prompt".to_string());
            }
            if text.is_empty() { None } else { Some(text) }
        }
    };
    Ok((session_id, bot_id, prompt))
}

fn bot_live_view_params(params: &Value) -> Result<(SessionId, BotId, bool), String> {
    let (session_id, bot_id) = bot_id_params(params)?;
    let interactive = required_bool(params, "interactive")?;
    Ok((session_id, bot_id, interactive))
}

fn service_id_params(params: &Value) -> Result<(SessionId, String), String> {
    let session_id = session_params(params)?;
    let service_id = required_str(params, "service_id")?;
    if !valid_service_id(&service_id) {
        return Err("invalid service id".to_string());
    }
    Ok((session_id, service_id))
}

fn service_start_params(params: &Value) -> Result<(SessionId, String, String, String), String> {
    let session_id = session_params(params)?;
    let name = required_str(params, "name")?;
    let project = required_str(params, "project")?;
    let run = required_str(params, "run")?;
    if name.is_empty()
        || name.len() > 64
        || project.is_empty()
        || project.len() > 512
        || run.is_empty()
        || run.len() > 1024
        || name.contains(['\n', '\r', '\0'])
        || project.contains(['\n', '\r', '\0'])
        || run.contains(['\n', '\r', '\0'])
    {
        return Err("invalid service start".to_string());
    }
    Ok((session_id, name, project, run))
}

fn valid_service_id(id: &str) -> bool {
    let Some(name) = id.strip_prefix("local/") else {
        return false;
    };
    !name.is_empty()
        && name.len() <= 80
        && name.matches('~').count() <= 1
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '~')
}

fn decide_params(params: &Value) -> Result<(SessionId, RequestId, Decision), String> {
    let session_id = session_params(params)?;
    let request_id =
        RequestId::new(required_str(params, "request_id")?).map_err(|error| error.to_string())?;
    let decision = match required_str(params, "decision")?.as_str() {
        "allow" => Decision::Allow,
        "allow_always" => Decision::AllowAlways,
        "deny" => Decision::Deny,
        _ => return Err("decision must be allow, allow_always, or deny".to_string()),
    };
    Ok((session_id, request_id, decision))
}

fn answer_params(
    params: &Value,
) -> Result<(SessionId, RequestId, crate::message::QuestionAnswer), String> {
    let session_id = session_params(params)?;
    let request_id =
        RequestId::new(required_str(params, "request_id")?).map_err(|error| error.to_string())?;
    let cancel = params
        .get("cancel")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if cancel {
        return Ok((
            session_id,
            request_id,
            crate::message::QuestionAnswer::Cancel,
        ));
    }
    let text = required_str(params, "text")?;
    if !crate::message::valid_question_answer(&text) {
        return Err("invalid question answer".to_string());
    }
    Ok((
        session_id,
        request_id,
        crate::message::QuestionAnswer::Text(text),
    ))
}

fn reject_params(id: u64, message: String) -> ClientFrame {
    ClientFrame::Reject {
        id: Some(id),
        code: CODE_PARAMS,
        message,
    }
}

fn fs_path_params(params: &Value) -> Result<(SessionId, String, String), String> {
    let (session_id, folder) = folder_params(params)?;
    let path = params
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if !valid_workspace_path(&path) {
        return Err("invalid workspace path".to_string());
    }
    Ok((session_id, folder, path))
}

fn fs_write_params(
    params: &Value,
) -> Result<(SessionId, String, String, String, Option<String>), String> {
    let (session_id, folder, path) = fs_path_params(params)?;
    if path.is_empty() {
        return Err("invalid workspace path".to_string());
    }
    let text = required_str(params, "text")?;
    if text.len() > MAX_FS_BYTES || text.contains('\0') {
        return Err("the file is too large".to_string());
    }
    let expected_version = match params.get("expected_version") {
        None | Some(Value::Null) => None,
        Some(value) => {
            let version = value
                .as_str()
                .ok_or_else(|| "invalid file version".to_string())?
                .to_string();
            if version.is_empty() || version.len() > 64 || version.contains(['\0', '\n', '\r']) {
                return Err("invalid file version".to_string());
            }
            Some(version)
        }
    };
    Ok((session_id, folder, path, text, expected_version))
}

fn terminal_grid(params: &Value) -> Result<(u16, u16), String> {
    let cols = required_u16(params, "cols")?;
    let rows = required_u16(params, "rows")?;
    if !valid_terminal_grid(cols, rows) {
        return Err("invalid terminal size".to_string());
    }
    Ok((cols, rows))
}

fn terminal_open_params(params: &Value) -> Result<(SessionId, String, u16, u16), String> {
    let (session_id, folder) = folder_params(params)?;
    let (cols, rows) = terminal_grid(params)?;
    Ok((session_id, folder, cols, rows))
}

fn terminal_id_params(params: &Value) -> Result<(SessionId, String), String> {
    let session_id = session_params(params)?;
    let terminal_id = required_str(params, "terminal_id")?;
    if !valid_terminal_id(&terminal_id) {
        return Err("invalid terminal id".to_string());
    }
    Ok((session_id, terminal_id))
}

fn terminal_write_params(params: &Value) -> Result<(SessionId, String, Vec<u8>), String> {
    let (session_id, terminal_id) = terminal_id_params(params)?;
    let encoded = required_str(params, "data")?;
    let data = base64::Engine::decode(
        &base64::engine::general_purpose::STANDARD,
        encoded.as_bytes(),
    )
    .map_err(|_| "invalid terminal data".to_string())?;
    if data.len() > MAX_TERMINAL_WRITE {
        return Err("the terminal write is too large".to_string());
    }
    Ok((session_id, terminal_id, data))
}

fn terminal_resize_params(params: &Value) -> Result<(SessionId, String, u16, u16), String> {
    let (session_id, terminal_id) = terminal_id_params(params)?;
    let (cols, rows) = terminal_grid(params)?;
    Ok((session_id, terminal_id, cols, rows))
}

fn required_u16(params: &Value, key: &str) -> Result<u16, String> {
    let value = params
        .get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("missing {key}"))?;
    u16::try_from(value).map_err(|_| format!("invalid {key}"))
}

fn required_bool(params: &Value, key: &str) -> Result<bool, String> {
    params
        .get(key)
        .and_then(Value::as_bool)
        .ok_or_else(|| format!("missing {key}"))
}

fn git_repo_params(params: &Value) -> Result<(SessionId, String, String), String> {
    let (session_id, folder) = folder_params(params)?;
    let repo = params
        .get("repo")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if !valid_workspace_path(&repo) {
        return Err("invalid repo".to_string());
    }
    Ok((session_id, folder, repo))
}

fn git_paths_params(params: &Value) -> Result<(SessionId, String, String, Vec<String>), String> {
    let (session_id, folder, repo) = git_repo_params(params)?;
    let paths = match params.get("paths") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => {
            if items.len() > MAX_GIT_PATHS {
                return Err("too many paths".to_string());
            }
            let mut paths = Vec::new();
            for item in items {
                let path = item
                    .as_str()
                    .ok_or_else(|| "invalid path".to_string())?
                    .to_string();
                if path.is_empty() || !valid_workspace_path(&path) {
                    return Err("invalid path".to_string());
                }
                paths.push(path);
            }
            paths
        }
        Some(_) => return Err("invalid paths".to_string()),
    };
    Ok((session_id, folder, repo, paths))
}

fn git_diff_params(
    params: &Value,
) -> Result<(SessionId, String, String, String, bool, String), String> {
    let (session_id, folder, repo) = git_repo_params(params)?;
    let path = params
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if !path.is_empty() && !valid_workspace_path(&path) {
        return Err("invalid workspace path".to_string());
    }
    let sha = params
        .get("sha")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if !sha.is_empty() && !valid_git_sha(&sha) {
        return Err("invalid commit".to_string());
    }
    let staged = optional_bool(params, "staged")?;
    Ok((session_id, folder, repo, path, staged, sha))
}

fn git_commit_params(
    params: &Value,
) -> Result<(SessionId, String, String, String, bool, bool), String> {
    let (session_id, folder, repo) = git_repo_params(params)?;
    let message = required_str(params, "message")?;
    if message.len() > MAX_COMMIT_MESSAGE || !valid_commit_message(&message) {
        return Err("invalid commit message".to_string());
    }
    Ok((
        session_id,
        folder,
        repo,
        message,
        optional_bool(params, "amend")?,
        optional_bool(params, "stage_all")?,
    ))
}

fn git_checkout_params(
    params: &Value,
) -> Result<(SessionId, String, String, String, bool), String> {
    let (session_id, folder, repo) = git_repo_params(params)?;
    let name = required_str(params, "name")?;
    if !valid_git_ref(&name) {
        return Err("invalid branch".to_string());
    }
    Ok((
        session_id,
        folder,
        repo,
        name,
        optional_bool(params, "create")?,
    ))
}

fn git_graph_params(params: &Value) -> Result<(SessionId, String, String, String), String> {
    let (session_id, folder, repo) = git_repo_params(params)?;
    let filter = params
        .get("filter")
        .and_then(Value::as_str)
        .unwrap_or("auto")
        .to_string();
    if filter == "auto" || filter == "all" {
        return Ok((session_id, folder, repo, filter));
    }
    if let Some(name) = filter.strip_prefix("branch:")
        && valid_git_ref(name)
    {
        return Ok((session_id, folder, repo, filter));
    }
    Err("invalid graph filter".to_string())
}

fn optional_bool(params: &Value, key: &str) -> Result<bool, String> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(format!("invalid {key}")),
    }
}

fn required_str(params: &Value, key: &str) -> Result<String, String> {
    params
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| format!("missing {key}"))
}

pub fn decode_server_line(bytes: &[u8]) -> Result<ServerLine, ProtocolError> {
    let value: Value =
        serde_json::from_slice(bytes).map_err(|source| ProtocolError::Json(source.to_string()))?;
    if let Some(method) = value.get("method").and_then(Value::as_str) {
        if method == METHOD_EVENT {
            let notice: ServerNotice = serde_json::from_value(value["params"].clone())
                .map_err(|source| ProtocolError::Json(source.to_string()))?;
            return Ok(ServerLine::Event(notice));
        }
        return Err(ProtocolError::Message(
            "unexpected method from the daemon".to_string(),
        ));
    }
    let id = value
        .get("id")
        .and_then(Value::as_u64)
        .ok_or_else(|| ProtocolError::Message("the response has no numeric id".to_string()))?;
    if let Some(error) = value.get("error") {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("daemon error")
            .to_string();
        return Ok(ServerLine::Error { id, message });
    }
    Ok(ServerLine::Result {
        id,
        result: value.get("result").cloned().unwrap_or_else(|| json!({})),
    })
}

#[derive(Debug)]
pub enum ServerLine {
    Result { id: u64, result: Value },
    Error { id: u64, message: String },
    Event(ServerNotice),
}

pub fn cap(message: &str) -> String {
    const MAX: usize = 400;
    let mut out = String::new();
    for ch in message.chars().take(MAX) {
        out.push(ch);
    }
    if message.chars().nth(MAX).is_some() {
        out.push('…');
    }
    out
}

pub fn chmod_socket(path: &std::path::Path) -> Result<(), ProtocolError> {
    set_mode(path, 0o700)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::BotVmMode;
    use std::io::Cursor;

    #[test]
    fn oversized_frame_is_rejected() -> Result<(), ProtocolError> {
        let mut raw = vec![b'a'; MAX_FRAME_BYTES + 8];
        raw.push(b'\n');
        let error = match read_frame(&mut Cursor::new(raw)) {
            Ok(_) => {
                return Err(ProtocolError::Message(
                    "oversized frame was accepted".to_string(),
                ));
            }
            Err(error) => error,
        };
        if !matches!(error, ProtocolError::FrameTooLarge) {
            return Err(ProtocolError::Message(error.to_string()));
        }
        Ok(())
    }

    #[test]
    fn open_target_variants_and_folder_validation() -> Result<(), ProtocolError> {
        let frame = decode_client_frame(
            br#"{"jsonrpc":"2.0","id":3,"method":"session/open","params":{"session_id":"s1","target":{"kind":"agent"}}}"#,
        );
        match frame {
            ClientFrame::Open {
                id: 3,
                target:
                    OpenTarget::Agent {
                        agent: None,
                        thread_id: None,
                    },
                folder: None,
                ..
            } => {}
            other => {
                return Err(ProtocolError::Message(format!(
                    "open did not create an agent thread: {other:?}"
                )));
            }
        }
        let frame = decode_client_frame(
            br#"{"jsonrpc":"2.0","id":4,"method":"session/open","params":{"session_id":"s1","target":{"kind":"bot","bot_id":"qa-1","thread_id":"t-1"},"folder":"/tmp/proj"}}"#,
        );
        match frame {
            ClientFrame::Open {
                target: OpenTarget::Bot { bot_id, thread_id },
                folder: Some(folder),
                ..
            } if bot_id.as_str() == "qa-1"
                && thread_id.as_deref() == Some("t-1")
                && folder == "/tmp/proj" => {}
            other => {
                return Err(ProtocolError::Message(format!(
                    "open bot failed: {other:?}"
                )));
            }
        }
        let frame = decode_client_frame(
            br#"{"jsonrpc":"2.0","id":5,"method":"session/open","params":{"session_id":"s1","target":{"kind":"chief"},"folder":"proj"}}"#,
        );
        if !matches!(
            frame,
            ClientFrame::Reject {
                code: CODE_PARAMS,
                ..
            }
        ) {
            return Err(ProtocolError::Message(
                "a relative folder was accepted".to_string(),
            ));
        }
        Ok(())
    }

    #[test]
    fn bot_id_rejects_reserved_and_invalid_names() {
        for reserved in ["owner", "chief", "mine", "", "Bad", "a_b", "bot:qa"] {
            assert!(BotId::new(reserved).is_err(), "{reserved} was accepted");
            let json = format!(
                r#"{{"jsonrpc":"2.0","id":1,"method":"bot/delete","params":{{"session_id":"s1","bot_id":"{reserved}"}}}}"#
            );
            assert!(matches!(
                decode_client_frame(json.as_bytes()),
                ClientFrame::Reject {
                    id: Some(1),
                    code: CODE_PARAMS,
                    ..
                }
            ));
        }
        let long = "a".repeat(33);
        assert!(BotId::new(long).is_err());
        assert!(BotId::new("researcher-1").is_ok());
    }

    #[test]
    fn config_set_rejects_a_bad_agent_name() -> Result<(), ProtocolError> {
        let frame = decode_client_frame(
            br#"{"jsonrpc":"2.0","id":5,"method":"config/get","params":{"session_id":"s1","section":"agents"}}"#,
        );
        if !matches!(frame, ClientFrame::ConfigGet { section, .. } if section == "agents") {
            return Err(ProtocolError::Message(
                "config/get did not parse".to_string(),
            ));
        }
        let frame = decode_client_frame(
            br#"{"jsonrpc":"2.0","id":6,"method":"config/set","params":{"session_id":"s1","section":"agents","agents":[{"name":"Bad","argv":["harn","acp"]}]}}"#,
        );
        match frame {
            ClientFrame::Reject {
                id: Some(6),
                code,
                message,
            } if code == CODE_PARAMS && message == "invalid agent name" => Ok(()),
            _ => Err(ProtocolError::Message(
                "config/set accepted a bad name".to_string(),
            )),
        }
    }

    #[test]
    fn unknown_method_keeps_the_id() -> Result<(), ProtocolError> {
        let frame = decode_client_frame(br#"{"jsonrpc":"2.0","id":7,"method":"nope","params":{}}"#);
        match frame {
            ClientFrame::Reject {
                id: Some(7),
                code: CODE_METHOD,
                ..
            } => Ok(()),
            _ => Err(ProtocolError::Message("the id was dropped".to_string())),
        }
    }

    #[test]
    fn folder_and_workspace_path_boundaries_hold() -> Result<(), ProtocolError> {
        let missing_folder = decode_client_frame(
            br#"{"jsonrpc":"2.0","id":8,"method":"fs/read","params":{"session_id":"s1","path":"src/lib.rs"}}"#,
        );
        assert!(matches!(
            missing_folder,
            ClientFrame::Reject {
                id: Some(8),
                code: CODE_PARAMS,
                ..
            }
        ));
        let traversal_folder = decode_client_frame(
            br#"{"jsonrpc":"2.0","id":8,"method":"fs/read","params":{"session_id":"s1","folder":"/tmp/../etc","path":"passwd"}}"#,
        );
        assert!(matches!(
            traversal_folder,
            ClientFrame::Reject {
                id: Some(8),
                code: CODE_PARAMS,
                ..
            }
        ));
        let traversal_path = decode_client_frame(
            br#"{"jsonrpc":"2.0","id":8,"method":"fs/read","params":{"session_id":"s1","folder":"/tmp/proj","path":"../secret"}}"#,
        );
        assert!(matches!(
            traversal_path,
            ClientFrame::Reject {
                id: Some(8),
                code: CODE_PARAMS,
                ..
            }
        ));
        let valid_read = decode_client_frame(
            br#"{"jsonrpc":"2.0","id":8,"method":"fs/read","params":{"session_id":"s1","folder":"/tmp/proj","path":"src/lib.rs"}}"#,
        );
        if !matches!(
            valid_read,
            ClientFrame::FsRead {
                folder,
                path,
                ..
            } if folder == "/tmp/proj" && path == "src/lib.rs"
        ) {
            return Err(ProtocolError::Message("valid fs/read failed".to_string()));
        }
        let terminal = decode_client_frame(
            br#"{"jsonrpc":"2.0","id":9,"method":"terminal/open","params":{"session_id":"s1","folder":"/tmp/proj","cols":80,"rows":24}}"#,
        );
        if !matches!(terminal, ClientFrame::TerminalOpen { folder, cols: 80, rows: 24, .. } if folder == "/tmp/proj")
        {
            return Err(ProtocolError::Message("terminal/open failed".to_string()));
        }
        let write = decode_client_frame(
            br#"{"jsonrpc":"2.0","id":10,"method":"terminal/write","params":{"session_id":"s1","terminal_id":"t1","data":"aGk="}}"#,
        );
        if !matches!(write, ClientFrame::TerminalWrite { data, .. } if data == b"hi") {
            return Err(ProtocolError::Message("terminal/write failed".to_string()));
        }
        Ok(())
    }

    #[test]
    fn cancel_decide_job_and_bot_frames_decode() -> Result<(), ProtocolError> {
        let cancel = decode_client_frame(
            br#"{"jsonrpc":"2.0","id":11,"method":"session/cancel","params":{"session_id":"s1","target":{"kind":"chief","thread_id":"main"}}}"#,
        );
        assert!(matches!(
            cancel,
            ClientFrame::Cancel {
                target: TurnSource::Chief { thread_id },
                ..
            } if thread_id == "main"
        ));

        let decide = decode_client_frame(
            br#"{"jsonrpc":"2.0","id":12,"method":"session/decide","params":{"session_id":"s1","request_id":"r1","decision":"allow_always"}}"#,
        );
        assert!(matches!(
            decide,
            ClientFrame::Decide {
                decision: Decision::AllowAlways,
                ..
            }
        ));

        let approvals = decode_client_frame(
            br#"{"jsonrpc":"2.0","id":13,"method":"approval/list","params":{"session_id":"s1"}}"#,
        );
        assert!(matches!(
            approvals,
            ClientFrame::ApprovalList { id: 13, .. }
        ));

        let answer = decode_client_frame(
            br#"{"jsonrpc":"2.0","id":14,"method":"session/answer","params":{"session_id":"s1","request_id":"q1","text":"blue"}}"#,
        );
        assert!(matches!(
            answer,
            ClientFrame::Answer {
                answer: crate::message::QuestionAnswer::Text(text),
                ..
            } if text == "blue"
        ));

        let cancel = decode_client_frame(
            br#"{"jsonrpc":"2.0","id":15,"method":"session/answer","params":{"session_id":"s1","request_id":"q1","cancel":true}}"#,
        );
        assert!(matches!(
            cancel,
            ClientFrame::Answer {
                answer: crate::message::QuestionAnswer::Cancel,
                ..
            }
        ));

        let questions = decode_client_frame(
            br#"{"jsonrpc":"2.0","id":16,"method":"question/list","params":{"session_id":"s1"}}"#,
        );
        assert!(matches!(
            questions,
            ClientFrame::QuestionList { id: 16, .. }
        ));

        let save_job = decode_client_frame(
            br#"{"jsonrpc":"2.0","id":14,"method":"job/save","params":{"session_id":"s1","name":"triage","when":"daily 08:00","catch_up":"once","overlap":"skip","rate":"15m","prompt":"Triage","project":"/tmp/proj","agent":"bot:researcher","worktree":true}}"#,
        );
        assert!(matches!(
            save_job,
            ClientFrame::JobSave { draft, .. } if draft.agent == "bot:researcher" && draft.worktree
        ));

        let bad_job = decode_client_frame(
            br#"{"jsonrpc":"2.0","id":15,"method":"job/save","params":{"session_id":"s1","name":"triage","when":"daily 08:00","catch_up":"once","overlap":"skip","rate":"15m","prompt":"Triage","project":"/tmp/proj","agent":"bot:owner","worktree":false}}"#,
        );
        assert!(matches!(
            bad_job,
            ClientFrame::Reject {
                code: CODE_PARAMS,
                ..
            }
        ));

        let bot_save = decode_client_frame(
            br#"{"jsonrpc":"2.0","id":16,"method":"bot/save","params":{"session_id":"s1","bot":{"id":"qa-bot","name":"QA Bot","role_prompt":"Test web flows.","vm_mode":"hybrid","model":"gpt-5","thinking":"medium","profile_id":"prof-1","credential_aliases":["github"],"project":"/tmp/proj"}}}"#,
        );
        match bot_save {
            ClientFrame::BotSave { bot, .. }
                if bot.id.as_str() == "qa-bot" && bot.vm_mode == BotVmMode::Hybrid => {}
            other => {
                return Err(ProtocolError::Message(format!(
                    "bot/save failed: {other:?}"
                )));
            }
        }
        Ok(())
    }

    #[test]
    fn git_frames_reject_a_bad_ref_and_accept_a_status_call() -> Result<(), ProtocolError> {
        let status = decode_client_frame(
            br#"{"jsonrpc":"2.0","id":21,"method":"git/status","params":{"session_id":"s1","folder":"/tmp/proj","repo":"projects/mancer"}}"#,
        );
        match status {
            ClientFrame::GitStatus {
                id: 21,
                repo,
                folder,
                ..
            } if repo == "projects/mancer" && folder == "/tmp/proj" => {}
            other => {
                return Err(ProtocolError::Message(format!(
                    "git/status failed: {other:?}"
                )));
            }
        }
        let escape = decode_client_frame(
            br#"{"jsonrpc":"2.0","id":22,"method":"git/status","params":{"session_id":"s1","folder":"/tmp/proj","repo":"../other"}}"#,
        );
        if !matches!(
            escape,
            ClientFrame::Reject {
                code: CODE_PARAMS,
                ..
            }
        ) {
            return Err(ProtocolError::Message(
                "a parent repo path was accepted".to_string(),
            ));
        }
        let checkout = decode_client_frame(
            br#"{"jsonrpc":"2.0","id":23,"method":"git/checkout","params":{"session_id":"s1","folder":"/tmp/proj","repo":"","name":"-rf","create":true}}"#,
        );
        if !matches!(
            checkout,
            ClientFrame::Reject {
                code: CODE_PARAMS,
                ..
            }
        ) {
            return Err(ProtocolError::Message(
                "a flag branch name was accepted".to_string(),
            ));
        }
        let graph = decode_client_frame(
            br#"{"jsonrpc":"2.0","id":24,"method":"git/graph","params":{"session_id":"s1","folder":"/tmp/proj","filter":"branch:main"}}"#,
        );
        match graph {
            ClientFrame::GitGraph { filter, repo, .. }
                if filter == "branch:main" && repo.is_empty() => {}
            other => {
                return Err(ProtocolError::Message(format!(
                    "git/graph failed: {other:?}"
                )));
            }
        }
        Ok(())
    }

    #[test]
    fn prompt_frame_decodes_and_validates_resume_user() -> Result<(), ProtocolError> {
        let normal = decode_client_frame(
            br#"{"jsonrpc":"2.0","id":30,"method":"session/prompt","params":{"session_id":"s1","target":{"kind":"chief","thread_id":"main"},"text":"hi"}}"#,
        );
        assert!(matches!(
            normal,
            ClientFrame::Prompt {
                id: 30,
                resume_user: None,
                ..
            }
        ));

        let retried = decode_client_frame(
            br#"{"jsonrpc":"2.0","id":31,"method":"session/prompt","params":{"session_id":"s1","target":{"kind":"chief","thread_id":"main"},"text":"hi","resume_user":0}}"#,
        );
        assert!(matches!(
            retried,
            ClientFrame::Prompt {
                id: 31,
                resume_user: Some(0),
                ..
            }
        ));

        let bad = decode_client_frame(
            br#"{"jsonrpc":"2.0","id":32,"method":"session/prompt","params":{"session_id":"s1","target":{"kind":"chief","thread_id":"main"},"text":"hi","resume_user":-1}}"#,
        );
        assert!(matches!(
            bad,
            ClientFrame::Reject {
                id: Some(32),
                code: CODE_PARAMS,
                ..
            }
        ));
        Ok(())
    }
}
