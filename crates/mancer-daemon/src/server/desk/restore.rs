use super::acp_path::map_acp_lines;
use super::agent::ResumeParts;
use super::resume::{
    map_harn_lines, map_harn_usage, model_fields_async, resume_opened, shown_records,
    slash_commands,
};
use super::*;

pub(super) fn bind_workspace(
    _roster: &Mutex<Roster>,
    name: &str,
    id: &str,
    planned: &crate::review::FreshCheckout,
) {
    let Some(repo) = planned.repo.as_deref() else {
        return;
    };
    if let Some(plan) = planned.pending.as_ref() {
        crate::worktree::note_pending(name, id, repo, plan);
        return;
    }
    if !planned.review_id.is_empty() {
        crate::worktree::remember_thread(&planned.review_id, name, id);
    }
}

pub(super) fn abandon_fresh(planned: &crate::review::FreshCheckout) {
    if !planned.created {
        return;
    }
    let Some(repo) = planned.repo.as_deref() else {
        return;
    };
    let _ = crate::review::abandon(repo, &planned.review_id);
}

pub(super) fn apply_log(
    roster: &Mutex<Roster>,
    agent: &str,
    id: &str,
    value: &mut serde_json::Value,
) {
    let seed: Vec<mancer_protocol::TranscriptLine> = value
        .get("lines")
        .cloned()
        .and_then(|raw| serde_json::from_value(raw).ok())
        .unwrap_or_default();
    let log = agents::logs(roster);
    let _ = log.seed(agent, id, &seed);
    let Ok(view) = log.tail(agent, id, mancer_protocol::MAX_LOG_PAGE) else {
        return;
    };
    if view.records.is_empty() {
        return;
    }
    let records = shown_records(&view.records);
    let Some(obj) = value.as_object_mut() else {
        return;
    };
    if let Ok(lines) = serde_json::to_value(&view.lines) {
        obj.insert("lines".to_string(), lines);
    }
    if let Ok(records) = serde_json::to_value(&records) {
        obj.insert("records".to_string(), records);
    }
    obj.insert("log_seq".to_string(), serde_json::json!(view.head));
}

pub(super) async fn replace_with_empty(
    brain: &Brain,
    name: &str,
    folder: &Path,
    old_id: &str,
) -> Result<(String, String, String, serde_json::Value), String> {
    match brain {
        Brain::Acp { handle, .. } => {
            let deleting = handle.clone();
            let previous = old_id.to_string();
            let _ = tokio::task::spawn_blocking(move || deleting.delete(&previous)).await;
            let (id, preview, updated, _, value) = create_value_async(brain, name, folder).await?;
            Ok((id, preview, updated, value))
        }
        Brain::Harn(session) => {
            let replaced = session.delete_thread(old_id).await.ok().flatten();
            let view = match replaced {
                Some(view) if view.id != old_id && view.lines.is_empty() => view,
                _ => session
                    .open_thread(None)
                    .await
                    .map_err(|error| error.to_string())?,
            };
            let (model, thinking, models, levels) = model_fields_async(brain).await;
            let lines = map_harn_lines(&view.lines);
            let value = serde_json::to_value(resume_opened(
                ResumeParts {
                    name,
                    id: &view.id,
                    folder: &folder.display().to_string(),
                    preview: &view.preview,
                    updated_at: &view.updated_at,
                    model: &model,
                    thinking: &thinking,
                    models: &models,
                    levels: &levels,
                    usage: view.usage.map(map_harn_usage),
                },
                lines,
                Vec::new(),
                Vec::new(),
                "",
                "",
            ))
            .unwrap_or_else(|_| serde_json::json!({}));
            Ok((view.id, view.preview, view.updated_at, value))
        }
    }
}

pub(super) async fn restore_value_async(
    brain: &Brain,
    name: &str,
    stored: &agents::StoredThread,
) -> Result<
    (
        String,
        String,
        String,
        Vec<mancer_protocol::TranscriptLine>,
        serde_json::Value,
    ),
    String,
