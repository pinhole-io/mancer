use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use mancer_protocol::{Decision, ToolKind};
use regex::Regex;

use crate::error::LuaError;

mod duration;
mod inside;
mod types;

pub(crate) use duration::parse_scope;
use duration::project_contains;
#[cfg(test)]
pub(crate) use inside::parse_spec;
use inside::rule;
use types::Preset;
pub(crate) use types::RawRule;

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

/// Where a permission prompt came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PermissionSource {
    Manual,
    Schedule,
    Event,
    Bot,
    Chief,
    Mcp,
}

impl PermissionSource {
    pub fn parse(value: &str) -> Result<Self, LuaError> {
        match value {
            "manual" => Ok(Self::Manual),
            "schedule" => Ok(Self::Schedule),
            "event" => Ok(Self::Event),
            "bot" => Ok(Self::Bot),
            "chief" => Ok(Self::Chief),
            "mcp" => Ok(Self::Mcp),
            other => Err(LuaError::Message(format!(
                "unknown permission source {other}"
            ))),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Schedule => "schedule",
            Self::Event => "event",
            Self::Bot => "bot",
            Self::Chief => "chief",
            Self::Mcp => "mcp",
        }
    }
}

/// A scope named by `mancer.permissions` or one of its methods.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScopeTarget {
    Global,
    Agent(String),
    Bot(String),
    Source(PermissionSource),
    Project(PathBuf),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ScopeKey {
    Global,
    Agent(String),
    Bot(String),
    Source(PermissionSource),
    Project(PathBuf),
}

impl ScopeKey {
    fn rank(&self) -> u8 {
        match self {
            Self::Agent(_) | Self::Bot(_) => 0,
            Self::Source(_) => 1,
            Self::Project(_) => 2,
            Self::Global => 3,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    Inside,
    Outside,
    InsidePrefix,
    OutsidePrefix,
}

#[derive(Clone)]
enum CommandGate {
    Pattern(Regex),
    /// `cargo test`, `cargo build`, or `cargo check`, plus extra arguments.
    /// A shell operator does not match.
    CargoTask,
}

#[derive(Clone)]
struct Rule {
    kind: ToolKind,
    command: Option<CommandGate>,
    tool: Option<Regex>,
    place: Option<Place>,
    prefix: Option<String>,
    outcome: Outcome,
}

pub struct Query<'a> {
    pub kind: ToolKind,
    pub command: Option<&'a str>,
    pub paths: &'a [PathBuf],
    pub project: &'a Path,
    pub config: Option<&'a Path>,
    pub agent: Option<&'a str>,
    pub bot_id: Option<&'a str>,
    pub source: PermissionSource,
    pub tool: Option<&'a str>,
}

pub struct WaitQuery<'a> {
    pub agent: Option<&'a str>,
    pub bot_id: Option<&'a str>,
    pub source: PermissionSource,
    pub project: Option<&'a Path>,
}

#[derive(Clone)]
struct Scope {
    kind: ScopeKey,
    rules: Vec<Rule>,
    fallback: Option<Outcome>,
    timeout: Option<Duration>,
    unanswered: Option<Decision>,
}

#[derive(Clone)]
pub struct Permissions {
    scopes: Vec<Scope>,
}

pub(crate) struct ScopeDraft {
    rules: Vec<Rule>,
    fallback: Option<Outcome>,
    timeout: Option<Duration>,
    unanswered: Option<Decision>,
}

