use std::io::{BufRead, Write};
use std::path::Path;

use serde::Serialize;
use serde_json::{Value, json};

use crate::error::{CODE_INVALID, CODE_METHOD, CODE_PARAMS, CODE_PARSE, ProtocolError};
use crate::message::{
    AgentConfig, Decision, JobSave, MAX_AGENT_ARGS, MAX_AGENTS, MAX_FS_BYTES, MAX_TERMINAL_WRITE,
    METHOD_CONFIG_GET, METHOD_CONFIG_SET, METHOD_DECIDE, METHOD_DELETE, METHOD_EVENT,
    METHOD_FS_LIST, METHOD_FS_READ, METHOD_FS_WRITE, METHOD_JOB_LIST, METHOD_JOB_PAUSE,
    METHOD_JOB_REMOVE, METHOD_JOB_RESUME, METHOD_JOB_RUN, METHOD_JOB_SAVE, METHOD_MODEL,
    METHOD_MODELS, METHOD_OPEN, METHOD_PATHS, METHOD_PROMPT, METHOD_REVIEW_ACCEPT,
    METHOD_REVIEW_DIFF, METHOD_REVIEW_LIST, METHOD_REVIEW_TOSS, METHOD_SERVICE_LIST,
    METHOD_SERVICE_LOGS, METHOD_SERVICE_PERSIST, METHOD_SERVICE_RESTART, METHOD_SERVICE_START,
    METHOD_SERVICE_STOP, METHOD_START, METHOD_TERMINAL_CLOSE, METHOD_TERMINAL_OPEN,
    METHOD_TERMINAL_RESIZE, METHOD_TERMINAL_WRITE, METHOD_THINKING, METHOD_THREADS, RequestId,
    ServerNotice, SessionId, valid_agent_name, valid_agent_word, valid_terminal_grid,
    valid_terminal_id, valid_workspace_path,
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
        text: String,
    },
    Decide {
        id: u64,
        session_id: SessionId,
        request_id: RequestId,
        decision: Decision,
    },
    Threads {
        id: u64,
        session_id: SessionId,
    },
    Open {
        id: u64,
        session_id: SessionId,
        agent: Option<String>,
        thread_id: Option<String>,
        folder: Option<String>,
    },
    Models {
        id: u64,
        session_id: SessionId,
    },
    Model {
        id: u64,
        session_id: SessionId,
        model: String,
    },
    Thinking {
        id: u64,
        session_id: SessionId,
        level: String,
    },
    Paths {
        id: u64,
        session_id: SessionId,
        query: String,
    },
    Delete {
        id: u64,
        session_id: SessionId,
        agent: Option<String>,
        thread_id: String,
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
    },
    ReviewDiff {
        id: u64,
        session_id: SessionId,
        review_id: String,
    },
    ReviewAccept {
        id: u64,
        session_id: SessionId,
        review_id: String,
    },
    ReviewToss {
        id: u64,
        session_id: SessionId,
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
    FsList {
        id: u64,
        session_id: SessionId,
        path: String,
    },
    FsRead {
        id: u64,
        session_id: SessionId,
        path: String,
    },
    FsWrite {
        id: u64,
        session_id: SessionId,
        path: String,
        text: String,
        expected_version: Option<String>,
    },
    TerminalOpen {
        id: u64,
        session_id: SessionId,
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
            Ok((session_id, text)) => ClientFrame::Prompt {
                id,
                session_id,
                text,
            },
            Err(message) => ClientFrame::Reject {
                id: Some(id),
                code: CODE_PARAMS,
                message,
            },
        },
        METHOD_DECIDE => match decide_params(&params) {
            Ok((session_id, request_id, decision)) => ClientFrame::Decide {
                id,
                session_id,
                request_id,
                decision,
            },
            Err(message) => ClientFrame::Reject {
                id: Some(id),
                code: CODE_PARAMS,
                message,
            },
        },
        METHOD_THREADS => match session_params(&params) {
            Ok(session_id) => ClientFrame::Threads { id, session_id },
            Err(message) => ClientFrame::Reject {
                id: Some(id),
                code: CODE_PARAMS,
                message,
            },
        },
        METHOD_OPEN => match open_params(&params) {
            Ok(open) => ClientFrame::Open {
                id,
                session_id: open.session_id,
                agent: open.agent,
                thread_id: open.thread_id,
                folder: open.folder,
            },
            Err(message) => ClientFrame::Reject {
                id: Some(id),
                code: CODE_PARAMS,
                message,
            },
        },
        METHOD_MODELS => match session_params(&params) {
            Ok(session_id) => ClientFrame::Models { id, session_id },
            Err(message) => ClientFrame::Reject {
                id: Some(id),
                code: CODE_PARAMS,
                message,
            },
        },
        METHOD_MODEL => match model_params(&params) {
            Ok((session_id, model)) => ClientFrame::Model {
                id,
                session_id,
                model,
            },
            Err(message) => ClientFrame::Reject {
                id: Some(id),
                code: CODE_PARAMS,
                message,
            },
        },
        METHOD_THINKING => match thinking_params(&params) {
            Ok((session_id, level)) => ClientFrame::Thinking {
                id,
                session_id,
                level,
            },
            Err(message) => ClientFrame::Reject {
                id: Some(id),
                code: CODE_PARAMS,
                message,
            },
        },
        METHOD_DELETE => match delete_params(&params) {
            Ok((session_id, agent, thread_id)) => ClientFrame::Delete {
                id,
                session_id,
                agent,
                thread_id,
            },
            Err(message) => ClientFrame::Reject {
                id: Some(id),
                code: CODE_PARAMS,
                message,
            },
        },
        METHOD_PATHS => match path_params(&params) {
            Ok((session_id, query)) => ClientFrame::Paths {
                id,
                session_id,
                query,
            },
            Err(message) => ClientFrame::Reject {
                id: Some(id),
                code: CODE_PARAMS,
                message,
            },
        },
        METHOD_SERVICE_LIST => match session_params(&params) {
            Ok(session_id) => ClientFrame::ServiceList { id, session_id },
            Err(message) => ClientFrame::Reject {
                id: Some(id),
                code: CODE_PARAMS,
                message,
            },
        },
        METHOD_SERVICE_LOGS => match service_id_params(&params) {
            Ok((session_id, service_id)) => ClientFrame::ServiceLogs {
                id,
                session_id,
                service_id,
            },
            Err(message) => ClientFrame::Reject {
                id: Some(id),
                code: CODE_PARAMS,
                message,
            },
        },
        METHOD_SERVICE_START => match service_start_params(&params) {
            Ok((session_id, name, project, run)) => ClientFrame::ServiceStart {
                id,
                session_id,
                name,
                project,
                run,
            },
            Err(message) => ClientFrame::Reject {
                id: Some(id),
                code: CODE_PARAMS,
                message,
            },
        },
        METHOD_SERVICE_STOP => match service_id_params(&params) {
            Ok((session_id, service_id)) => ClientFrame::ServiceStop {
                id,
                session_id,
                service_id,
            },
            Err(message) => ClientFrame::Reject {
                id: Some(id),
                code: CODE_PARAMS,
                message,
            },
        },
        METHOD_SERVICE_RESTART => match service_id_params(&params) {
            Ok((session_id, service_id)) => ClientFrame::ServiceRestart {
                id,
                session_id,
                service_id,
            },
            Err(message) => ClientFrame::Reject {
                id: Some(id),
                code: CODE_PARAMS,
                message,
            },
        },
        METHOD_REVIEW_LIST => match session_params(&params) {
            Ok(session_id) => ClientFrame::ReviewList { id, session_id },
            Err(message) => ClientFrame::Reject {
                id: Some(id),
                code: CODE_PARAMS,
                message,
            },
        },
        METHOD_REVIEW_DIFF => match review_id_params(&params) {
            Ok((session_id, review_id)) => ClientFrame::ReviewDiff {
                id,
                session_id,
                review_id,
            },
            Err(message) => ClientFrame::Reject {
                id: Some(id),
                code: CODE_PARAMS,
                message,
            },
        },
        METHOD_REVIEW_ACCEPT => match review_id_params(&params) {
            Ok((session_id, review_id)) => ClientFrame::ReviewAccept {
                id,
                session_id,
                review_id,
            },
            Err(message) => ClientFrame::Reject {
                id: Some(id),
                code: CODE_PARAMS,
                message,
            },
        },
        METHOD_JOB_LIST => match session_params(&params) {
            Ok(session_id) => ClientFrame::JobList { id, session_id },
            Err(message) => ClientFrame::Reject {
                id: Some(id),
                code: CODE_PARAMS,
                message,
            },
        },
        METHOD_JOB_RUN => match job_id_params(&params) {
            Ok((session_id, job_id)) => ClientFrame::JobRun {
                id,
                session_id,
                job_id,
            },
            Err(message) => ClientFrame::Reject {
                id: Some(id),
                code: CODE_PARAMS,
                message,
            },
        },
        METHOD_JOB_PAUSE => match job_id_params(&params) {
            Ok((session_id, job_id)) => ClientFrame::JobPause {
                id,
                session_id,
                job_id,
            },
            Err(message) => ClientFrame::Reject {
                id: Some(id),
                code: CODE_PARAMS,
                message,
            },
        },
        METHOD_JOB_RESUME => match job_id_params(&params) {
            Ok((session_id, job_id)) => ClientFrame::JobResume {
                id,
                session_id,
                job_id,
            },
            Err(message) => ClientFrame::Reject {
                id: Some(id),
                code: CODE_PARAMS,
                message,
            },
        },
        METHOD_JOB_SAVE => match job_save_params(&params) {
            Ok((session_id, draft)) => ClientFrame::JobSave {
                id,
                session_id,
                draft,
            },
            Err(message) => ClientFrame::Reject {
                id: Some(id),
                code: CODE_PARAMS,
                message,
            },
        },
        METHOD_JOB_REMOVE => match job_id_params(&params) {
            Ok((session_id, job_id)) => ClientFrame::JobRemove {
                id,
                session_id,
                job_id,
            },
            Err(message) => ClientFrame::Reject {
                id: Some(id),
                code: CODE_PARAMS,
                message,
            },
        },
        METHOD_REVIEW_TOSS => match review_id_params(&params) {
            Ok((session_id, review_id)) => ClientFrame::ReviewToss {
                id,
                session_id,
                review_id,
            },
            Err(message) => ClientFrame::Reject {
                id: Some(id),
                code: CODE_PARAMS,
                message,
            },
        },
        METHOD_SERVICE_PERSIST => match service_id_params(&params) {
            Ok((session_id, service_id)) => ClientFrame::ServicePersist {
                id,
                session_id,
                service_id,
            },
            Err(message) => ClientFrame::Reject {
                id: Some(id),
                code: CODE_PARAMS,
                message,
            },
        },
        METHOD_CONFIG_GET => match config_get_params(&params) {
            Ok((session_id, section)) => ClientFrame::ConfigGet {
                id,
                session_id,
                section,
            },
            Err(message) => ClientFrame::Reject {
                id: Some(id),
                code: CODE_PARAMS,
                message,
            },
        },
        METHOD_CONFIG_SET => match config_set_params(&params) {
            Ok((session_id, section, agents)) => ClientFrame::ConfigSet {
                id,
                session_id,
                section,
                agents,
            },
            Err(message) => ClientFrame::Reject {
                id: Some(id),
                code: CODE_PARAMS,
                message,
            },
        },
        METHOD_FS_LIST => match fs_path_params(&params) {
            Ok((session_id, path)) => ClientFrame::FsList {
                id,
                session_id,
                path,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_FS_READ => match fs_path_params(&params) {
            Ok((session_id, path)) => ClientFrame::FsRead {
                id,
                session_id,
                path,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_FS_WRITE => match fs_write_params(&params) {
            Ok((session_id, path, text, expected_version)) => ClientFrame::FsWrite {
                id,
                session_id,
                path,
                text,
                expected_version,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_TERMINAL_OPEN => match terminal_open_params(&params) {
            Ok((session_id, cols, rows)) => ClientFrame::TerminalOpen {
                id,
                session_id,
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
        _ => ClientFrame::Reject {
            id: Some(id),
            code: CODE_METHOD,
            message: "unknown method".to_string(),
        },
    }
}

fn prompt_params(params: &Value) -> Result<(SessionId, String), String> {
    let session_id =
        SessionId::new(required_str(params, "session_id")?).map_err(|error| error.to_string())?;
    let text = required_str(params, "text")?;
    if text.len() > MAX_FRAME_BYTES {
        return Err("the prompt is too large".to_string());
    }
    Ok((session_id, text))
}

fn session_params(params: &Value) -> Result<SessionId, String> {
    SessionId::new(required_str(params, "session_id")?).map_err(|error| error.to_string())
}

struct OpenParams {
    session_id: SessionId,
    agent: Option<String>,
    thread_id: Option<String>,
    folder: Option<String>,
}

fn open_params(params: &Value) -> Result<OpenParams, String> {
    let session_id = session_params(params)?;
    let agent = optional_agent(params)?;
    let thread_id = params
        .get("thread_id")
        .and_then(Value::as_str)
        .map(str::to_string)
        .filter(|id| !id.is_empty());
    if let Some(id) = &thread_id
        && (id.len() > 128 || id.contains(['\n', '\r']))
    {
        return Err("invalid thread id".to_string());
    }
    let folder = optional_folder(params)?;
    Ok(OpenParams {
        session_id,
        agent,
        thread_id,
        folder,
    })
}

fn optional_folder(params: &Value) -> Result<Option<String>, String> {
    let Some(folder) = params.get("folder").and_then(Value::as_str) else {
        return Ok(None);
    };
    let folder = folder.trim();
    if folder.is_empty() {
        return Ok(None);
    }
    if folder.len() > 4096
        || folder.contains(['\0', '\n', '\r'])
        || !Path::new(folder).is_absolute()
    {
        return Err("invalid folder".to_string());
    }
    Ok(Some(folder.to_string()))
}

fn model_params(params: &Value) -> Result<(SessionId, String), String> {
    let session_id = session_params(params)?;
    let model = required_str(params, "model")?;
    if model.is_empty() || model.len() > 200 || model.contains(['\n', '\r']) {
        return Err("invalid model".to_string());
    }
    Ok((session_id, model))
}

fn thinking_params(params: &Value) -> Result<(SessionId, String), String> {
    let session_id = session_params(params)?;
    let level = required_str(params, "level")?;
    if level.is_empty() || level.len() > 16 || level.contains(['\n', '\r']) {
        return Err("invalid thinking level".to_string());
    }
    Ok((session_id, level))
}

fn delete_params(params: &Value) -> Result<(SessionId, Option<String>, String), String> {
    let session_id = session_params(params)?;
    let agent = optional_agent(params)?;
    let thread_id = required_str(params, "thread_id")?;
    if thread_id.is_empty() || thread_id.len() > 128 || thread_id.contains(['\n', '\r']) {
        return Err("invalid thread id".to_string());
    }
    Ok((session_id, agent, thread_id))
}

fn optional_agent(params: &Value) -> Result<Option<String>, String> {
    let Some(value) = params.get("agent") else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    let agent = value.as_str().ok_or_else(|| "invalid agent".to_string())?;
    if agent.is_empty() {
        return Ok(None);
    }
    if !valid_agent_name(agent) {
        return Err("invalid agent".to_string());
    }
    Ok(Some(agent.to_string()))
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

fn path_params(params: &Value) -> Result<(SessionId, String), String> {
    let session_id = session_params(params)?;
    let query = params
        .get("query")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if query.len() > 200 || query.contains(['\n', '\r']) {
        return Err("invalid path query".to_string());
    }
    Ok((session_id, query))
}

fn review_id_params(params: &Value) -> Result<(SessionId, String), String> {
    let session_id = session_params(params)?;
    let review_id = required_str(params, "id")?;
    if !valid_review_id(&review_id) {
        return Err("invalid review id".to_string());
    }
    Ok((session_id, review_id))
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
    let previous = params
        .get("previous")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if !valid_review_id(&name) || (!previous.is_empty() && !valid_review_id(&previous)) {
        return Err("invalid job id".to_string());
    }
    if when.len() > 64 || rate.len() > 16 || prompt.len() > 4_096 || project.len() > 256 {
        return Err("a job field is too long".to_string());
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
    let session_id =
        SessionId::new(required_str(params, "session_id")?).map_err(|error| error.to_string())?;
    let request_id =
        RequestId::new(required_str(params, "request_id")?).map_err(|error| error.to_string())?;
    let decision = match required_str(params, "decision")?.as_str() {
        "allow" => Decision::Allow,
        "deny" => Decision::Deny,
        _ => return Err("decision must be allow or deny".to_string()),
    };
    Ok((session_id, request_id, decision))
}

fn reject_params(id: u64, message: String) -> ClientFrame {
    ClientFrame::Reject {
        id: Some(id),
        code: CODE_PARAMS,
        message,
    }
}

fn fs_path_params(params: &Value) -> Result<(SessionId, String), String> {
    let session_id = session_params(params)?;
    let path = params
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if !valid_workspace_path(&path) {
        return Err("invalid workspace path".to_string());
    }
    Ok((session_id, path))
}

fn fs_write_params(params: &Value) -> Result<(SessionId, String, String, Option<String>), String> {
    let (session_id, path) = fs_path_params(params)?;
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
    Ok((session_id, path, text, expected_version))
}

fn terminal_grid(params: &Value) -> Result<(u16, u16), String> {
    let cols = required_u16(params, "cols")?;
    let rows = required_u16(params, "rows")?;
    if !valid_terminal_grid(cols, rows) {
        return Err("invalid terminal size".to_string());
    }
    Ok((cols, rows))
}

fn terminal_open_params(params: &Value) -> Result<(SessionId, u16, u16), String> {
    let session_id = session_params(params)?;
    let (cols, rows) = terminal_grid(params)?;
    Ok((session_id, cols, rows))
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
    fn an_open_without_an_id_creates_a_thread() -> Result<(), ProtocolError> {
        let frame = decode_client_frame(
            br#"{"jsonrpc":"2.0","id":3,"method":"session/open","params":{"session_id":"s1"}}"#,
        );
        match frame {
            ClientFrame::Open {
                id: 3,
                thread_id: None,
                ..
            } => Ok(()),
            _ => Err(ProtocolError::Message(
                "open did not create a thread".to_string(),
            )),
        }
    }

    #[test]
    fn an_open_keeps_an_absolute_folder() -> Result<(), ProtocolError> {
        let frame = decode_client_frame(
            br#"{"jsonrpc":"2.0","id":9,"method":"session/open","params":{"session_id":"s1","folder":"/tmp/proj"}}"#,
        );
        match frame {
            ClientFrame::Open {
                folder: Some(folder),
                ..
            } if folder == "/tmp/proj" => {}
            _ => {
                return Err(ProtocolError::Message(
                    "open dropped the folder".to_string(),
                ));
            }
        }
        let frame = decode_client_frame(
            br#"{"jsonrpc":"2.0","id":10,"method":"session/open","params":{"session_id":"s1","folder":"proj"}}"#,
        );
        match frame {
            ClientFrame::Reject { .. } => Ok(()),
            _ => Err(ProtocolError::Message(
                "a relative folder was accepted".to_string(),
            )),
        }
    }

    #[test]
    fn open_keeps_the_agent_and_set_rejects_a_bad_name() -> Result<(), ProtocolError> {
        let frame = decode_client_frame(
            br#"{"jsonrpc":"2.0","id":4,"method":"session/open","params":{"session_id":"s1","agent":"claude-code"}}"#,
        );
        match frame {
            ClientFrame::Open {
                agent: Some(agent),
                thread_id: None,
                ..
            } if agent == "claude-code" => {}
            _ => {
                return Err(ProtocolError::Message("open dropped the agent".to_string()));
            }
        }
        let frame = decode_client_frame(
            br#"{"jsonrpc":"2.0","id":5,"method":"config/get","params":{"session_id":"s1","section":"agents"}}"#,
        );
        match frame {
            ClientFrame::ConfigGet { section, .. } if section == "agents" => {}
            _ => {
                return Err(ProtocolError::Message(
                    "config/get did not parse".to_string(),
                ));
            }
        }
        let frame = decode_client_frame(
            br#"{"jsonrpc":"2.0","id":6,"method":"config/set","params":{"session_id":"s1","section":"agents","agents":[{"name":"Bad","argv":["harn","acp"]}]}}"#,
        );
        match frame {
            ClientFrame::Reject {
                id: Some(6),
                code,
                message,
            } => {
                if code != CODE_PARAMS || message != "invalid agent name" {
                    return Err(ProtocolError::Message(message));
                }
                Ok(())
            }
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
                id: Some(7), code, ..
            } => {
                if code != CODE_METHOD {
                    return Err(ProtocolError::Message(format!("code {code}")));
                }
                Ok(())
            }
            _ => Err(ProtocolError::Message("the id was dropped".to_string())),
        }
    }

    #[test]
    fn a_workspace_path_cannot_leave_the_folder() -> Result<(), ProtocolError> {
        let frame = decode_client_frame(
            br#"{"jsonrpc":"2.0","id":8,"method":"fs/read","params":{"session_id":"s1","path":"../secret"}}"#,
        );
        match frame {
            ClientFrame::Reject {
                id: Some(8), code, ..
            } if code == CODE_PARAMS => {}
            _ => {
                return Err(ProtocolError::Message(
                    "a parent path was accepted".to_string(),
                ));
            }
        }
        let frame = decode_client_frame(
            br#"{"jsonrpc":"2.0","id":9,"method":"terminal/write","params":{"session_id":"s1","terminal_id":"t1","data":"aGk="}}"#,
        );
        match frame {
            ClientFrame::TerminalWrite { data, .. } if data == b"hi" => Ok(()),
            _ => Err(ProtocolError::Message(
                "terminal write did not decode".to_string(),
            )),
        }
    }
}
