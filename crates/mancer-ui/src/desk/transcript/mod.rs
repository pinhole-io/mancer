//! Transcript lines, tool groups, and agent rows.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use gpui::{
    AnyElement, App, Context, Div, Entity, InteractiveElement as _, MouseButton, Role,
    SharedString, StatefulInteractiveElement as _, div, prelude::*, px,
};
use gpui_kit::base::text::Link as TextLink;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::bubble::{Bubble, BubbleVariant};
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::clipboard::Clipboard;
use gpui_kit::component::collapsible::Collapsible;
use gpui_kit::component::marker::{
    Marker, MarkerAlignment, MarkerContent, MarkerIcon, MarkerLoadingStyle,
};
use gpui_kit::component::message::{Message, MessageAlignment, MessageContent};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::text::{TextView, TextViewState, TextViewStyle};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use mancer_protocol::{FileChange, MemoryMarker, PermissionRequest, TurnSource};

use crate::control::icon_button;
use crate::session::safe_browser_url;

use super::Desk;
use super::actions::retry_target;
use super::rail::target_short_label;

mod agent_label;
mod code_image;
mod desk;
mod link;
mod phase;
mod render;
mod render_agent;
mod research;
mod tool;
mod types;

#[cfg(test)]
pub(super) use agent_label::active_action_label;
#[cfg(test)]
use agent_label::ask_user_heading;
pub(super) use agent_label::{
    agent_rows, ask_user_body_is_result, ask_user_view, humanize_agent_name, is_ask_user_title,
    reply_shows_actions, sub_agent_status_label,
};
#[cfg(test)]
pub(super) use code_image::step_list_scroll_limit;
pub(super) use code_image::{is_coordination_card, plain_message_html};
pub(crate) use code_image::{lightbox_target, safe_image_lightbox_url};
#[cfg(test)]
use code_image::{live_feed_lines, step_list_container};
pub(super) use desk::describe;
pub(super) use link::prepare_markdown_links;
pub(crate) use link::safe_text_view_link;
#[cfg(test)]
pub(super) use link::{link_bare_markdown_images, link_code_span_urls};
#[cfg(test)]
use phase::clean_phase_note;
pub(super) use render::render_transcript_row;
use tool::fold_tool_run;
#[cfg(test)]
use tool::tool_card_label;
#[cfg(test)]
pub(super) use tool::tool_text_lines;
pub(super) use tool::{
    clip_preview, memory_mark, parent_tool, tool_body_lines, tool_body_text, tool_section,
    visible_tool_line,
};
#[cfg(test)]
use types::ResearchSummary;
pub(super) use types::{AgentRow, AskUserChoice, AskUserView, TranscriptRow};

#[derive(Clone, Debug)]
pub(super) struct ToolCard {
    pub(super) id: String,
    pub(super) title: String,
    pub(super) input: String,
    pub(super) output: String,
    pub(super) changes: Vec<FileChange>,
}

pub(super) fn plain_tool(title: &str) -> Entry {
    Entry::Tool(ToolCard {
        id: String::new(),
        title: title.to_string(),
        input: String::new(),
        output: String::new(),
        changes: Vec::new(),
    })
}

pub(super) fn has_conversation(lines: &[Entry]) -> bool {
    lines.iter().any(|entry| {
        matches!(
            entry,
            Entry::User(_) | Entry::Reply(_) | Entry::Thinking(_) | Entry::Tool(_)
        )
    })
}

#[derive(Clone, Debug)]
pub(super) enum Entry {
    User(String),
    Note(SharedString),
    Reply(String),
    Thinking(String),
    Tool(ToolCard),
    Memory(MemoryMarker),
}

