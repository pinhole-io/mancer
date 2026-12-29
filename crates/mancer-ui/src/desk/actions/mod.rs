//! Desk actions for prompts, menus, targets, and side lists.

use std::collections::BTreeMap;

use gpui::{AppContext as _, Context, Entity, Focusable as _, ScrollHandle, Window};
use gpui_kit::component::IndexPath;
use gpui_kit::component::combobox::ComboboxState;
use gpui_kit::component::diff::DiffState;
use gpui_kit::component::input::{InlineToken, InputEvent, InputState, TextareaState};
use gpui_kit::component::message_scroller::MessageScrollerState;
use gpui_kit::component::searchable_list::SearchableVec;
use mancer_protocol::{
    AgentConfig, BotId, BotSummary, Decision, JobList, JobSave, JobStatus, OpenTarget, PromptRule,
    RequestId, RuleApply, ThreadRow, TurnSource, valid_host_folder, valid_job_target,
};

use crate::mention::{active_mention, active_slash, command_matches, step_index};
use crate::session::Link;
use crate::workspace::{CodeEditor, FileTree, TerminalView};

use super::bot_builder::{BotBuilderFields, BotBuilderPane};
use super::schedule::{clock_from, open_job_dialog, open_runs_dialog, when_text};
use super::settings::Pane;
use super::settings::RulePane;
use super::settings::Section;
use super::transcript::{ToolFace, clip_preview, has_conversation};
use super::*;

mod choose_workspace;
mod job_show;
mod link;
mod prompt;
mod question_active;
mod target;
mod voice_suggestion;
mod window;

pub(super) fn saved_agent_names(roster: &[AgentConfig]) -> Vec<String> {
    roster.iter().map(|row| row.name.clone()).collect()
}

pub(super) fn build_new_chat_choices(
    roster: &[AgentConfig],
    bots: &[BotSummary],
) -> Vec<NewChatChoice> {
    let mut choices = vec![NewChatChoice::Chief];
    for bot in bots {
        choices.push(NewChatChoice::Bot {
            bot_id: bot.config.id.clone(),
            name: bot.config.name.clone(),
        });
    }
    for agent in roster {
        choices.push(NewChatChoice::Agent(agent.name.clone()));
    }
    choices
}

pub(super) fn open_target_from_job(agent_spec: &str, session_id: &str) -> OpenTarget {
    if agent_spec == "chief" {
        return OpenTarget::Chief {
            thread_id: Some(session_id.to_string()),
        };
    }
    if let Some(raw_bot) = agent_spec.strip_prefix("bot:")
        && let Ok(bot_id) = BotId::new(raw_bot)
    {
        return OpenTarget::Bot {
            bot_id,
            thread_id: Some(session_id.to_string()),
        };
    }
    let agent = (!agent_spec.is_empty() && agent_spec != "mine").then(|| agent_spec.to_string());
    OpenTarget::Agent {
        agent,
        thread_id: Some(session_id.to_string()),
    }
}

pub(super) fn exact_turn_source(target: &OpenTarget) -> Option<TurnSource> {
    match target {
        OpenTarget::Agent {
            agent: Some(agent),
            thread_id: Some(thread_id),
        } => Some(TurnSource::Agent {
            agent: agent.clone(),
            thread_id: thread_id.clone(),
        }),
        OpenTarget::Bot {
            bot_id,
            thread_id: Some(thread_id),
        } => Some(TurnSource::Bot {
            bot_id: bot_id.clone(),
            thread_id: thread_id.clone(),
        }),
        OpenTarget::Chief {
            thread_id: Some(thread_id),
        } => Some(TurnSource::Chief {
            thread_id: thread_id.clone(),
        }),
        _ => None,
    }
}

fn match_turn_source(
    target: &OpenTarget,
    runs: &HashMap<TurnSource, ActiveRun>,
) -> Option<TurnSource> {
    if let Some(exact) = exact_turn_source(target) {
        return Some(exact);
    }
    match target {
        OpenTarget::Chief { thread_id: None } => runs
            .keys()
            .find(|source| matches!(source, TurnSource::Chief { .. }))
            .cloned(),
        OpenTarget::Bot {
            bot_id,
            thread_id: None,
        } => runs
            .keys()
            .find(|source| matches!(source, TurnSource::Bot { bot_id: id, .. } if id == bot_id))
            .cloned(),
        _ => None,
    }
}

