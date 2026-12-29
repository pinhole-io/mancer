use super::inside::{canonicalize_existing, compile_raw};
use super::*;

pub(super) fn project_contains(root: &Path, project: &Path) -> bool {
    let Some(project_real) = canonicalize_existing(project) else {
        return false;
    };
    project_real == root || project_real.starts_with(root)
}

pub(crate) fn parse_scope(
    preset: Option<&str>,
    fallback: Option<&str>,
    timeout: Option<&str>,
    unanswered: Option<&str>,
    rules: Vec<RawRule>,
    defaults: bool,
) -> Result<ScopeDraft, LuaError> {
    if rules.len() > 64 {
        return Err(LuaError::Message("too many permission rules".to_string()));
    }
    let preset = match preset {
        Some(name) => Preset::parse(name)?,
        None => Preset::None,
    };
    let fallback = match fallback {
        Some(value) => Some(parse_fallback(value)?),
        None if defaults => Some(Outcome::Ask),
        None => None,
    };
    let unanswered = match unanswered {
        Some(value) => Some(parse_unanswered(value)?),
        None if defaults => Some(Decision::Deny),
        None => None,
    };
    let timeout = match timeout {
        Some(value) => Some(parse_duration(value)?),
        None if defaults => Some(Duration::from_secs(30)),
        None => None,
    };
    let mut compiled = Vec::with_capacity(rules.len());
    for rule in rules {
        compiled.push(compile_raw(rule)?);
    }
    compiled.extend(preset.rules()?);
    Ok(ScopeDraft {
        rules: compiled,
        fallback,
        timeout,
        unanswered,
    })
}

pub(super) fn parse_kind(kind: &str) -> Result<ToolKind, LuaError> {
    match kind {
        "read" => Ok(ToolKind::Read),
        "edit" => Ok(ToolKind::Edit),
        "execute" => Ok(ToolKind::Execute),
        "fetch" => Ok(ToolKind::Fetch),
        "chief" => Err(LuaError::Message(
            "the chief decider is not built yet".to_string(),
        )),
        other => Err(LuaError::Message(format!(
            "unknown permission kind {other}"
        ))),
    }
}

pub(super) fn parse_decide(value: &str) -> Result<Outcome, LuaError> {
    match value {
        "allow" => Ok(Outcome::Allow),
        "deny" => Ok(Outcome::Deny),
        "me" => Ok(Outcome::Ask),
        "chief" => Err(LuaError::Message(
            "the chief decider is not built yet".to_string(),
        )),
        other => Err(LuaError::Message(format!("unknown decision {other}"))),
    }
}

pub(super) fn parse_fallback(value: &str) -> Result<Outcome, LuaError> {
    match value {
        "me" => Ok(Outcome::Ask),
        "deny" => Ok(Outcome::Deny),
        "chief" => Err(LuaError::Message(
            "the chief decider is not built yet".to_string(),
        )),
        other => Err(LuaError::Message(format!(
            "fallback must be me or deny, got {other}"
        ))),
    }
}

pub(super) fn parse_unanswered(value: &str) -> Result<Decision, LuaError> {
    match value {
        "allow" => Ok(Decision::Allow),
        "deny" => Ok(Decision::Deny),
        "chief" => Err(LuaError::Message(
            "the chief decider is not built yet".to_string(),
        )),
        other => Err(LuaError::Message(format!(
            "unanswered must be allow or deny, got {other}"
        ))),
    }
}

pub(super) fn parse_duration(value: &str) -> Result<Duration, LuaError> {
    let value = value.trim();
    let (number, scale) = if let Some(rest) = value.strip_suffix("ms") {
        (rest, 1u64)
    } else if let Some(rest) = value.strip_suffix('s') {
        (rest, 1_000)
    } else if let Some(rest) = value.strip_suffix('m') {
        (rest, 60_000)
    } else if let Some(rest) = value.strip_suffix('h') {
        (rest, 3_600_000)
    } else {
        (value, 1_000)
    };
    let count: u64 = number
        .trim()
        .parse()
        .map_err(|_| LuaError::Message(format!("invalid timeout {value}")))?;
    Ok(Duration::from_millis(count.saturating_mul(scale)))
}