pub(super) fn append_reply(lines: &mut Vec<Entry>, sending: bool, text: &str) {
    if sending {
        let target = if matches!(lines.last(), Some(Entry::Reply(_))) {
            Some(lines.len() - 1)
        } else {
            active_reply_across_child_steps(lines)
        };
        if let Some(reply_index) = target
            && let Some(Entry::Reply(current)) = lines.get(reply_index)
        {
            // A sub-agent card updates in place, so a new lead reply can follow
            // the previous one with no entry between them.
            let split = starts_new_reply(current, text)
                && turn_has_sub_agent(lines.get(..reply_index).unwrap_or_default());
            if !split && let Some(Entry::Reply(current)) = lines.get_mut(reply_index) {
                current.push_str(text);
                return;
            }
        }
    }
    lines.push(Entry::Reply(text.to_string()));
}

/// True when `current` ends a sentence and `next` opens another one with no
/// whitespace between them. One stream puts a space or newline there.
fn starts_new_reply(current: &str, next: &str) -> bool {
    let ended = current.trim_end_matches(['*', '_', '`', '"', '\'', ')', ']']);
    if !ended.ends_with(['.', '!', '?', '…']) {
        return false;
    }
    let opened = next.trim_start_matches(['*', '_', '`', '#', '"', '\'', '(', '[']);
    opened.chars().next().is_some_and(char::is_uppercase)
}

fn turn_has_sub_agent(lines: &[Entry]) -> bool {
    lines
        .iter()
        .rev()
        .take_while(|entry| !matches!(entry, Entry::User(_)))
        .any(|entry| {
            matches!(entry, Entry::Tool(card)
                if sub_agent_summary_card(card).is_some() || sub_agent_card(card).is_some())
        })
}

/// Find a trailing active reply only when every entry after it is a step from
/// a sub-agent that already owns a card earlier in the same turn and belongs
/// to a wave that is still running.
///
/// Parent tool calls (including coordination cards) and newly spawned
/// sub-agent summary cards always start a fresh reply below them.
fn active_reply_across_child_steps(lines: &[Entry]) -> Option<usize> {
    let mut reply_index = None;
    let mut trailing_agents: Vec<&str> = Vec::new();
    for (index, entry) in lines.iter().enumerate().rev() {
        match entry {
            Entry::Reply(_) => {
                reply_index = Some(index);
                break;
            }
            Entry::Tool(card) => {
                let (agent_id, _, _) = sub_agent_card(card)?;
                if !trailing_agents.contains(&agent_id) {
                    trailing_agents.push(agent_id);
                }
            }
            _ => return None,
        }
    }
    let reply_index = reply_index?;
    if trailing_agents.is_empty() {
        return None;
    }

    let turn_start = lines[..reply_index]
        .iter()
        .rposition(|entry| matches!(entry, Entry::User(_)))
        .map_or(0, |index| index + 1);
    let earlier = &lines[turn_start..reply_index];

    let all_known = trailing_agents.iter().all(|agent_id| {
        earlier.iter().any(|entry| {
            let Entry::Tool(card) = entry else {
                return false;
            };
            sub_agent_summary_card(card).is_some_and(|(id, _)| id == *agent_id)
                || sub_agent_card(card).is_some_and(|(id, _, _)| id == *agent_id)
        })
    });
    if !all_known {
        return None;
    }

    let mut saw_summary = false;
    let mut any_running = false;
    for entry in earlier {
        let Entry::Tool(card) = entry else {
            continue;
        };
        if sub_agent_summary_card(card).is_some() {
            saw_summary = true;
            if card.output.is_empty() {
                any_running = true;
            }
        }
    }
    if saw_summary && !any_running {
        return None;
    }
    Some(reply_index)
}

pub(super) fn append_thinking(lines: &mut Vec<Entry>, sending: bool, text: &str) {
    if sending && let Some(Entry::Thinking(current)) = lines.last_mut() {
        current.push_str(text);
        return;
    }
    lines.push(Entry::Thinking(text.to_string()));
}

pub(super) const TOOL_DELAY: u8 = 2;

pub(super) struct ToolFace {
    pub(super) shown: HashMap<usize, usize>,
    pub(super) wait: Option<(usize, usize, u8)>,
}

impl ToolFace {
    pub(super) fn new() -> Self {
        Self {
            shown: HashMap::new(),
            wait: None,
        }
    }

    pub(super) fn clear(&mut self) {
        self.shown.clear();
        self.wait = None;
    }

