use super::service::{service_project, settled_service, wrote};
use super::text_optional::{body, optional_text};
use super::*;

pub(super) async fn service_action(parts: &McpParts, args: &Value) -> Result<Value, String> {
    match text(args, "action")?.as_str() {
        "status" => services::run(&parts.services, &parts.lua, ServiceOp::List),
        "logs" => {
            let id = text(args, "id")?;
            services::run(&parts.services, &parts.lua, ServiceOp::Logs(id))
        }
        "start" => {
            let service = text(args, "name")?;
            let project = text(args, "project")?;
            let run = text(args, "run")?;
            let project_path = service_project(&parts.project, &project)?;
            shell_not_denied(&parts.lua, &project_path, &run)?;
            require_named(
                parts.sessions.as_ref(),
                &parts.lua,
                &project_path,
                "services.start",
                &format!("services.start: {run}"),
            )
            .await?;
            let result = services::run(
                &parts.services,
                &parts.lua,
                ServiceOp::Start {
                    session_id: "mcp".to_string(),
                    name: service.clone(),
                    project: project_path.display().to_string(),
                    run,
                },
            );
            let result = match result {
                Ok(started) => {
                    let id = started
                        .get("id")
                        .and_then(Value::as_str)
                        .ok_or_else(|| "start returned no service id".to_string())?;
                    settled_service(parts, id).await
                }
                Err(error) => Err(error),
            };
            wrote(parts, "services.start", &service, result)
        }
        "stop" => {
            let id = text(args, "id")?;
            require_allow(
                parts.sessions.as_ref(),
                &parts.lua,
                &parts.project,
                ToolKind::Execute,
                Some("services.stop"),
                &[],
            )
            .await?;
            wrote(
                parts,
                "services.stop",
                &id,
                services::run(&parts.services, &parts.lua, ServiceOp::Stop(id.clone())),
            )
        }
        "restart" => {
            let id = text(args, "id")?;
            require_allow(
                parts.sessions.as_ref(),
                &parts.lua,
                &parts.project,
                ToolKind::Execute,
                Some("services.restart"),
                &[],
            )
            .await?;
            let result =
                match services::run(&parts.services, &parts.lua, ServiceOp::Restart(id.clone())) {
                    Ok(_) => settled_service(parts, &id).await,
                    Err(error) => Err(error),
                };
            wrote(parts, "services.restart", &id, result)
        }
        "persist" => {
            let id = text(args, "id")?;
            require_allow(
                parts.sessions.as_ref(),
                &parts.lua,
                &parts.project,
                ToolKind::Execute,
                Some("services.persist"),
                &[],
            )
            .await?;
            wrote(
                parts,
                "services.persist",
                &id,
                services::run(&parts.services, &parts.lua, ServiceOp::Persist(id.clone())),
            )
        }
        "delete" => {
            let id = text(args, "id")?;
            require_allow(
                parts.sessions.as_ref(),
                &parts.lua,
                &parts.project,
                ToolKind::Execute,
                Some("services.delete"),
                &[],
            )
            .await?;
            wrote(
                parts,
                "services.delete",
                &id,
                services::run(&parts.services, &parts.lua, ServiceOp::Delete(id.clone())),
            )
        }
        other => Err(format!("unknown action {other}")),
    }
}

pub(super) async fn automation_action(parts: &McpParts, args: &Value) -> Result<Value, String> {
    match text(args, "action")?.as_str() {
        "save" => {
            require_allow(
                parts.sessions.as_ref(),
                &parts.lua,
                &parts.project,
                ToolKind::Execute,
                Some("automations.save"),
                &[],
            )
            .await?;
            let caller = text(args, "agent")?;
            let target = match args.get("target").and_then(Value::as_str) {
                Some(explicit) if !explicit.is_empty() => explicit.to_string(),
                _ => caller.clone(),
            };
            parts.jobs.save_agent(
                &parts.lua,
                &AgentDraft {
                    name: text(args, "name")?,
                    kind: text(args, "kind")?,
                    when: text(args, "when")?,
                    prompt: body(args, "prompt")?,
                    project: text(args, "project")?,
                    agent: caller,
                    target_agent: target,
                    reason: text(args, "reason")?,
                    worktree: flag(args, "worktree")?,
                },
            )?;
            Ok(serde_json::json!({}))
        }
        "remove" => {
            require_allow(
                parts.sessions.as_ref(),
                &parts.lua,
                &parts.project,
                ToolKind::Execute,
                Some("automations.remove"),
                &[],
            )
            .await?;
            let name = text(args, "name")?;
            parts
                .jobs
                .remove_agent(&parts.lua, &name, &text(args, "agent")?)?;
            Ok(serde_json::json!({}))
        }
        "pause" => {
            require_allow(
                parts.sessions.as_ref(),
                &parts.lua,
                &parts.project,
                ToolKind::Execute,
                Some("automations.pause"),
                &[],
            )
            .await?;
            parts.jobs.pause_all();
            parts.jobs.audit("guard.pause", "all", true)?;
            Ok(serde_json::json!({}))
        }
        "resume" => {
            require_allow(
                parts.sessions.as_ref(),
                &parts.lua,
                &parts.project,
                ToolKind::Execute,
                Some("automations.resume"),
                &[],
            )
            .await?;
            parts.jobs.resume_all();
            parts.jobs.audit("guard.resume", "all", true)?;
            Ok(serde_json::json!({}))
        }
        other => Err(format!("unknown action {other}")),
    }
}