impl Permissions {
    pub fn empty() -> Self {
        Self { scopes: Vec::new() }
    }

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
        let mut scopes = self.matching_query(query);
        scopes.sort_by_key(|scope| scope.kind.rank());
        for scope in &scopes {
            for rule in &scope.rules {
                if rule.matches(query) && rule.outcome == Outcome::Deny {
                    return Outcome::Deny;
                }
            }
        }
        for scope in &scopes {
            let mut saw_ask = false;
            let mut saw_allow = false;
            for rule in &scope.rules {
                if !rule.matches(query) {
                    continue;
                }
                match rule.outcome {
                    Outcome::Deny => return Outcome::Deny,
                    Outcome::Ask => saw_ask = true,
                    Outcome::Allow => saw_allow = true,
                }
            }
            if saw_ask {
                return Outcome::Ask;
            }
            if saw_allow {
                return Outcome::Allow;
            }
        }
        scopes
            .iter()
            .find_map(|scope| scope.fallback)
            .unwrap_or(Outcome::Ask)
    }

    pub fn timeout(&self) -> Duration {
        self.wait_for(&WaitQuery {
            agent: None,
            bot_id: None,
            source: PermissionSource::Manual,
            project: None,
        })
        .0
    }

    pub fn unanswered(&self) -> Decision {
        self.wait_for(&WaitQuery {
            agent: None,
            bot_id: None,
            source: PermissionSource::Manual,
            project: None,
        })
        .1
    }

    pub fn wait_for(&self, query: &WaitQuery<'_>) -> (Duration, Decision) {
        let mut scopes: Vec<&Scope> = self
            .scopes
            .iter()
            .filter(|scope| scope.applies_wait(query))
            .collect();
        scopes.sort_by_key(|scope| scope.kind.rank());
        let timeout = scopes
            .iter()
            .find_map(|scope| scope.timeout)
            .unwrap_or(Duration::from_secs(30));
        let unanswered = scopes
            .iter()
            .find_map(|scope| scope.unanswered)
            .unwrap_or(Decision::Deny);
        (timeout, unanswered)
    }

    pub(crate) fn install(
        &mut self,
        target: ScopeTarget,
        draft: ScopeDraft,
    ) -> Result<(), LuaError> {
        let key = scope_key(target)?;
        let scope = Scope {
            kind: key.clone(),
            rules: draft.rules,
            fallback: draft.fallback,
            timeout: draft.timeout,
            unanswered: draft.unanswered,
        };
        if let Some(slot) = self.scopes.iter_mut().find(|item| item.kind == key) {
            *slot = scope;
        } else {
            self.scopes.push(scope);
        }
        Ok(())
    }

    pub(crate) fn ensure_global_default(&mut self) -> Result<(), LuaError> {
        if self
            .scopes
            .iter()
            .any(|scope| matches!(scope.kind, ScopeKey::Global))
        {
            return Ok(());
        }
        let base = Self::balanced()?;
        self.scopes.splice(0..0, base.scopes);
        Ok(())
    }

    fn matching_query(&self, query: &Query<'_>) -> Vec<&Scope> {
        self.scopes
            .iter()
            .filter(|scope| scope.applies_query(query))
            .collect()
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
            scopes: vec![Scope {
                kind: ScopeKey::Global,
                rules,
                fallback: Some(fallback),
                timeout: Some(timeout),
                unanswered: Some(unanswered),
            }],
        })
    }
}

impl Scope {
    fn applies_query(&self, query: &Query<'_>) -> bool {
        match &self.kind {
            ScopeKey::Global => true,
            ScopeKey::Agent(name) => query.agent == Some(name.as_str()),
            ScopeKey::Bot(id) => query.bot_id == Some(id.as_str()),
            ScopeKey::Source(source) => query.source == *source,
            ScopeKey::Project(root) => project_contains(root, query.project),
        }
    }

    fn applies_wait(&self, query: &WaitQuery<'_>) -> bool {
        match &self.kind {
            ScopeKey::Global => true,
            ScopeKey::Agent(name) => query.agent == Some(name.as_str()),
            ScopeKey::Bot(id) => query.bot_id == Some(id.as_str()),
            ScopeKey::Source(source) => query.source == *source,
            ScopeKey::Project(root) => query
                .project
                .is_some_and(|project| project_contains(root, project)),
        }
    }
}

fn scope_key(target: ScopeTarget) -> Result<ScopeKey, LuaError> {
    Ok(match target {
        ScopeTarget::Global => ScopeKey::Global,
        ScopeTarget::Agent(name) => ScopeKey::Agent(name),
        ScopeTarget::Bot(id) => ScopeKey::Bot(id),
        ScopeTarget::Source(source) => ScopeKey::Source(source),
        ScopeTarget::Project(path) => {
            let real = std::fs::canonicalize(&path).map_err(|_| {
                LuaError::Message(format!("{} is not a project directory", path.display()))
            })?;
            if !real.is_dir() {
                return Err(LuaError::Message(format!(
                    "{} is not a project directory",
                    path.display()
                )));
            }
            ScopeKey::Project(real)
        }
    })
}

#[cfg(test)]
mod tests;
