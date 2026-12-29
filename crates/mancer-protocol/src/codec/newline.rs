use super::encode_rule::known_section;
use super::optional::required_str;
use super::*;

pub(super) fn drain_until_newline(reader: &mut impl BufRead) -> Result<(), ProtocolError> {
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

pub(super) fn pop_newline(buf: &mut Vec<u8>) {
    if buf.last() == Some(&b'\n') {
        buf.pop();
    }
    if buf.last() == Some(&b'\r') {
        buf.pop();
    }
}

pub(super) fn setup_key_params(params: &Value) -> Result<(SessionId, SetupKey), String> {
    let session_id = session_params(params)?;
    let provider = required_str(params, "provider")?;
    let api_key = required_str(params, "api_key")?;
    let base_url = params.get("base_url").and_then(Value::as_str);
    let key = parse_setup_key(&provider, &api_key, base_url).map_err(str::to_string)?;
    Ok((session_id, key))
}

pub(super) fn session_params(params: &Value) -> Result<SessionId, String> {
    SessionId::new(required_str(params, "session_id")?).map_err(|error| error.to_string())
}

pub(super) fn turn_source_field(params: &Value, key: &str) -> Result<TurnSource, String> {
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

pub(super) fn target_params(params: &Value) -> Result<(SessionId, TurnSource), String> {
    let session_id = session_params(params)?;
    let target = turn_source_field(params, "target")?;
    Ok((session_id, target))
}

pub(super) fn config_set_params(
    params: &Value,
) -> Result<(SessionId, String, Vec<AgentConfig>), String> {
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