pub(super) async fn session_action(parts: &McpParts, args: &Value) -> Result<Value, String> {
    match text(args, "action")?.as_str() {
        "list" => parts.sessions.list_threads().await,
        "open" => parts.sessions.open_thread(Some(text(args, "id")?)).await,
        "prompt" => {
            require_allow(
                parts.sessions.as_ref(),
                &parts.lua,
                &parts.project,
                ToolKind::Execute,
                Some("sessions.prompt"),
                &[],
            )
            .await?;
            let out = parts
                .sessions
                .prompt(&body(args, "text")?, false, false, None)
                .await;
            noted(parts, "sessions.prompt", out)
        }
        "delegate" => {
            require_allow(
                parts.sessions.as_ref(),
                &parts.lua,
                &parts.project,
                ToolKind::Execute,
                Some("sessions.delegate"),
                &[],
            )
            .await?;
            let thread_id = optional_text(args, "thread_id")?;
            let worktree = flag(args, "worktree")?;
            if thread_id.is_some() && worktree {
                return Err("worktree applies only to a new thread".to_string());
            }
            let out = parts
                .sessions
                .prompt(
                    &body(args, "prompt")?,
                    thread_id.is_none(),
                    worktree,
                    thread_id.as_deref(),
                )
                .await;
            noted(parts, "sessions.delegate", out)
        }
        other => Err(format!("unknown action {other}")),
    }
}

pub(super) fn noted(
    parts: &McpParts,
    tool: &str,
    result: Result<Value, String>,
) -> Result<Value, String> {
    let ok = result.is_ok();
    let _ = parts.jobs.audit(tool, "session", ok);
    result
}

/// How long start waits for a service to leave starting or backing off.
pub(super) const START_WAIT: std::time::Duration = std::time::Duration::from_secs(8);

pub(super) const START_LOG_BYTES: usize = 2_000;

pub(super) async fn review_action(parts: &McpParts, args: &Value) -> Result<Value, String> {
    match text(args, "action")?.as_str() {
        "list" => review::run(&parts.project, ReviewOp::List),
        "diff" => {
            if !parts.services.reviews_enabled() {
                return Err("reviews are off".to_string());
            }
            review::run(&parts.project, ReviewOp::Diff(text(args, "id")?))
        }
        "open" => {
            if !parts.services.reviews_enabled() {
                return Err("reviews are off".to_string());
            }
            require_allow(
                parts.sessions.as_ref(),
                &parts.lua,
                &parts.project,
                ToolKind::Execute,
                Some("reviews.open"),
                &[],
            )
            .await?;
            let value = review::run(&parts.project, ReviewOp::Open)?;
            let id = value
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if id.is_empty() {
                return Err("the review did not open".to_string());
            }
            parts.sessions.notify_review(&id);
            let _ = parts.jobs.emit_event(
                &parts.lua,
                "review.opened",
                &mancer_lua::EventPayload {
                    review_id: id.clone(),
                    source: "mcp".to_string(),
                    ..mancer_lua::EventPayload::default()
                },
            );
            wrote(parts, "reviews.open", &id, Ok(value))
        }
        other => Err(format!("unknown action {other}")),
    }
}

pub(super) fn flag(args: &Value, key: &str) -> Result<bool, String> {
    match args.get(key) {
        None => Ok(false),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(format!("invalid {key}")),
    }
}
