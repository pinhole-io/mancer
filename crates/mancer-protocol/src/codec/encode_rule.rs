use super::optional::required_str;
use super::*;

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

pub(super) fn encode(value: &Value) -> Result<Vec<u8>, ProtocolError> {
    serde_json::to_vec(value).map_err(|source| ProtocolError::Json(source.to_string()))
}

pub(super) const MAX_RULE_BODY: usize = 64 * 1024;

pub(super) const MAX_RULE_DESCRIPTION: usize = 512;

pub(super) const MAX_RULE_PATHS: usize = 32;

pub(super) const MAX_RULE_PATH: usize = 256;

pub(super) fn rules_put_params(params: &Value) -> Result<RulesPutParams, String> {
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

pub(super) fn rules_delete_params(params: &Value) -> Result<(SessionId, String), String> {
    let session_id = session_params(params)?;
    let rule_id = rule_id_param(params, "id")?;
    Ok((session_id, rule_id))
}

pub(super) fn rule_id_param(params: &Value, key: &str) -> Result<String, String> {
    let id = required_str(params, key)?;
    if !valid_rule_id(&id) {
        return Err("invalid rule id".to_string());
    }
    Ok(id)
}

pub(super) fn optional_rule_id(params: &Value, key: &str) -> Result<Option<String>, String> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) if value.is_empty() => Ok(None),
        Some(Value::String(value)) if valid_rule_id(value) => Ok(Some(value.clone())),
        Some(_) => Err("invalid rule id".to_string()),
    }
}

pub(super) fn valid_rule_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && !id.starts_with('.')
        && !id.contains("..")
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
}

pub(super) fn rule_paths(params: &Value) -> Result<Vec<String>, String> {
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

pub(super) fn permissions_params(params: &Value) -> Result<(SessionId, AskMode), String> {
    let session_id = session_params(params)?;
    let mode = required_str(params, "mode")?;
    let mode = AskMode::parse(&mode).ok_or_else(|| "unknown permission mode".to_string())?;
    Ok((session_id, mode))
}

pub(super) fn features_params(params: &Value) -> Result<(SessionId, FeatureFlags), String> {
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

pub(super) fn config_get_params(params: &Value) -> Result<(SessionId, String), String> {
    let session_id = session_params(params)?;
    let section = required_str(params, "section")?;
    known_section(&section)?;
    Ok((session_id, section))
}

pub(super) fn known_section(section: &str) -> Result<(), String> {
    if section == "agents" {
        Ok(())
    } else {
        Err("unknown section".to_string())
    }
}

pub(super) fn path_params(params: &Value) -> Result<(SessionId, String, String), String> {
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

pub(super) fn review_id_params(params: &Value) -> Result<(SessionId, String, String), String> {
    let (session_id, folder) = folder_params(params)?;
    let review_id = required_str(params, "id")?;
    if !valid_review_id(&review_id) {
        return Err("invalid review id".to_string());
    }
    Ok((session_id, folder, review_id))
}

pub(super) fn valid_review_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
}

pub(super) fn job_save_params(params: &Value) -> Result<(SessionId, JobSave), String> {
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

pub(super) fn job_id_params(params: &Value) -> Result<(SessionId, String), String> {
    let session_id = session_params(params)?;
    let job_id = required_str(params, "id")?;
    if !valid_review_id(&job_id) {
        return Err("invalid job id".to_string());
    }
    Ok((session_id, job_id))
}

pub(super) fn terminal_grid(params: &Value) -> Result<(u16, u16), String> {
    let cols = required_u16(params, "cols")?;
    let rows = required_u16(params, "rows")?;
    if !valid_terminal_grid(cols, rows) {
        return Err("invalid terminal size".to_string());
    }
    Ok((cols, rows))
}

pub(super) fn terminal_open_params(
    params: &Value,
) -> Result<(SessionId, String, u16, u16), String> {
    let (session_id, folder) = folder_params(params)?;
    let (cols, rows) = terminal_grid(params)?;
    Ok((session_id, folder, cols, rows))
}

pub(super) fn terminal_id_params(params: &Value) -> Result<(SessionId, String), String> {
    let session_id = session_params(params)?;
    let terminal_id = required_str(params, "terminal_id")?;
    if !valid_terminal_id(&terminal_id) {
        return Err("invalid terminal id".to_string());
    }
    Ok((session_id, terminal_id))
}

pub(super) fn terminal_write_params(
    params: &Value,
) -> Result<(SessionId, String, Vec<u8>), String> {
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

pub(super) fn terminal_resize_params(
    params: &Value,
) -> Result<(SessionId, String, u16, u16), String> {
    let (session_id, terminal_id) = terminal_id_params(params)?;
    let (cols, rows) = terminal_grid(params)?;
    Ok((session_id, terminal_id, cols, rows))
}

pub(super) fn required_u16(params: &Value, key: &str) -> Result<u16, String> {
    let value = params
        .get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("missing {key}"))?;
    u16::try_from(value).map_err(|_| format!("invalid {key}"))
}

pub(super) fn required_bool(params: &Value, key: &str) -> Result<bool, String> {
    params
        .get(key)
        .and_then(Value::as_bool)
        .ok_or_else(|| format!("missing {key}"))
}
