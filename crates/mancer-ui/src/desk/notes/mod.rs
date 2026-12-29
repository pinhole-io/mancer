//! Notes and streaming notices that arrive from the daemon.

use base64::Engine;
use gpui::{Context, SharedString};
use mancer_protocol::{
    BotId, BotPresence, BotSummary, ContextUsage, Decision, FileChange, LineRole, LiveViewOpened,
    LogKind, LogRecord, MemoryMarker, OpenTarget, OpenedThread, PermissionRequest, QuestionRequest,
    RequestId, ServerNotice, ServiceStatus, SlashCommand, ThreadRow, TranscriptLine, TurnSource,
    valid_host_folder,
};

use crate::session::{Link, Loaded, Note};

use super::actions::capped_lines;
use super::settings::{Pane, Section};
use super::transcript::{
    ToolCard, ToolFace, append_reply, append_thinking, ask_user_body_is_result, has_conversation,
    is_ask_user_title, plain_tool, tool_group_start,
};
use super::*;

mod adopt;
mod apply;
mod approval_deleted;
mod notice;
mod tool;
mod turn_chunk;

#[cfg(test)]
use adopt::history_entries;
use approval_deleted::is_marker;
#[cfg(test)]
use tool::{apply_service, refresh_reviews, replace_services};

fn store_opened_plan(desk: &mut Desk, target: &TurnSource, opened: &OpenedThread) {
    if opened.plan.is_empty() && opened.plan_body.is_empty() {
        return;
    }
    desk.plans.insert(
        target.clone(),
        ThreadPlan {
            title: opened.plan_title.clone(),
            body: opened.plan_body.clone(),
            steps: opened.plan.clone(),
        },
    );
}

fn store_opened_usage(desk: &mut Desk, target: &TurnSource, opened: &OpenedThread) {
    let Some(usage) = opened.usage else {
        return;
    };
    if usage.size == 0 {
        return;
    }
    desk.usages.insert(target.clone(), usage);
}

struct TurnRouter<'a> {
    thread: &'a mut ThreadPane,
    preview: &'a str,
    model: &'a str,
    thinking: &'a str,
    lines: &'a mut Vec<Entry>,
    tools: &'a mut ToolFace,
    tool_open: &'a mut Option<usize>,
    open_tool: &'a mut Option<String>,
    agent_open: &'a mut Option<(usize, String)>,
    runs: &'a mut HashMap<TurnSource, ActiveRun>,
    approvals: &'a mut BTreeMap<ApprovalKey, PermissionRequest>,
    deciding: &'a mut HashSet<RequestId>,
}

fn save_finished_run(thread: &mut ThreadPane, source: &TurnSource, run: ActiveRun) {
    let existing_model = thread
        .seen
        .get(source)
        .map(|seen| seen.model.clone())
        .unwrap_or_default();
    let existing_thinking = thread
        .seen
        .get(source)
        .map(|seen| seen.thinking.clone())
        .unwrap_or_default();
    let existing_folder = thread
        .seen
        .get(source)
        .and_then(|seen| seen.folder.clone())
        .or_else(|| {
            thread
                .threads
                .iter()
                .find(|row| &row.target == source)
                .and_then(|row| row.folder.clone())
        });
    thread.seen.insert(
        source.clone(),
        SeenThread {
            title: run.title,
            model: existing_model,
            thinking: existing_thinking,
            folder: existing_folder,
            lines: capped_lines(&run.lines),
        },
    );
}

fn push_delegated_prompt(lines: &mut Vec<Entry>, text: &str) {
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    if let Some(Entry::User(existing)) = lines.last()
        && existing == text
    {
        return;
    }
    lines.push(Entry::User(text.to_string()));
}

fn trim_active_lines(
    lines: &mut Vec<Entry>,
    tools: &mut ToolFace,
    tool_open: &mut Option<usize>,
    open_tool: &mut Option<String>,
    agent_open: &mut Option<(usize, String)>,
) {
    if lines.len() > 400 {
        let extra = lines.len() - 400;
        lines.drain(0..extra);
        tools.clear();
        *tool_open = None;
        *open_tool = None;
        *agent_open = None;
    }
}

fn trim_entry_vec(lines: &mut Vec<Entry>, tools: &mut ToolFace) {
    if lines.len() > 400 {
        let extra = lines.len() - 400;
        lines.drain(0..extra);
        tools.clear();
    }
}

fn push_tool_entry(
    lines: &mut Vec<Entry>,
    tools: &mut ToolFace,
    id: String,
    title: String,
    input: String,
    output: String,
    changes: Vec<FileChange>,
) {
    if !id.is_empty() {
        for entry in lines.iter_mut().rev() {
            let Entry::Tool(card) = entry else {
                continue;
            };
            if card.id != id {
                continue;
            }
            if !title.is_empty() {
                card.title = title;
            }
            if !input.is_empty() {
                card.input = input;
            }
            if !output.is_empty() {
                card.output = output;
            }
            if !changes.is_empty() {
                card.changes = changes;
            }
            return;
        }
    }
    let group = tool_group_start(lines);
    let titled = if title.is_empty() { id.clone() } else { title };
    lines.push(Entry::Tool(ToolCard {
        id: id.clone(),
        title: titled,
        input,
        output,
        changes,
    }));
    if id.is_empty() {
        let latest = lines.len() - 1;
        tools.note(group, latest);
    }
}

