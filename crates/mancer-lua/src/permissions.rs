use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use mancer_protocol::{Decision, ToolKind};
use regex::Regex;

use crate::error::LuaError;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Allow,
    Deny,
    Ask,
}

impl Outcome {
    pub fn as_decision(self, unanswered: Decision) -> Decision {
        match self {
            Self::Allow => Decision::Allow,
            Self::Deny => Decision::Deny,
            Self::Ask => unanswered,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    Inside,
    Outside,
}

#[derive(Clone)]
struct Rule {
    kind: ToolKind,
    command: Option<Regex>,
    place: Option<Place>,
    outcome: Outcome,
}

pub struct Query<'a> {
    pub kind: ToolKind,
    pub command: Option<&'a str>,
    pub path: Option<&'a Path>,
    pub project: &'a Path,
}

#[derive(Clone)]
pub struct Permissions {
    rules: Vec<Rule>,
    fallback: Outcome,
    timeout: Duration,
    unanswered: Decision,
}

impl Permissions {
    pub fn balanced() -> Result<Self, LuaError> {
        Self::from_preset(
            Preset::Balanced,
            Vec::new(),
            Outcome::Ask,
            Duration::from_secs(30),
            Decision::Deny,
        )
    }

    pub fn decide(&self, query: &Query<'_>) -> Outcome {
        for rule in &self.rules {
            if rule.matches(query) {
                return rule.outcome;
            }
        }
        self.fallback
    }

    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    pub fn unanswered(&self) -> Decision {
        self.unanswered
    }

    fn from_preset(
        preset: Preset,
        user_rules: Vec<Rule>,
        fallback: Outcome,
        timeout: Duration,
        unanswered: Decision,
    ) -> Result<Self, LuaError> {
        let mut rules = user_rules;
        rules.extend(preset.rules()?);
        Ok(Self {
            rules,
            fallback,
            timeout,
            unanswered,
        })
    }
}

enum Preset {
    Strict,
    Balanced,
    Trusting,
    None,
}

impl Preset {
    fn parse(name: &str) -> Result<Self, LuaError> {
        match name {
            "strict" => Ok(Self::Strict),
            "balanced" => Ok(Self::Balanced),
            "trusting" => Ok(Self::Trusting),
            other => Err(LuaError::Message(format!("unknown preset {other}"))),
        }
    }

    fn rules(&self) -> Result<Vec<Rule>, LuaError> {
        match self {
            Self::None => Ok(Vec::new()),
            Self::Strict => Ok(vec![rule(ToolKind::Read, None, None, Outcome::Allow)?]),
            Self::Trusting => Ok(vec![
                rule(ToolKind::Read, None, None, Outcome::Allow)?,
                rule(ToolKind::Edit, None, None, Outcome::Allow)?,
                rule(ToolKind::Execute, None, None, Outcome::Allow)?,
                rule(ToolKind::Fetch, None, None, Outcome::Ask)?,
            ]),
            Self::Balanced => Ok(vec![
                rule(ToolKind::Read, None, None, Outcome::Allow)?,
                rule(ToolKind::Edit, None, Some(Place::Inside), Outcome::Allow)?,
                rule(ToolKind::Edit, None, Some(Place::Outside), Outcome::Ask)?,
                rule(
                    ToolKind::Execute,
                    Some("^cargo (test|build|check)"),
                    None,
                    Outcome::Allow,
                )?,
                rule(ToolKind::Execute, Some("rm %-rf"), None, Outcome::Deny)?,
                rule(ToolKind::Fetch, None, None, Outcome::Ask)?,
            ]),
        }
    }
}

fn rule(
    kind: ToolKind,
    command: Option<&str>,
    place: Option<Place>,
    outcome: Outcome,
) -> Result<Rule, LuaError> {
    Ok(Rule {
        kind,
        command: command.map(compile_command).transpose()?,
        place,
        outcome,
    })
}

pub(crate) fn compile_command(pattern: &str) -> Result<Regex, LuaError> {
    if pattern.len() > 256 {
        return Err(LuaError::Message("command pattern is too long".to_string()));
    }
    let translated = translate_percent_escapes(pattern);
    Regex::new(&translated)
        .map_err(|error| LuaError::Message(format!("invalid command pattern: {error}")))
}

fn translate_percent_escapes(pattern: &str) -> String {
    let mut out = String::new();
    let mut chars = pattern.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '%' {
            if let Some(next) = chars.next() {
                out.push('\\');
                out.push(next);
            }
        } else {
            out.push(ch);
        }
    }
    out
}

