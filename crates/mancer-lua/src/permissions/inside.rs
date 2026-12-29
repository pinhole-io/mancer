use super::duration::{parse_decide, parse_kind};
use super::*;

pub(super) fn rule(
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

pub(super) fn cargo_task_rule() -> Result<Rule, LuaError> {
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

pub(super) fn translate_percent_escapes(pattern: &str) -> String {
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
    pub(super) fn matches(&self, query: &Query<'_>) -> bool {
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

pub(super) fn cargo_task(command: &str) -> bool {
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

pub(super) fn has_shell_operator(command: &str) -> bool {
    command.chars().any(|ch| {
        matches!(
            ch,
            '&' | '|' | ';' | '`' | '$' | '<' | '>' | '(' | ')' | '\n' | '\r'
        )
    })
}

pub(super) fn path_under_prefix(
    path: &Path,
    project: &Path,
    config: Option<&Path>,
    prefix: &str,
) -> bool {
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

pub(super) fn path_is_inside(path: &Path, project: &Path, config: Option<&Path>) -> bool {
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
pub(super) fn resolve_inside(full: &Path, project: &Path) -> Option<PathBuf> {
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

pub(super) fn deepest_existing(path: &Path) -> Option<(PathBuf, PathBuf)> {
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

pub(super) fn canonicalize_existing(path: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(path).ok()
}

pub(super) fn inside_config(resolved: &Path, full: &Path, config: &Path) -> bool {
    if let Some(config_real) = canonicalize_existing(config) {
        return resolved.starts_with(&config_real);
    }
    normalize(full).starts_with(normalize(config))
}

pub(super) fn normalize(path: &Path) -> PathBuf {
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

pub(super) fn compile_raw(raw: RawRule) -> Result<Rule, LuaError> {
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

pub(super) fn valid_prefix(raw: &str) -> Result<String, LuaError> {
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
