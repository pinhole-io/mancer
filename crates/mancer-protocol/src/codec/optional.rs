use super::*;

pub(super) fn optional_u64(params: &Value, key: &str) -> Result<u64, String> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(0),
        Some(Value::Number(number)) => number.as_u64().ok_or_else(|| format!("invalid {key}")),
        _ => Err(format!("invalid {key}")),
    }
}

pub(super) fn thread_log_params(
    params: &Value,
) -> Result<(SessionId, TurnSource, u64, u32), String> {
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

pub(super) fn thread_rewind_params(params: &Value) -> Result<(SessionId, TurnSource, u64), String> {
    let (session_id, target) = target_params(params)?;
    let seq = params
        .get("seq")
        .and_then(Value::as_u64)
        .ok_or_else(|| "missing seq".to_string())?;
    Ok((session_id, target, seq))
}

pub(super) fn thread_comment_params(
    params: &Value,
) -> Result<(SessionId, TurnSource, u64, String), String> {
    let (session_id, target) = target_params(params)?;
    let parent = optional_u64(params, "parent")?;
    let text = required_str(params, "text")?;
    if text.chars().count() > MAX_LOG_TEXT || text.contains('\0') || text.trim().is_empty() {
        return Err("the comment is empty or too large".to_string());
    }
    Ok((session_id, target, parent, text))
}

pub(super) fn prompt_params(
    params: &Value,
) -> Result<(SessionId, TurnSource, String, Option<u32>), String> {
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

pub(super) fn open_params(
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

pub(super) fn optional_workspace(params: &Value) -> Result<Option<WorkspacePlan>, String> {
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

pub(super) fn normalize_open_target(target: OpenTarget) -> Result<OpenTarget, String> {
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

pub(super) fn clean_optional_thread(thread_id: Option<String>) -> Result<Option<String>, String> {
    let thread_id = thread_id.filter(|id| !id.is_empty());
    if let Some(id) = &thread_id
        && !valid_thread_id(id)
    {
        return Err("invalid thread id".to_string());
    }
    Ok(thread_id)
}

pub(super) fn optional_folder(params: &Value) -> Result<Option<String>, String> {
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

pub(super) fn required_folder(params: &Value) -> Result<String, String> {
    let folder = required_str(params, "folder")?;
    if !valid_host_folder(&folder) {
        return Err("invalid folder".to_string());
    }
    Ok(folder)
}

pub(super) fn folder_params(params: &Value) -> Result<(SessionId, String), String> {
    let session_id = session_params(params)?;
    let folder = required_folder(params)?;
    Ok((session_id, folder))
}

pub(super) fn model_params(params: &Value) -> Result<(SessionId, TurnSource, String), String> {
    let (session_id, target) = target_params(params)?;
    let model = required_str(params, "model")?;
    if model.is_empty() || model.len() > 200 || model.contains(['\0', '\n', '\r']) {
        return Err("invalid model".to_string());
    }
    Ok((session_id, target, model))
}

pub(super) fn thinking_params(params: &Value) -> Result<(SessionId, TurnSource, String), String> {
    let (session_id, target) = target_params(params)?;
    let level = required_str(params, "level")?;
    if level.is_empty() || level.len() > 16 || level.contains(['\0', '\n', '\r']) {
        return Err("invalid thinking level".to_string());
    }
    Ok((session_id, target, level))
}

pub(super) fn optional_bool(params: &Value, key: &str) -> Result<bool, String> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(format!("invalid {key}")),
    }
}

pub(super) fn required_str(params: &Value, key: &str) -> Result<String, String> {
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
