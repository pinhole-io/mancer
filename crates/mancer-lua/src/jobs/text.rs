use super::*;

pub fn is_agent_automation(path: &Path) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };
    parent.file_name().is_some_and(|name| name == "agent")
        && parent
            .parent()
            .and_then(|path| path.file_name())
            .is_some_and(|name| name == "automations")
}

pub fn apply_origin(lua: &Lua, path: &Path, text: &str) -> mlua::Result<()> {
    let header = read_header(text);
    let owner = if is_agent_automation(path) {
        "agent"
    } else {
        "user"
    };
    let created_by = if header.created_by.is_empty() && owner == "agent" {
        "agent".to_string()
    } else {
        header.created_by
    };
    lua.set_named_registry_value("mancer_job_owner", owner)?;
    lua.set_named_registry_value("mancer_job_by", created_by)?;
    lua.set_named_registry_value("mancer_job_session", header.session)?;
    lua.set_named_registry_value("mancer_job_reason", header.reason)?;
    Ok(())
}

pub fn fill_loaded(slot: &Mutex<Vec<Spec>>, text: &str, from: usize) {
    if !text.starts_with("-- @mancer managed\n") {
        return;
    }
    let agent = quoted_field(text, "agent = ").unwrap_or_else(|| "mine".to_string());
    let project = quoted_field(text, "project = ").unwrap_or_default();
    let prompt = quoted_field(text, "prompt = ").unwrap_or_default();
    let worktree = bool_field(text, "worktree = ").unwrap_or(false);
    let mut specs = slot.lock().unwrap_or_else(|poison| poison.into_inner());
    for spec in specs.iter_mut().skip(from) {
        spec.agent.clone_from(&agent);
        spec.project.clone_from(&project);
        spec.prompt.clone_from(&prompt);
        spec.worktree = worktree;
    }
}

pub(super) fn bool_field(text: &str, key: &str) -> Option<bool> {
    let rest = text.get(text.find(key)? + key.len()..)?.trim_start();
    if rest.starts_with("true") {
        Some(true)
    } else if rest.starts_with("false") {
        Some(false)
    } else {
        None
    }
}

pub(super) fn quoted_field(text: &str, key: &str) -> Option<String> {
    let rest = text.get(text.find(key)? + key.len()..)?;
    let mut chars = rest.strip_prefix('"')?.chars();
    let mut out = String::new();
    while let Some(ch) = chars.next() {
        if ch == '"' {
            return Some(out);
        }
        if ch == '\\' {
            match chars.next()? {
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                '\\' => out.push('\\'),
                '"' => out.push('"'),
                _ => return None,
            }
        } else {
            out.push(ch);
        }
    }
    None
}

pub(super) fn push(
    lua: &Lua,
    slot: &Mutex<Vec<Spec>>,
    spec: Spec,
    func: Function,
) -> mlua::Result<()> {
    let mut slot = slot.lock().unwrap_or_else(|poison| poison.into_inner());
    if slot.len() >= 64 {
        return Err(mlua::Error::external("too many jobs"));
    }
    if slot.iter().any(|current| current.name == spec.name) {
        return Err(mlua::Error::external(format!(
            "duplicate job {}",
            spec.name
        )));
    }
    let funcs: Table = lua.named_registry_value("mancer_job_fns")?;
    funcs.set(spec.name.clone(), func)?;
    slot.push(spec);
    Ok(())
}

pub(super) struct Opts {
    pub(super) name: String,
    pub(super) catch_up: CatchUp,
    pub(super) overlap: Overlap,
    pub(super) rate: u64,
    pub(super) owner: Owner,
    pub(super) created_by: String,
    pub(super) session: String,
    pub(super) reason: String,
}

pub(super) fn read_opts(lua: &Lua, opts: &Table) -> mlua::Result<Opts> {
    let name = opts.get::<Option<String>>("name")?.unwrap_or_default();
    let catch_up = parse_catch_up(&opts.get::<Option<String>>("catch_up")?.unwrap_or_default())
        .map_err(external)?;
    let overlap = parse_overlap(&opts.get::<Option<String>>("overlap")?.unwrap_or_default())
        .map_err(external)?;
    let rate = match opts.get::<Value>("rate")? {
        Value::Nil => 60,
        Value::Integer(value) => {
            let value = u64::try_from(value).map_err(|_| mlua::Error::external("invalid rate"))?;
            parse_rate(&value.to_string()).map_err(external)?
        }
        Value::String(text) => parse_rate(&text.to_str()?).map_err(external)?,
        _ => return Err(mlua::Error::external("invalid rate")),
    };
    Ok(Opts {
        name,
        catch_up,
        overlap,
        rate,
        owner: owner_of(lua)?,
        created_by: created_by_of(lua)?,
        session: text_of(lua, "mancer_job_session")?,
        reason: text_of(lua, "mancer_job_reason")?,
    })
}

pub(super) fn owner_of(lua: &Lua) -> mlua::Result<Owner> {
    let text = text_of(lua, "mancer_job_owner")?;
    match text.as_str() {
        "agent" => Ok(Owner::Agent),
        _ => Ok(Owner::User),
    }
}

pub(super) fn created_by_of(lua: &Lua) -> mlua::Result<String> {
    text_of(lua, "mancer_job_by")
}

pub(super) fn text_of(lua: &Lua, key: &str) -> mlua::Result<String> {
    let value: Option<String> = lua.named_registry_value(key)?;
    Ok(value.unwrap_or_default())
}

pub(super) fn message_text(session: Option<&SessionAsk>, notes: &[String]) -> String {
    let mut lines = Vec::new();
    if let Some(session) = session
        && !session.prompt.is_empty()
    {
        lines.push(session.prompt.chars().take(500).collect::<String>());
    }
    for note in notes {
        lines.push(note.chars().take(180).collect());
    }
    if lines.is_empty() {
        "ok".to_string()
    } else {
        lines.join("\n")
    }
}

pub(super) fn result_text(session: Option<&SessionAsk>, notes: &[String]) -> String {
    let mut text = match session {
        Some(session) => format!(
            "session agent={} project={} worktree={} prompt={}",
            session.agent,
            session.project,
            session.worktree,
            session.prompt.chars().take(80).collect::<String>()
        ),
        None => "ok".to_string(),
    };
    for note in notes {
        text.push_str(" notify=");
        text.push_str(note);
    }
    text.chars().take(180).collect()
}

pub(super) fn bounded(text: String, max: usize) -> mlua::Result<String> {
    if text.chars().count() > max {
        return Err(mlua::Error::external("job field is too long"));
    }
    Ok(text)
}

pub(super) fn external(error: impl ToString) -> mlua::Error {
    mlua::Error::external(error.to_string())
}