pub(super) fn resolve_folder_for_open(
    target: &OpenTarget,
    explicit_folder: Option<&str>,
    current_folder: Option<&str>,
    default_project: Option<&str>,
    threads: &[ThreadRow],
    seen: &HashMap<TurnSource, SeenThread>,
    bots: &[BotSummary],
) -> Option<String> {
    let clean = |value: Option<&str>| {
        value
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    match target {
        OpenTarget::Chief { .. } => None,
        OpenTarget::Bot { bot_id, .. } => {
            if let Some(explicit) = clean(explicit_folder) {
                return Some(explicit);
            }
            if let Some(exact) = exact_turn_source(target) {
                if let Some(seen_entry) = seen.get(&exact)
                    && let Some(folder) = clean(seen_entry.folder.as_deref())
                {
                    return Some(folder);
                }
                if let Some(row) = threads.iter().find(|row| row.target == exact)
                    && let Some(folder) = clean(row.folder.as_deref())
                {
                    return Some(folder);
                }
            }
            bots.iter()
                .find(|bot| &bot.config.id == bot_id)
                .and_then(|bot| clean(bot.config.project.as_deref()))
        }
        OpenTarget::Agent { .. } => {
            if let Some(explicit) = clean(explicit_folder) {
                return Some(explicit);
            }
            if let Some(exact) = exact_turn_source(target) {
                if let Some(seen_entry) = seen.get(&exact)
                    && let Some(folder) = clean(seen_entry.folder.as_deref())
                {
                    return Some(folder);
                }
                if let Some(row) = threads.iter().find(|row| row.target == exact)
                    && let Some(folder) = clean(row.folder.as_deref())
                {
                    return Some(folder);
                }
            }
            clean(current_folder).or_else(|| clean(default_project))
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum TargetChoice {
    Stay,
    Retarget { retire: Option<TurnSource> },
    Fresh,
}

pub(super) fn target_choice(
    current: Option<&TurnSource>,
    has_messages: bool,
    desired: &OpenTarget,
) -> TargetChoice {
    if has_messages {
        return TargetChoice::Fresh;
    }
    let Some(current) = current else {
        return TargetChoice::Retarget { retire: None };
    };
    let same_kind = match (current, desired) {
        (TurnSource::Chief { .. }, OpenTarget::Chief { .. }) => true,
        (TurnSource::Bot { bot_id: a, .. }, OpenTarget::Bot { bot_id: b, .. }) => a == b,
        (TurnSource::Agent { agent: a, .. }, OpenTarget::Agent { agent: Some(b), .. }) => a == b,
        _ => false,
    };
    if same_kind {
        TargetChoice::Stay
    } else {
        TargetChoice::Retarget {
            retire: Some(current.clone()),
        }
    }
}

pub(super) fn capped_lines(lines: &[Entry]) -> Vec<Entry> {
    const MAX: usize = 256 * 1024;
    let mut total = 0usize;
    let mut start = 0usize;
    for (index, line) in lines.iter().enumerate().rev() {
        total = total.saturating_add(entry_bytes(line));
        if total > MAX {
            start = index.saturating_add(1);
            break;
        }
        start = index;
    }
    lines[start.min(lines.len())..].to_vec()
}

impl Desk {
    pub(super) fn open_rule(
        &mut self,
        rule: &PromptRule,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.rule_pane.open = true;
        self.rule_pane.mode = rule.mode;
        self.rule_pane.origin = rule.id.clone();
        self.rule_pane.editable = rule.editable;
        let extra = match rule.mode {
            RuleApply::Choice => rule.description.clone(),
            RuleApply::Paths => rule.paths.join(", "),
            RuleApply::Always => String::new(),
        };
        self.rule_pane
            .id
            .update(cx, |state, cx| state.set_value(rule.id.clone(), window, cx));
        self.rule_pane
            .extra
            .update(cx, |state, cx| state.set_value(extra, window, cx));
        self.rule_pane.body.update(cx, |state, cx| {
            state.set_value(rule.body.clone(), window, cx)
        });
    }

    pub(super) fn add_rule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.rule_pane.open = true;
        self.rule_pane.mode = RuleApply::Always;
        self.rule_pane.origin.clear();
        self.rule_pane.editable = true;
        self.rule_pane
            .id
            .update(cx, |state, cx| state.set_value(String::new(), window, cx));
        self.rule_pane
            .extra
            .update(cx, |state, cx| state.set_value(String::new(), window, cx));
        self.rule_pane
            .body
            .update(cx, |state, cx| state.set_value(String::new(), window, cx));
    }

    pub(super) fn save_rule(&mut self, cx: &mut Context<Self>) {
        if !self.rule_pane.editable {
            return;
        }
        let id = self.rule_pane.id.read(cx).value().trim().to_string();
        let extra = self.rule_pane.extra.read(cx).value().trim().to_string();
        let body = self.rule_pane.body.read(cx).value().trim().to_string();
        let mode = self.rule_pane.mode;
        let (description, paths) = match mode {
            RuleApply::Choice => (extra, Vec::new()),
            RuleApply::Paths => (
                String::new(),
                extra
                    .split(',')
                    .map(|path| path.trim().to_string())
                    .filter(|path| !path.is_empty())
                    .collect(),
            ),
            RuleApply::Always => (String::new(), Vec::new()),
        };
        let previous = {
            let origin = self.rule_pane.origin.clone();
            if origin.is_empty() || origin == id {
                None
            } else {
                Some(origin)
            }
        };
        self.link.rules_put(
            PromptRule {
                id,
                mode,
                description,
                paths,
                body,
                editable: true,
            },
            previous,
        );
    }

    pub(super) fn remove_rule(&mut self) {
        if !self.rule_pane.editable || self.rule_pane.origin.is_empty() {
            return;
        }
        let id = self.rule_pane.origin.clone();
        self.rule_pane.open = false;
        self.rule_pane.origin.clear();
        self.link.rules_delete(id);
    }
}

fn entry_bytes(line: &Entry) -> usize {
    match line {
        Entry::User(text) | Entry::Reply(text) | Entry::Thinking(text) => text.len(),
        Entry::Note(text) => text.len(),
        Entry::Tool(_) | Entry::Memory(_) => 64,
    }
}

pub(super) fn retry_target(lines: &[Entry], line_index: usize) -> Option<(usize, String, u32)> {
    let (user_line_index, user_text) = match lines.get(line_index)? {
        Entry::User(text) => (line_index, text.clone()),
        Entry::Reply(_) => (0..line_index).rev().find_map(|idx| match lines.get(idx) {
            Some(Entry::User(text)) => Some((idx, text.clone())),
            _ => None,
        })?,
        _ => return None,
    };
    let ordinal = lines[..user_line_index]
        .iter()
        .filter(|entry| matches!(entry, Entry::User(_)))
        .count();
    let ordinal = u32::try_from(ordinal).ok()?;
    Some((user_line_index, user_text, ordinal))
}

#[cfg(test)]
mod tests;