    pub(super) fn note(&mut self, group: usize, latest: usize) {
        if let std::collections::hash_map::Entry::Vacant(slot) = self.shown.entry(group) {
            slot.insert(latest);
            return;
        }
        let ticks = self.wait.map(|(_, _, left)| left).unwrap_or(TOOL_DELAY);
        self.wait = Some((group, latest, ticks));
    }

    pub(super) fn settle(&mut self) {
        if let Some((group, target, _)) = self.wait.take() {
            self.shown.insert(group, target);
        }
    }

    pub(super) fn tick(&mut self) -> bool {
        let Some((group, target, ticks)) = self.wait else {
            return false;
        };
        if ticks <= 1 {
            self.shown.insert(group, target);
            self.wait = None;
            return true;
        }
        self.wait = Some((group, target, ticks - 1));
        false
    }

    pub(super) fn label_at(&self, start: usize, len: usize) -> usize {
        if len == 0 {
            return 0;
        }
        let latest = start + len - 1;
        let index = self.shown.get(&start).copied().unwrap_or(latest);
        index.saturating_sub(start).min(len - 1)
    }
}

pub(super) enum Block {
    Line(usize),
    Tools {
        start: usize,
        items: Vec<String>,
    },
    Card(usize),
    SubAgent {
        start: usize,
        agent_id: String,
        name: String,
        summary: Option<usize>,
        cards: Vec<usize>,
    },
}

pub(super) fn tool_group_start(lines: &[Entry]) -> usize {
    let mut index = lines.len();
    while index > 0 && matches!(&lines[index - 1], Entry::Tool(card) if card.id.is_empty()) {
        index -= 1;
    }
    index
}

pub(super) fn transcript_blocks(lines: &[Entry]) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut agent_slots: HashMap<String, usize> = HashMap::new();
    let mut index = 0;
    while index < lines.len() {
        if let Entry::Tool(card) = &lines[index] {
            if card.id.is_empty() {
                let start = index;
                let mut items = vec![card.title.clone()];
                index += 1;
                while index < lines.len() {
                    let Entry::Tool(next) = &lines[index] else {
                        break;
                    };
                    if !next.id.is_empty() {
                        break;
                    }
                    items.push(next.title.clone());
                    index += 1;
                }
                blocks.push(Block::Tools { start, items });
                continue;
            }
            let start = index;
            index += 1;
            while index < lines.len()
                && matches!(&lines[index], Entry::Tool(next) if !next.id.is_empty())
            {
                index += 1;
            }
            fold_tool_run(lines, start, index, &mut blocks, &mut agent_slots);
        } else {
            if matches!(&lines[index], Entry::User(_)) {
                agent_slots.clear();
            }
            blocks.push(Block::Line(index));
            index += 1;
        }
    }
    blocks
}

/// A mirrored child call uses `agent-<agent_id>-<call_id>`.
///
/// The title is `<label>: <action>`. A missing label falls back to `Agent`.
pub(super) fn sub_agent_card(card: &ToolCard) -> Option<(&str, &str, &str)> {
    let rest = card.id.strip_prefix("agent-")?;
    let (agent_id, call_id) = rest.split_once('-')?;
    if agent_id.is_empty() || call_id.is_empty() {
        return None;
    }
    let (name, action) = card
        .title
        .split_once(": ")
        .map(|(name, action)| (name.trim(), action.trim()))
        .filter(|(name, action)| !name.is_empty() && !action.is_empty())
        .unwrap_or(("Agent", card.title.as_str()));
    Some((agent_id, name, action))
}

/// A sub-agent status card uses `agent-<agent_id>` with no call suffix.
pub(super) fn sub_agent_summary_card(card: &ToolCard) -> Option<(&str, &str)> {
    let agent_id = card.id.strip_prefix("agent-")?;
    if agent_id.is_empty() || agent_id.contains('-') {
        return None;
    }
    let name = card.title.trim();
    let name = if name.is_empty() { "Agent" } else { name };
    Some((agent_id, name))
}

#[cfg(test)]
mod tests;
