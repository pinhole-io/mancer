use super::*;

pub(crate) fn attach_plan_document(
    update: &mut AgentUpdate,
    raw_output: Option<&serde_json::Value>,
) {
    let Some(value) = raw_output else {
        return;
    };
    let body = value
        .get("document")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    if body.trim().is_empty() {
        return;
    }
    let title = value
        .get("title")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    let steps = value
        .get("tasks")
        .and_then(serde_json::Value::as_array)
        .map(|tasks| {
            tasks
                .iter()
                .filter_map(|task| {
                    let content = task
                        .get("title")
                        .and_then(serde_json::Value::as_str)
                        .or_else(|| task.get("content").and_then(serde_json::Value::as_str))?
                        .trim()
                        .to_string();
                    if content.is_empty() {
                        return None;
                    }
                    let status = task
                        .get("status")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("pending");
                    Some(mancer_protocol::PlanStep {
                        content,
                        priority: "medium".to_string(),
                        status: status.to_string(),
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    update.plan_title = mancer_protocol::clip_plan_text(title, mancer_protocol::MAX_PLAN_TITLE);
    update.plan_body = mancer_protocol::clip_plan_text(body, mancer_protocol::MAX_PLAN_BODY);
    update.plan = mancer_protocol::PlanStep::bound(steps);
}

pub(crate) fn plan_update(plan: &agent_client_protocol::v1::schema::Plan) -> AgentUpdate {
    let mut update = AgentUpdate::text(UpdateKind::Plan, String::new());
    update.plan = steps_from_entries(&plan.entries);
    update
}

pub(crate) fn steps_from_entries(
    entries: &[agent_client_protocol::v1::schema::PlanEntry],
) -> Vec<mancer_protocol::PlanStep> {
    use agent_client_protocol::v1::schema::{PlanEntryPriority, PlanEntryStatus};
    mancer_protocol::PlanStep::bound(entries.iter().map(|entry| mancer_protocol::PlanStep {
        content: entry.content.clone(),
        priority: match entry.priority {
            PlanEntryPriority::High => "high".to_string(),
            PlanEntryPriority::Low => "low".to_string(),
            _ => "medium".to_string(),
        },
        status: match entry.status {
            PlanEntryStatus::InProgress => "in_progress".to_string(),
            PlanEntryStatus::Completed => "completed".to_string(),
            _ => "pending".to_string(),
        },
    }))
}

pub(crate) fn heading_title(body: &str) -> String {
    body.lines()
        .find_map(|line| line.trim().strip_prefix("# ").map(str::trim))
        .filter(|title| !title.is_empty())
        .unwrap_or("")
        .to_string()
}

pub(crate) fn document_plan(id: &str) -> bool {
    id == "plan-mode" || id.starts_with("plan-mode:")
}

pub(crate) fn checklist_plan(id: &str) -> bool {
    id == "plan" || id.starts_with("plan:")
}

pub(crate) fn plan_operation(
    update: &agent_client_protocol::v1::schema::PlanUpdate,
) -> Option<AgentUpdate> {
    use agent_client_protocol::v1::schema::PlanUpdateContent;
    match &update.plan {
        PlanUpdateContent::Markdown(markdown) => {
            let from_file = markdown.content.trim().is_empty();
            let body = if from_file {
                markdown
                    .path
                    .as_ref()
                    .and_then(|path| read_plan_file(&path.display().to_string()))
                    .unwrap_or_default()
            } else {
                markdown.content.clone()
            };
            markdown_plan_update(&body)
        }
        PlanUpdateContent::Items(items) => {
            let mut mapped = AgentUpdate::text(UpdateKind::Plan, String::new());
            mapped.replace_steps = true;
            mapped.plan = steps_from_entries(&items.entries);
            Some(mapped)
        }
        _ => None,
    }
}

pub(crate) fn markdown_plan_update(body: &str) -> Option<AgentUpdate> {
    let body = mancer_protocol::clip_plan_text(body, mancer_protocol::MAX_PLAN_BODY);
    if body.is_empty() {
        return None;
    }
    let mut mapped = AgentUpdate::text(UpdateKind::Plan, String::new());
    mapped.replace_body = true;
    mapped.plan_title =
        mancer_protocol::clip_plan_text(&heading_title(&body), mancer_protocol::MAX_PLAN_TITLE);
    mapped.plan_body = body;
    Some(mapped)
}

/// A Claude or Cursor plan carried on a tool call.
///
/// A markdown write under a `plans` directory uses that file text. A tool
/// object whose `plan` field is markdown uses that field. Other tools stay quiet.
pub(crate) fn attach_harness_plan(
    update: &mut AgentUpdate,
    raw_input: Option<&serde_json::Value>,
    raw_output: Option<&serde_json::Value>,
    content: &[ToolCallContent],
) {
    if !update.plan_body.is_empty() {
        return;
    }
    let from_json = raw_input
        .and_then(harness_plan_text)
        .or_else(|| raw_output.and_then(harness_plan_text));
    let Some(body) = from_json.or_else(|| plan_from_diffs(content)) else {
        return;
    };
    let Some(mapped) = markdown_plan_update(&body) else {
        return;
    };
    let steps_value = raw_input.or(raw_output);
    update.replace_body = true;
    update.plan_title = mapped.plan_title;
    update.plan_body = mapped.plan_body;
    if update.plan.is_empty()
        && let Some(value) = steps_value
    {
        let steps = task_steps(value);
        if !steps.is_empty() {
            update.replace_steps = true;
            update.plan = steps;
        }
    }
}

pub(crate) fn plan_from_diffs(content: &[ToolCallContent]) -> Option<String> {
    content.iter().find_map(|item| {
        let ToolCallContent::Diff(diff) = item else {
            return None;
        };
        if !is_plan_path(&diff.path.display().to_string()) {
            return None;
        }
        let text = diff.new_text.trim();
        if text.is_empty() {
            None
        } else {
            Some(text.to_string())
        }
    })
}

pub(crate) fn harness_plan_text(value: &serde_json::Value) -> Option<String> {
    let object = value.as_object()?;
    if let Some(plan) = object.get("plan").and_then(serde_json::Value::as_str) {
        let plan = plan.trim();
        if plan.starts_with('#') {
            return Some(plan.to_string());
        }
    }
    let path = ["path", "file_path", "filePath", "planFilePath", "uri"]
        .iter()
        .find_map(|key| object.get(*key).and_then(serde_json::Value::as_str))
        .unwrap_or("");
    if !is_plan_path(path) {
        return None;
    }
    let inline = ["content", "contents", "file_text", "new_string", "newText"]
        .iter()
        .find_map(|key| object.get(*key).and_then(serde_json::Value::as_str))
        .map(str::trim)
        .filter(|text| !text.is_empty());
    if let Some(text) = inline {
        return Some(text.to_string());
    }
    read_plan_file(path)
}

pub(crate) fn task_steps(value: &serde_json::Value) -> Vec<mancer_protocol::PlanStep> {
    let Some(tasks) = value
        .get("todos")
        .or_else(|| value.get("tasks"))
        .and_then(serde_json::Value::as_array)
    else {
        return Vec::new();
    };
    mancer_protocol::PlanStep::bound(tasks.iter().filter_map(|task| {
        let content = task
            .get("content")
            .and_then(serde_json::Value::as_str)
            .or_else(|| task.get("title").and_then(serde_json::Value::as_str))?
            .trim()
            .to_string();
        if content.is_empty() {
            return None;
        }
        let status = task
            .get("status")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("pending");
        Some(mancer_protocol::PlanStep {
            content,
            priority: "medium".to_string(),
            status: status.to_string(),
        })
    }))
}

pub(crate) fn is_plan_path(raw: &str) -> bool {
    let raw = raw.trim();
    let raw = raw.strip_prefix("file://").unwrap_or(raw);
    if raw.is_empty() || raw.contains('\0') {
        return false;
    }
    let path = std::path::Path::new(raw);
    if path
        .components()
        .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return false;
    }
    if path.extension().and_then(|ext| ext.to_str()) != Some("md") {
        return false;
    }
    path.components()
        .any(|component| matches!(component, std::path::Component::Normal(name) if name == "plans"))
}

pub(crate) fn read_plan_file(raw: &str) -> Option<String> {
    let path = plan_file_path(raw)?;
    let file = std::fs::File::open(path).ok()?;
    let mut text = String::new();
    std::io::Read::take(
        file,
        (mancer_protocol::MAX_PLAN_BODY as u64).saturating_add(8),
    )
    .read_to_string(&mut text)
    .ok()?;
    let text = text.trim();
    if text.is_empty() {
        None
    } else {
        Some(text.to_string())
    }
}

/// An absolute plan file under `.claude/plans` or `.cursor/plans`.
pub(crate) fn plan_file_path(raw: &str) -> Option<std::path::PathBuf> {
    let raw = raw.trim();
    let raw = raw.strip_prefix("file://").unwrap_or(raw);
    if raw.is_empty() || raw.contains('\0') {
        return None;
    }
    let path = std::path::Path::new(raw);
    if !path.is_absolute() {
        return None;
    }
    if path
        .components()
        .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return None;
    }
    let text = path.to_string_lossy().replace('\\', "/");
    if !(text.contains("/.claude/plans/") || text.contains("/.cursor/plans/")) {
        return None;
    }
    Some(path.to_path_buf())
}

pub(crate) fn removed_plan(
    removed: &agent_client_protocol::v1::schema::PlanRemoved,
) -> Option<AgentUpdate> {
    let id = removed.plan_id.to_string();
    let mut mapped = AgentUpdate::text(UpdateKind::Plan, String::new());
    if document_plan(&id) {
        mapped.replace_body = true;
        return Some(mapped);
    }
    if checklist_plan(&id) {
        mapped.replace_steps = true;
        return Some(mapped);
    }
    None
}