fn default_title_for(target: &TurnSource, bots: &[BotSummary]) -> String {
    match target {
        TurnSource::Chief { .. } => "Chief".to_string(),
        TurnSource::Bot { bot_id, .. } => bots
            .iter()
            .find(|bot| &bot.config.id == bot_id)
            .map(|bot| {
                if bot.config.name.is_empty() {
                    format!("bot:{bot_id}")
                } else {
                    bot.config.name.clone()
                }
            })
            .unwrap_or_else(|| format!("bot:{bot_id}")),
        TurnSource::Agent { .. } => "New thread".to_string(),
    }
}

fn resolve_opened_folder(
    target: &TurnSource,
    opened_folder: Option<&str>,
    default_project: Option<&str>,
    bots: &[BotSummary],
) -> Option<String> {
    let clean = |value: Option<&str>| {
        value
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    match target {
        TurnSource::Chief { .. } => None,
        TurnSource::Bot { bot_id, .. } => clean(opened_folder).or_else(|| {
            bots.iter()
                .find(|bot| &bot.config.id == bot_id)
                .and_then(|bot| clean(bot.config.project.as_deref()))
        }),
        TurnSource::Agent { .. } => clean(opened_folder).or_else(|| clean(default_project)),
    }
}

pub(super) fn sync_bots_and_takeovers(
    bots: &mut Vec<BotSummary>,
    takeovers: &mut BTreeMap<BotId, TakeoverState>,
    incoming: Vec<BotSummary>,
) {
    *bots = incoming;
    let mut active_ids = HashSet::new();
    for bot in bots.iter() {
        if let BotPresence::HumanTakeover { view_url, reason } = &bot.presence {
            active_ids.insert(bot.config.id.clone());
            let entry = takeovers
                .entry(bot.config.id.clone())
                .or_insert_with(|| TakeoverState {
                    bot_id: bot.config.id.clone(),
                    thread_id: None,
                    reason: reason.clone(),
                    view_url: view_url.clone(),
                    ws_url: None,
                });
            if !reason.is_empty() {
                entry.reason = reason.clone();
            }
            if !view_url.is_empty() {
                entry.view_url = view_url.clone();
            }
        }
    }
    takeovers.retain(|bot_id, _| active_ids.contains(bot_id));
}

pub(super) fn upsert_bot(
    bots: &mut Vec<BotSummary>,
    takeovers: &mut BTreeMap<BotId, TakeoverState>,
    bot: BotSummary,
) {
    let bot_id = bot.config.id.clone();
    match &bot.presence {
        BotPresence::HumanTakeover { view_url, reason } => {
            let entry = takeovers
                .entry(bot_id.clone())
                .or_insert_with(|| TakeoverState {
                    bot_id: bot_id.clone(),
                    thread_id: None,
                    reason: reason.clone(),
                    view_url: view_url.clone(),
                    ws_url: None,
                });
            if !reason.is_empty() {
                entry.reason = reason.clone();
            }
            if !view_url.is_empty() {
                entry.view_url = view_url.clone();
            }
        }
        _ => {
            takeovers.remove(&bot_id);
        }
    }
    if let Some(existing) = bots.iter_mut().find(|row| row.config.id == bot_id) {
        *existing = bot;
    } else {
        bots.push(bot);
    }
}

pub(super) fn record_takeover_requested(
    bots: &mut [BotSummary],
    takeovers: &mut BTreeMap<BotId, TakeoverState>,
    bot_id: BotId,
    thread_id: String,
    reason: String,
    view_url: String,
    ws_url: String,
) {
    if let Some(bot) = bots.iter_mut().find(|row| row.config.id == bot_id) {
        bot.presence = BotPresence::HumanTakeover {
            view_url: view_url.clone(),
            reason: reason.clone(),
        };
    }
    takeovers.insert(
        bot_id.clone(),
        TakeoverState {
            bot_id,
            thread_id: (!thread_id.is_empty()).then_some(thread_id),
            reason,
            view_url,
            ws_url: (!ws_url.is_empty()).then_some(ws_url),
        },
    );
}

fn keep_titles(current: &[ThreadRow], incoming: Vec<ThreadRow>) -> Vec<ThreadRow> {
    let rows: Vec<ThreadRow> = incoming
        .into_iter()
        .map(|mut row| {
            if !real_title(&row.title)
                && let Some(old) = current.iter().find(|old| old.target == row.target)
                && real_title(&old.title)
            {
                row.title = old.title.clone();
            }
            if row.folder.as_deref().unwrap_or("").is_empty()
                && let Some(old) = current.iter().find(|old| old.target == row.target)
                && old
                    .folder
                    .as_deref()
                    .is_some_and(|folder| !folder.is_empty())
            {
                row.folder = old.folder.clone();
            }
            row
        })
        .collect();
    let mut held = Vec::new();
    for old in current {
        if rows.iter().any(|row| row.target == old.target) {
            continue;
        }
        if old.updated_at.is_empty() {
            held.push(old.clone());
        }
    }
    held.extend(rows);
    held
}

fn real_title(title: &str) -> bool {
    let title = title.trim();
    !title.is_empty() && title != "New thread" && !is_marker(title)
}

#[cfg(test)]
mod tests;
