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

fn project_contains(root: &Path, project: &Path) -> bool {
    let Some(project_real) = canonicalize_existing(project) else {
        return false;
    };
    project_real == root || project_real.starts_with(root)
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

fn rule(
    kind: ToolKind,
    command: Option<&str>,
    place: Option<Place>,
    outcome: Outcome,
) -> Result<Rule, LuaError> {
    Ok(Rule {
        kind,
        command: command
            .map(compile_command)
            .transpose()?
            .map(CommandGate::Pattern),
        tool: None,
        place,
        prefix: None,
        outcome,
    })
}

fn cargo_task_rule() -> Result<Rule, LuaError> {
    Ok(Rule {
        kind: ToolKind::Execute,
        command: Some(CommandGate::CargoTask),
        tool: None,
        place: None,
        prefix: None,
        outcome: Outcome::Allow,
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
        if let Some(gate) = &self.command {
            let Some(command) = query.command else {
                return false;
            };
            let matched = match gate {
                CommandGate::Pattern(pattern) => pattern.is_match(command),
                CommandGate::CargoTask => cargo_task(command),
            };
            if !matched {
                return false;
            }
        }
        if let Some(pattern) = &self.tool {
            let Some(tool) = query.tool else {
                return false;
            };
            if !pattern.is_match(tool) {
                return false;
            }
        }
        match self.place {
            None => true,
            Some(Place::Inside) => {
                !query.paths.is_empty()
                    && query
                        .paths
                        .iter()
                        .all(|path| path_is_inside(path, query.project, query.config))
            }
            Some(Place::Outside) => query
                .paths
                .iter()
                .any(|path| !path_is_inside(path, query.project, query.config)),
            Some(Place::InsidePrefix) => {
                let Some(prefix) = self.prefix.as_deref() else {
                    return false;
                };
                !query.paths.is_empty()
                    && query
                        .paths
                        .iter()
                        .all(|path| path_under_prefix(path, query.project, query.config, prefix))
            }
            Some(Place::OutsidePrefix) => {
                let Some(prefix) = self.prefix.as_deref() else {
                    return false;
                };
                query
                    .paths
                    .iter()
                    .any(|path| !path_under_prefix(path, query.project, query.config, prefix))
            }
        }
    }
}

fn cargo_task(command: &str) -> bool {
    if has_shell_operator(command) {
        return false;
    }
    let mut words = command.split_whitespace();
    let Some(program) = words.next() else {
        return false;
    };
    let Some(task) = words.next() else {
        return false;
    };
    program == "cargo" && matches!(task, "test" | "build" | "check")
}

fn has_shell_operator(command: &str) -> bool {
    command.chars().any(|ch| {
        matches!(
            ch,
            '&' | '|' | ';' | '`' | '$' | '<' | '>' | '(' | ')' | '\n' | '\r'
        )
    })
}

fn path_under_prefix(path: &Path, project: &Path, config: Option<&Path>, prefix: &str) -> bool {
    if !path_is_inside(path, project, config) {
        return false;
    }
    let full = if path.is_absolute() {
        path.to_path_buf()
    } else {
        project.join(path)
    };
    let Some(resolved) = resolve_inside(&full, project) else {
        return false;
    };
    let Some(project_real) = canonicalize_existing(project) else {
        return false;
    };
    let Ok(relative) = resolved.strip_prefix(&project_real) else {
        return false;
    };
    relative.starts_with(Path::new(prefix))
}

fn path_is_inside(path: &Path, project: &Path, config: Option<&Path>) -> bool {
    let full = if path.is_absolute() {
        path.to_path_buf()
    } else {
        project.join(path)
    };
    let Some(resolved) = resolve_inside(&full, project) else {
        return false;
    };
    if let Some(config) = config
        && inside_config(&resolved, &full, config)
    {
        return false;
    }
    true
}

/// The canonical project plus a remainder that does not climb out.
/// A missing final component is kept. A failed resolve is outside.
fn resolve_inside(full: &Path, project: &Path) -> Option<PathBuf> {
    let project_real = canonicalize_existing(project)?;
    let (ancestor, remainder) = deepest_existing(full)?;
    let ancestor_real = canonicalize_existing(&ancestor)?;
    if !ancestor_real.starts_with(&project_real) {
        return None;
    }
    let mut resolved = ancestor_real;
    for component in remainder.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => return None,
            Component::Normal(part) => resolved.push(part),
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    resolved.starts_with(&project_real).then_some(resolved)
}

fn deepest_existing(path: &Path) -> Option<(PathBuf, PathBuf)> {
    let mut current = path.to_path_buf();
    let mut popped = Vec::new();
    loop {
        if current.as_os_str().is_empty() {
            return None;
        }
        if current.exists() {
            popped.reverse();
            let mut remainder = PathBuf::new();
            for part in popped {
                remainder.push(part);
            }
            return Some((current, remainder));
        }
        let name = current.file_name()?.to_os_string();
        popped.push(name);
        if !current.pop() {
            return None;
        }
    }
}

fn canonicalize_existing(path: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(path).ok()
}

fn inside_config(resolved: &Path, full: &Path, config: &Path) -> bool {
    if let Some(config_real) = canonicalize_existing(config) {
        return resolved.starts_with(&config_real);
    }
    normalize(full).starts_with(normalize(config))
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

#[cfg(test)]
pub(crate) fn parse_spec(
    preset: Option<&str>,
    fallback: Option<&str>,
    timeout: Option<&str>,
    unanswered: Option<&str>,
    rules: Vec<RawRule>,
) -> Result<Permissions, LuaError> {
    let draft = parse_scope(preset, fallback, timeout, unanswered, rules, true)?;
    Ok(Permissions {
        scopes: vec![Scope {
            kind: ScopeKey::Global,
            rules: draft.rules,
            fallback: draft.fallback,
            timeout: draft.timeout,
            unanswered: draft.unanswered,
        }],
    })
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

pub(crate) struct RawRule {
    pub kind: String,
    pub command: Option<String>,
    pub tool: Option<String>,
    pub inside: Option<String>,
    pub outside: Option<String>,
    pub decide: String,
}

fn compile_raw(raw: RawRule) -> Result<Rule, LuaError> {
    let (place, prefix) = match (raw.inside.as_deref(), raw.outside.as_deref()) {
        (Some("worktree"), None) => (Some(Place::Inside), None),
        (None, Some("worktree")) => (Some(Place::Outside), None),
        (Some(prefix), None) => (Some(Place::InsidePrefix), Some(valid_prefix(prefix)?)),
        (None, Some(prefix)) => (Some(Place::OutsidePrefix), Some(valid_prefix(prefix)?)),
        (None, None) => (None, None),
        _ => {
            return Err(LuaError::Message(
                "a rule cannot set inside and outside".to_string(),
            ));
        }
    };
    Ok(Rule {
        kind: parse_kind(&raw.kind)?,
        command: raw
            .command
            .as_deref()
            .map(compile_command)
            .transpose()?
            .map(CommandGate::Pattern),
        tool: raw.tool.as_deref().map(compile_command).transpose()?,
        place,
        prefix,
        outcome: parse_decide(&raw.decide)?,
    })
}

fn valid_prefix(raw: &str) -> Result<String, LuaError> {
    let trimmed = raw.trim_matches('/');
    if trimmed.is_empty()
        || trimmed.len() > 256
        || trimmed.contains(['\0', '\\'])
        || trimmed
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err(LuaError::Message(
            "inside and outside accept worktree or a relative path".to_string(),
        ));
    }
    Ok(trimmed.to_string())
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

    fn project(name: &str) -> Result<PathBuf, LuaError> {
        let path = std::env::temp_dir().join(format!("mancer-perm-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).map_err(|source| LuaError::Io {
            path: path.clone(),
            source,
        })?;
        Ok(path)
    }

    fn query<'a>(
        kind: ToolKind,
        command: Option<&'a str>,
        paths: &'a [PathBuf],
        project: &'a Path,
        config: Option<&'a Path>,
    ) -> Query<'a> {
        Query {
            kind,
            command,
            paths,
            project,
            config,
            agent: None,
            bot_id: None,
            source: PermissionSource::Manual,
            tool: None,
        }
    }

    #[test]
    fn balanced_preset_matches_the_design_rules() -> Result<(), LuaError> {
        let permissions = Permissions::balanced()?;
        let root = project("design")?;
        let file = root.join("src/main.rs");
        let allow_cargo = permissions.decide(&query(
            ToolKind::Execute,
            Some("cargo test"),
            &[],
            &root,
            None,
        ));
        assert_eq!(allow_cargo, Outcome::Allow);
        let allow_args = permissions.decide(&query(
            ToolKind::Execute,
            Some("cargo test --lib"),
            &[],
            &root,
            None,
        ));
        assert_eq!(allow_args, Outcome::Allow);
        let deny_rm = permissions.decide(&query(
            ToolKind::Execute,
            Some("rm -rf /tmp/x"),
            &[],
            &root,
            None,
        ));
        assert_eq!(deny_rm, Outcome::Deny);
        let ask_echo = permissions.decide(&query(
            ToolKind::Execute,
            Some("echo hello"),
            &[],
            &root,
            None,
        ));
        assert_eq!(ask_echo, Outcome::Ask);
        let paths = [file];
        let inside = permissions.decide(&query(ToolKind::Edit, None, &paths, &root, None));
        assert_eq!(inside, Outcome::Allow);
        let outside_paths = [PathBuf::from("/etc/passwd")];
        let outside = permissions.decide(&query(ToolKind::Edit, None, &outside_paths, &root, None));
        assert_eq!(outside, Outcome::Ask);
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn a_compound_cargo_command_is_denied() -> Result<(), LuaError> {
        let permissions = Permissions::balanced()?;
        let root = project("compound")?;
        let outcome = permissions.decide(&query(
            ToolKind::Execute,
            Some("cargo test && rm -rf /"),
            &[],
            &root,
            None,
        ));
        assert_eq!(outcome, Outcome::Deny);
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn cargo_tester_is_not_allowed() -> Result<(), LuaError> {
        let permissions = Permissions::balanced()?;
        let root = project("tester")?;
        let outcome = permissions.decide(&query(
            ToolKind::Execute,
            Some("cargo tester"),
            &[],
            &root,
            None,
        ));
        assert_eq!(outcome, Outcome::Ask);
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn a_symlink_outside_the_project_is_not_inside() -> Result<(), LuaError> {
        let permissions = Permissions::balanced()?;
        let root = project("symlink")?;
        let outside = project("symlink-out")?;
        let link = root.join("link");
        std::os::unix::fs::symlink(&outside, &link).map_err(|source| LuaError::Io {
            path: link.clone(),
            source,
        })?;
        let paths = [link.join("secret")];
        let outcome = permissions.decide(&query(ToolKind::Edit, None, &paths, &root, None));
        assert_eq!(outcome, Outcome::Ask);
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside);
        Ok(())
    }

    #[test]
    fn a_second_location_outside_the_project_is_not_allowed() -> Result<(), LuaError> {
        let permissions = Permissions::balanced()?;
        let root = project("locations")?;
        let paths = [root.join("src/main.rs"), PathBuf::from("/etc/passwd")];
        let outcome = permissions.decide(&query(ToolKind::Edit, None, &paths, &root, None));
        assert_eq!(outcome, Outcome::Ask);
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn a_config_path_is_outside_the_allow() -> Result<(), LuaError> {
        let permissions = Permissions::balanced()?;
        let root = project("config")?;
        let config = root.join("examples/config");
        std::fs::create_dir_all(&config).map_err(|source| LuaError::Io {
            path: config.clone(),
            source,
        })?;
        let paths = [config.join("config.lua")];
        let outcome =
            permissions.decide(&query(ToolKind::Edit, None, &paths, &root, Some(&config)));
        assert_eq!(outcome, Outcome::Ask);
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn a_read_outside_the_project_asks() -> Result<(), LuaError> {
        let permissions = Permissions::balanced()?;
        let root = project("read")?;
        let paths = [PathBuf::from("/etc/passwd")];
        let outcome = permissions.decide(&query(ToolKind::Read, None, &paths, &root, None));
        assert_eq!(outcome, Outcome::Ask);
        let inside = [root.join("notes.md")];
        let allowed = permissions.decide(&query(ToolKind::Read, None, &inside, &root, None));
        assert_eq!(allowed, Outcome::Allow);
        let _ = std::fs::remove_dir_all(&root);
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