impl Rule {
    fn matches(&self, query: &Query<'_>) -> bool {
        if self.kind != query.kind {
            return false;
        }
        if let Some(pattern) = &self.command {
            let Some(command) = query.command else {
                return false;
            };
            if !pattern.is_match(command) {
                return false;
            }
        }
        match self.place {
            None => true,
            Some(Place::Inside) => query
                .path
                .is_some_and(|path| path_is_inside(path, query.project)),
            Some(Place::Outside) => query
                .path
                .is_some_and(|path| !path_is_inside(path, query.project)),
        }
    }
}

fn path_is_inside(path: &Path, project: &Path) -> bool {
    let full = if path.is_absolute() {
        path.to_path_buf()
    } else {
        project.join(path)
    };
    normalize(&full).starts_with(normalize(project))
}

fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

pub(crate) fn parse_spec(
    preset: Option<&str>,
    fallback: Option<&str>,
    timeout: Option<&str>,
    unanswered: Option<&str>,
    rules: Vec<RawRule>,
) -> Result<Permissions, LuaError> {
    if rules.len() > 64 {
        return Err(LuaError::Message("too many permission rules".to_string()));
    }
    let preset = match preset {
        Some(name) => Preset::parse(name)?,
        None => Preset::None,
    };
    let fallback = match fallback {
        Some(value) => parse_fallback(value)?,
        None => Outcome::Ask,
    };
    let unanswered = match unanswered {
        Some(value) => parse_unanswered(value)?,
        None => Decision::Deny,
    };
    let timeout = match timeout {
        Some(value) => parse_duration(value)?,
        None => Duration::from_secs(30),
    };
    let mut compiled = Vec::with_capacity(rules.len());
    for rule in rules {
        compiled.push(compile_raw(rule)?);
    }
    Permissions::from_preset(preset, compiled, fallback, timeout, unanswered)
}

pub(crate) struct RawRule {
    pub kind: String,
    pub command: Option<String>,
    pub inside: Option<String>,
    pub outside: Option<String>,
    pub decide: String,
}

fn compile_raw(raw: RawRule) -> Result<Rule, LuaError> {
    if raw.inside.is_some() && raw.outside.is_some() {
        return Err(LuaError::Message(
            "a rule cannot set inside and outside".to_string(),
        ));
    }
    let place = match (raw.inside.as_deref(), raw.outside.as_deref()) {
        (Some("worktree"), None) => Some(Place::Inside),
        (None, Some("worktree")) => Some(Place::Outside),
        (None, None) => None,
        _ => {
            return Err(LuaError::Message(
                "inside and outside accept worktree".to_string(),
            ));
        }
    };
    Ok(Rule {
        kind: parse_kind(&raw.kind)?,
        command: raw.command.as_deref().map(compile_command).transpose()?,
        place,
        outcome: parse_decide(&raw.decide)?,
    })
}

fn parse_kind(kind: &str) -> Result<ToolKind, LuaError> {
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

fn parse_decide(value: &str) -> Result<Outcome, LuaError> {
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

fn parse_fallback(value: &str) -> Result<Outcome, LuaError> {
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

fn parse_unanswered(value: &str) -> Result<Decision, LuaError> {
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

fn parse_duration(value: &str) -> Result<Duration, LuaError> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn balanced_preset_matches_the_design_rules() -> Result<(), LuaError> {
        let permissions = Permissions::balanced()?;
        let project = Path::new("/work/acme");
        let allow_cargo = permissions.decide(&Query {
            kind: ToolKind::Execute,
            command: Some("cargo test"),
            path: None,
            project,
        });
        assert_eq!(allow_cargo, Outcome::Allow);
        let deny_rm = permissions.decide(&Query {
            kind: ToolKind::Execute,
            command: Some("rm -rf /tmp/x"),
            path: None,
            project,
        });
        assert_eq!(deny_rm, Outcome::Deny);
        let ask_echo = permissions.decide(&Query {
            kind: ToolKind::Execute,
            command: Some("echo hello"),
            path: None,
            project,
        });
        assert_eq!(ask_echo, Outcome::Ask);
        let inside = permissions.decide(&Query {
            kind: ToolKind::Edit,
            command: None,
            path: Some(Path::new("/work/acme/src/main.rs")),
            project,
        });
        assert_eq!(inside, Outcome::Allow);
        let outside = permissions.decide(&Query {
            kind: ToolKind::Edit,
            command: None,
            path: Some(Path::new("/etc/passwd")),
            project,
        });
        assert_eq!(outside, Outcome::Ask);
        Ok(())
    }

    #[test]
    fn chief_is_rejected() -> Result<(), LuaError> {
        match parse_spec(None, Some("chief"), None, None, Vec::new()) {
            Err(LuaError::Message(message)) if message.contains("chief") => Ok(()),
            Err(error) => Err(error),
            Ok(_) => Err(LuaError::Message(
                "the chief decider was accepted".to_string(),
            )),
        }
    }
}
