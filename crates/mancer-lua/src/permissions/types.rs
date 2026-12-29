use super::inside::cargo_task_rule;
use super::*;

pub(super) enum Preset {
    Strict,
    Balanced,
    Trusting,
    None,
}

impl Preset {
    pub(super) fn parse(name: &str) -> Result<Self, LuaError> {
        match name {
            "strict" => Ok(Self::Strict),
            "balanced" => Ok(Self::Balanced),
            "trusting" => Ok(Self::Trusting),
            other => Err(LuaError::Message(format!("unknown preset {other}"))),
        }
    }

    pub(super) fn rules(&self) -> Result<Vec<Rule>, LuaError> {
        match self {
            Self::None => Ok(Vec::new()),
            Self::Strict => Ok(vec![
                rule(ToolKind::Read, None, Some(Place::Inside), Outcome::Allow)?,
                rule(ToolKind::Read, None, Some(Place::Outside), Outcome::Ask)?,
            ]),
            Self::Trusting => Ok(vec![
                rule(ToolKind::Read, None, None, Outcome::Allow)?,
                rule(ToolKind::Edit, None, None, Outcome::Allow)?,
                rule(ToolKind::Execute, None, None, Outcome::Allow)?,
                rule(ToolKind::Fetch, None, None, Outcome::Ask)?,
            ]),
            Self::Balanced => Ok(vec![
                rule(ToolKind::Read, None, Some(Place::Inside), Outcome::Allow)?,
                rule(ToolKind::Read, None, Some(Place::Outside), Outcome::Ask)?,
                rule(ToolKind::Edit, None, Some(Place::Inside), Outcome::Allow)?,
                rule(ToolKind::Edit, None, Some(Place::Outside), Outcome::Ask)?,
                cargo_task_rule()?,
                rule(ToolKind::Execute, Some("rm %-rf"), None, Outcome::Deny)?,
                rule(ToolKind::Fetch, None, None, Outcome::Ask)?,
            ]),
        }
    }
}

pub(crate) struct RawRule {
    pub kind: String,
    pub command: Option<String>,
    pub tool: Option<String>,
    pub inside: Option<String>,
    pub outside: Option<String>,
    pub decide: String,
}
