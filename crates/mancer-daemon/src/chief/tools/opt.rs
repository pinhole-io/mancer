use super::*;

pub(in super::super) async fn require_chief_approval(
    ctx: &ChiefToolContext,
    action: &str,
    title: &str,
    folder: &Path,
    input: &Value,
) -> Result<(), String> {
    let spec = ApprovalSpec {
        source: RequestSource::Chief {
            thread_id: ctx.thread_id.clone(),
        },
        kind: ToolKind::Execute,
        title: title.to_string(),
        command: Some(action.to_string()),
        path: None,
        project: Some(folder.display().to_string()),
        resource: None,
        input: serde_json::to_string(input).unwrap_or_default(),
        requires_human: false,
    };
    match evaluate_approval_async(&ctx.lua, &ctx.hub, folder, spec).await {
        Decision::Allow | Decision::AllowAlways => Ok(()),
        Decision::Deny => Err("permission required".to_string()),
    }
}

pub(super) fn shell_not_denied(lua: &Runtime, project: &Path, run: &str) -> Result<(), String> {
    let _ = lua.reload_if_changed();
    match lua
        .decide_query(mancer_lua::DecideQuery {
            kind: ToolKind::Execute,
            command: Some(run.to_string()),
            paths: Vec::new(),
            project: project.to_path_buf(),
            agent: None,
            bot_id: None,
            source: mancer_lua::PermissionSource::Chief,
            tool: None,
        })
        .map_err(|err| err.to_string())?
    {
        Outcome::Deny => Err("permission required".to_string()),
        Outcome::Allow | Outcome::Ask => Ok(()),
    }
}

pub(super) fn parse_bot_id(args: &Value) -> Result<BotId, String> {
    let raw = req_str(
        args,
        "bot_id",
        "lowercase slug of 1-32 chars [a-z0-9-], excluding chief/owner/mine",
    )?;
    BotId::new(raw).map_err(|err| {
        format!(
            "invalid `bot_id`: {err} (expected 1-32 chars of lowercase a-z, 0-9, and '-', excluding chief/owner/mine)"
        )
    })
}

pub(super) fn delegate_key(args: &Value) -> Result<DelegateKey, String> {
    let prompt = req_body(args, "prompt")?;
    let thread_id = match args.get("thread_id") {
        None | Some(Value::Null) => None,
        Some(Value::String(value)) => {
            let trimmed = value.trim();
            if trimmed.is_empty() || trimmed.contains(['\n', '\r', '\0']) {
                return Err("invalid `thread_id`".to_string());
            }
            Some(trimmed.to_string())
        }
        Some(_) => return Err("invalid `thread_id` (expected string)".to_string()),
    };
    let agent = match args.get("agent") {
        None | Some(Value::Null) => None,
        Some(Value::String(value)) => {
            let name = value.trim();
            if !mancer_protocol::valid_agent_name(name)
                || matches!(name, "owner" | "chief" | "mine")
            {
                return Err("invalid `agent`".to_string());
            }
            Some(name.to_string())
        }
        Some(_) => return Err("invalid `agent`".to_string()),
    };
    let worktree = opt_bool(args, "worktree")?;
    if thread_id.is_some() && worktree {
        return Err("worktree applies only to a new thread".to_string());
    }
    if thread_id.is_some() && agent.is_some() {
        return Err("agent applies only to a new thread".to_string());
    }
    Ok(DelegateKey {
        prompt,
        agent,
        thread_id,
        worktree,
    })
}

pub(super) fn review_root(ctx: &ChiefToolContext, args: &Value) -> Result<PathBuf, String> {
    match opt_str(args, "folder") {
        Some(raw) if valid_host_folder(&raw) => Ok(PathBuf::from(raw)),
        Some(raw) => Err(format!(
            "invalid `folder` '{raw}': expected an existing non-root directory path"
        )),
        None => Ok(ctx.folder.clone()),
    }
}

pub(super) fn plan_text(args: &Value, key: &str, max: usize) -> Result<String, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(value)) if !value.contains('\0') => {
            Ok(mancer_protocol::clip_plan_text(value, max))
        }
        Some(_) => Err("plan text is invalid".to_string()),
    }
}

pub(super) fn plan_steps(args: &Value) -> Result<Vec<PlanStep>, String> {
    let Some(raw) = args.get("steps") else {
        return Ok(Vec::new());
    };
    if raw.is_null() {
        return Ok(Vec::new());
    }
    let Some(items) = raw.as_array() else {
        return Err("plan text is invalid".to_string());
    };
    let mut steps = Vec::new();
    for item in items {
        let Some(content) = item.get("content").and_then(Value::as_str) else {
            return Err("plan text is invalid".to_string());
        };
        let content = content.trim();
        if content.is_empty() {
            continue;
        }
        let priority = item.get("priority").and_then(Value::as_str).unwrap_or("");
        let status = item.get("status").and_then(Value::as_str).unwrap_or("");
        if content.contains('\0') || priority.contains('\0') || status.contains('\0') {
            return Err("plan text is invalid".to_string());
        }
        steps.push(PlanStep {
            content: content.to_string(),
            priority: priority.to_string(),
            status: status.to_string(),
        });
    }
    Ok(PlanStep::bound(steps))
}

pub(in super::super) fn req_str(args: &Value, key: &str, expected: &str) -> Result<String, String> {
    let Some(val) = args.get(key).and_then(Value::as_str) else {
        return Err(format!(
            "missing required string field `{key}` ({expected})"
        ));
    };
    if val.is_empty() || val.contains(['\n', '\r', '\0']) {
        return Err(format!("invalid `{key}` ({expected})"));
    }
    Ok(val.to_string())
}

pub(in super::super) fn opt_str(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|val| !val.is_empty() && !val.contains(['\n', '\r', '\0']))
        .map(str::to_string)
}

pub(super) fn req_body(args: &Value, key: &str) -> Result<String, String> {
    let Some(val) = args.get(key).and_then(Value::as_str) else {
        return Err(format!("missing required string field `{key}`"));
    };
    if val.is_empty() || val.len() > 8_192 || val.contains('\0') {
        return Err(format!("invalid `{key}` (must be 1-8192 non-null bytes)"));
    }
    Ok(val.to_string())
}

pub(super) fn opt_body(args: &Value, key: &str) -> Result<Option<String>, String> {
    let Some(raw) = args.get(key) else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    let Some(val) = raw.as_str() else {
        return Err(format!("invalid `{key}` (expected string)"));
    };
    if val.len() > 8_192 || val.contains('\0') {
        return Err(format!(
            "invalid `{key}` (must be at most 8192 non-null bytes)"
        ));
    }
    let trimmed = val.trim();
    if trimmed.is_empty() {
        Ok(None)
    } else {
        Ok(Some(trimmed.to_string()))
    }
}

pub(in super::super) fn opt_bool(args: &Value, key: &str) -> Result<bool, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(val)) => Ok(*val),
        Some(_) => Err(format!("invalid `{key}` (expected boolean)")),
    }
}