> {
    let folder = if stored.folder.is_empty() {
        PathBuf::from(".")
    } else {
        PathBuf::from(&stored.folder)
    };
    let (id, preview, updated_at, lines, commands, plan, plan_title, plan_body, usage) = match brain
    {
        Brain::Acp { handle, .. } => {
            let opened = handle
                .open_async(Some(&stored.id), &folder)
                .await
                .map_err(|error| error.to_string())?;
            let loaded = map_acp_lines(&opened.lines);
            let lines = if loaded.is_empty() {
                stored.lines.clone()
            } else {
                loaded
            };
            let preview = if opened.preview.is_empty() {
                stored.preview.clone()
            } else {
                opened.preview
            };
            let updated_at = if opened.updated_at.is_empty() {
                stored.updated_at.clone()
            } else {
                opened.updated_at
            };
            (
                opened.id,
                preview,
                updated_at,
                lines,
                slash_commands(&opened.commands),
                opened.plan,
                opened.plan_title,
                opened.plan_body,
                opened.usage,
            )
        }
        Brain::Harn(session) => {
            let view = session
                .open_thread(Some(&stored.id))
                .await
                .map_err(|error| error.to_string())?;
            let loaded = map_harn_lines(&view.lines);
            let lines = if loaded.is_empty() {
                stored.lines.clone()
            } else {
                loaded
            };
            let preview = if view.preview.is_empty() {
                stored.preview.clone()
            } else {
                view.preview
            };
            let updated_at = if view.updated_at.is_empty() {
                stored.updated_at.clone()
            } else {
                view.updated_at
            };
            (
                view.id,
                preview,
                updated_at,
                lines,
                Vec::new(),
                Vec::new(),
                String::new(),
                String::new(),
                view.usage.map(map_harn_usage),
            )
        }
    };
    let (model, thinking, models, levels) = model_fields_async(brain).await;
    let value = serde_json::to_value(resume_opened(
        ResumeParts {
            name,
            id: &id,
            folder: &stored.folder,
            preview: &preview,
            updated_at: &updated_at,
            model: &model,
            thinking: &thinking,
            models: &models,
            levels: &levels,
            usage,
        },
        lines.clone(),
        commands,
        plan,
        &plan_title,
        &plan_body,
    ))
    .unwrap_or_else(|_| serde_json::json!({}));
    Ok((id, preview, updated_at, lines, value))
}

pub(super) async fn create_value_async(
    brain: &Brain,
    name: &str,
    folder: &Path,
) -> Result<(String, String, String, Option<String>, serde_json::Value), String> {
    match brain {
        Brain::Acp { handle, .. } => {
            let opened = handle
                .open_async(None, folder)
                .await
                .map_err(|error| error.to_string())?;
            let id = opened.id.clone();
            let preview = opened.preview.clone();
            let updated = opened.updated_at.clone();
            let stored_folder = (!opened.folder.is_empty()).then(|| opened.folder.clone());
            let val = acp_opened_json(&opened, name, folder);
            Ok((id, preview, updated, stored_folder, val))
        }
        Brain::Harn(session) => {
            let id = session
                .ensure_thread()
                .await
                .map_err(|error| error.to_string())?;
            let (model, thinking, models, levels) = model_fields_async(brain).await;
            let folder_str = folder.display().to_string();
            let usage = crate::models::context_usage(&model, 0);
            let thread = OpenedThread {
                target: TurnSource::Agent {
                    agent: name.to_string(),
                    thread_id: id.clone(),
                },
                folder: Some(folder_str.clone()),
                title: String::new(),
                updated_at: String::new(),
                model,
                thinking,
                levels,
                models,
                lines: Vec::new(),
                commands: Vec::new(),
                plan: Vec::new(),
                plan_title: String::new(),
                plan_body: String::new(),
                usage,
                records: Vec::new(),
                log_seq: 0,
            };
            let val = serde_json::to_value(&thread).unwrap_or_else(|_| serde_json::json!({}));
            Ok((id, String::new(), String::new(), Some(folder_str), val))
        }
    }
}

pub(in super::super) fn config_set(
    hub: &Arc<Hub>,
    conn_id: ConnId,
    id: u64,
    session: &SessionId,
    roster: &Arc<Mutex<Roster>>,
    section: &str,
    agents: Vec<mancer_protocol::AgentConfig>,
) {
    if let Err((code, message)) = hub.check_session(conn_id, session) {
        hub.send_error(conn_id, Some(id), code, message);
        return;
    }
    if hub.any_turn_busy() {
        hub.send_error(conn_id, Some(id), CODE_TURN, "a turn is already running");
        return;
    }
    if section != "agents" {
        hub.send_error(conn_id, Some(id), CODE_PARAMS, "unknown section");
        return;
    }
    let specs = {
        let guard = lock(roster);
        agents
            .into_iter()
            .map(|agent| {
                let mut kept = guard.spec_of(&agent.name);
                kept.name = agent.name;
                kept.argv = agent.argv;
                kept
            })
            .collect::<Vec<_>>()
    };
    let roster = Arc::clone(roster);
    let worker = Arc::clone(hub);
    tokio::spawn(async move {
        let r_for_install = Arc::clone(&roster);
        let specs_for_install = specs.clone();
        let install_errors = tokio::task::spawn_blocking(move || {
            agents::install_missing(&r_for_install, &specs_for_install)
        })
        .await
        .unwrap_or_default();

        match agents::save(&roster, specs, install_errors).await {
            Ok(views) => {
                let from_cli = lock(&roster).is_from_cli();
                worker.send_result(conn_id, id, &agent_section_views(from_cli, &views));
            }
            Err(message) => worker.send_error(conn_id, Some(id), CODE_TURN, &message),
        }
    });
}

pub(in super::super) fn shown_preview(preview: &str) -> String {
    let preview = mancer_acp::strip_memory(&mancer_acp::strip_system(preview));
    if preview.is_empty() {
        "New thread".to_string()
    } else {
        preview
    }
}
