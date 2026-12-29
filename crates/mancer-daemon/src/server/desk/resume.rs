use super::agent::ResumeParts;
use super::*;

pub(super) async fn resume_value_async(name: &str, live: &agents::LiveRef) -> serde_json::Value {
    let (model, thinking, models, levels) = model_fields_async(&live.brain).await;
    let (preview, updated_at, lines, usage) = transcript_for_resume(live).await;
    let commands = match &*live.brain {
        Brain::Acp { handle, .. } => slash_commands(&handle.commands()),
        Brain::Harn(_) => Vec::new(),
    };
    serde_json::to_value(resume_opened(
        ResumeParts {
            name,
            id: &live.id,
            folder: &live.folder,
            preview: &preview,
            updated_at: &updated_at,
            model: &model,
            thinking: &thinking,
            models: &models,
            levels: &levels,
            usage,
        },
        lines,
        commands,
        Vec::new(),
        "",
        "",
    ))
    .unwrap_or_else(|_| serde_json::json!({}))
}

pub(super) async fn transcript_for_resume(
    live: &agents::LiveRef,
) -> (
    String,
    String,
    Vec<mancer_protocol::TranscriptLine>,
    Option<mancer_protocol::ContextUsage>,
) {
    match &*live.brain {
        Brain::Harn(session) => match session.open_thread(Some(&live.id)).await {
            Ok(view) => {
                let preview = if live.preview.is_empty() {
                    view.preview
                } else {
                    live.preview.clone()
                };
                let updated_at = if live.updated_at.is_empty() {
                    view.updated_at
                } else {
                    live.updated_at.clone()
                };
                (
                    preview,
                    updated_at,
                    map_harn_lines(&view.lines),
                    view.usage.map(map_harn_usage),
                )
            }
            Err(_) => (
                live.preview.clone(),
                live.updated_at.clone(),
                Vec::new(),
                None,
            ),
        },
        Brain::Acp { .. } => (
            live.preview.clone(),
            live.updated_at.clone(),
            live.lines.clone(),
            None,
        ),
    }
}

pub(super) fn map_harn_usage(usage: harn::runtime::ContextUsage) -> mancer_protocol::ContextUsage {
    mancer_protocol::ContextUsage {
        used: usage.used,
        size: usage.size,
        prompt: usage.prompt,
        cached: usage.cached,
    }
}

pub(super) fn map_harn_lines(
    lines: &[harn::runtime::ThreadLine],
) -> Vec<mancer_protocol::TranscriptLine> {
    lines
        .iter()
        .filter_map(|line| {
            let role = match line.kind {
                harn::runtime::LineKind::User => mancer_protocol::LineRole::User,
                harn::runtime::LineKind::Assistant => mancer_protocol::LineRole::Assistant,
                harn::runtime::LineKind::Thinking => mancer_protocol::LineRole::Thinking,
                harn::runtime::LineKind::Tool => mancer_protocol::LineRole::Tool,
            };
            let text = shown_line(role, &line.text);
            if role == mancer_protocol::LineRole::User && text.is_empty() {
                return None;
            }
            Some(mancer_protocol::TranscriptLine { role, text })
        })
        .collect()
}

/// A user line is the typed text. A memory block or a system block stays off the desk.
pub(super) fn shown_line(role: mancer_protocol::LineRole, text: &str) -> String {
    if role == mancer_protocol::LineRole::User {
        mancer_protocol::visible_user_text(text)
    } else {
        text.to_string()
    }
}

pub(super) fn shown_records(
    records: &[mancer_protocol::LogRecord],
) -> Vec<mancer_protocol::LogRecord> {
    records
        .iter()
        .map(|record| {
            let mut record = record.clone();
            if record.kind == mancer_protocol::LogKind::User {
                record.text = mancer_protocol::visible_user_text(&record.text);
            }
            record
        })
        .collect()
}

pub(super) fn follow_slash_commands(hub: &Arc<Hub>, roster: &Mutex<Roster>, name: &str, id: &str) {
    let brain = {
        let roster = lock(roster);
        let Ok((_, brain, _)) = roster.thread_brain(Some(name), id) else {
            return;
        };
        brain
    };
    let Brain::Acp {
        handle,
        thread_slot,
    } = &*brain
    else {
        return;
    };
    let hub = Arc::clone(hub);
    let name = name.to_string();
    let thread_slot = Arc::clone(thread_slot);
    handle.watch_commands(move |commands| {
        if commands.is_empty() {
            return;
        }
        let id = thread_slot
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone();
        if id.is_empty() {
            return;
        }
        hub.send_event(mancer_protocol::ServerNotice::Commands {
            source: TurnSource::Agent {
                agent: name.clone(),
                thread_id: id,
            },
            commands: slash_commands(&commands),
        });
    });
}

pub(super) fn slash_commands(
    commands: &[mancer_acp::AcpCommand],
) -> Vec<mancer_protocol::SlashCommand> {
    commands
        .iter()
        .map(|command| mancer_protocol::SlashCommand {
            name: command.name.clone(),
            description: command.description.clone(),
            hint: command.hint.clone(),
        })
        .collect()
}

pub(super) fn resume_opened(
    parts: ResumeParts<'_>,
    lines: Vec<mancer_protocol::TranscriptLine>,
    commands: Vec<mancer_protocol::SlashCommand>,
    plan: Vec<mancer_protocol::PlanStep>,
    plan_title: &str,
    plan_body: &str,
) -> OpenedThread {
    OpenedThread {
        target: TurnSource::Agent {
            agent: parts.name.to_string(),
            thread_id: parts.id.to_string(),
        },
        folder: (!parts.folder.is_empty()).then(|| parts.folder.to_string()),
        title: shown_preview(parts.preview),
        updated_at: parts.updated_at.to_string(),
        model: parts.model.to_string(),
        thinking: parts.thinking.to_string(),
        levels: parts.levels.to_vec(),
        models: parts.models.to_vec(),
        lines,
        commands,
        plan: mancer_protocol::PlanStep::bound(plan),
        plan_title: mancer_protocol::clip_plan_text(plan_title, mancer_protocol::MAX_PLAN_TITLE),
        plan_body: mancer_protocol::clip_plan_text(plan_body, mancer_protocol::MAX_PLAN_BODY),
        usage: parts
            .usage
            .or_else(|| crate::models::context_usage(parts.model, 0)),
        records: Vec::new(),
        log_seq: 0,
    }
}

pub(super) async fn model_fields_async(
    brain: &Brain,
) -> (String, String, Vec<String>, Vec<String>) {
    match brain {
        Brain::Acp { handle, .. } => match handle.models_async().await {
            Ok(list) => (list.current, list.thinking, list.models, list.levels),
            Err(_) => (String::new(), String::new(), Vec::new(), Vec::new()),
        },
        Brain::Harn(session) => match session.models().await {
            Ok(choices) => (
                choices.current,
                choices.thinking,
                choices.models,
                choices.levels,
            ),
            Err(_) => (String::new(), String::new(), Vec::new(), Vec::new()),
        },
    }
}
