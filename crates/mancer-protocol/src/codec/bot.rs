use super::encode_rule::required_bool;
use super::optional::required_str;
use super::*;

pub(super) fn bot_id_params(params: &Value) -> Result<(SessionId, BotId), String> {
    let session_id = session_params(params)?;
    let bot_id = BotId::new(required_str(params, "bot_id")?).map_err(|error| error.to_string())?;
    Ok((session_id, bot_id))
}

pub(super) fn bot_save_params(params: &Value) -> Result<(SessionId, BotConfig), String> {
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

pub(super) fn bot_wake_params(
    params: &Value,
) -> Result<(SessionId, BotId, Option<String>), String> {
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

pub(super) fn bot_live_view_params(params: &Value) -> Result<(SessionId, BotId, bool), String> {
    let (session_id, bot_id) = bot_id_params(params)?;
    let interactive = required_bool(params, "interactive")?;
    Ok((session_id, bot_id, interactive))
}

pub(super) fn service_id_params(params: &Value) -> Result<(SessionId, String), String> {
    let session_id = session_params(params)?;
    let service_id = required_str(params, "service_id")?;
    if !valid_service_id(&service_id) {
        return Err("invalid service id".to_string());
    }
    Ok((session_id, service_id))
}

pub(super) fn service_set_params(
    params: &Value,
) -> Result<(SessionId, String, crate::message::ServiceRestart), String> {
    let (session_id, service_id) = service_id_params(params)?;
    let restart = crate::message::ServiceRestart::parse(&required_str(params, "restart")?)
        .ok_or_else(|| "restart must be never, on-failure, or always".to_string())?;
    Ok((session_id, service_id, restart))
}

pub(super) fn service_start_params(
    params: &Value,
) -> Result<(SessionId, String, String, String), String> {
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

pub(super) fn valid_service_id(id: &str) -> bool {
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

pub(super) fn decide_params(params: &Value) -> Result<(SessionId, RequestId, Decision), String> {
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

pub(super) fn answer_params(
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

pub(super) fn reject_params(id: u64, message: String) -> ClientFrame {
    ClientFrame::Reject {
        id: Some(id),
        code: CODE_PARAMS,
        message,
    }
}

pub(super) fn fs_path_params(params: &Value) -> Result<(SessionId, String, String), String> {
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

pub(super) fn fs_write_params(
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
