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
        if let Some(Entry::Reply(current)) = lines.last_mut() {
            current.push_str(text);
            return;
        }
        if let Some(reply_index) = active_reply_across_child_steps(lines)
            && let Some(Entry::Reply(current)) = lines.get_mut(reply_index)
        {
            current.push_str(text);
            return;
        }
    }
    lines.push(Entry::Reply(text.to_string()));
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

fn fold_tool_run(
    lines: &[Entry],
    start: usize,
    end: usize,
    blocks: &mut Vec<Block>,
    slots: &mut HashMap<String, usize>,
) {
    for (offset, entry) in lines[start..end].iter().enumerate() {
        let index = start + offset;
        let Entry::Tool(card) = entry else {
            continue;
        };
        if let Some((agent_id, name)) = sub_agent_summary_card(card) {
            if let Some(&slot) = slots.get(agent_id) {
                if let Some(Block::SubAgent {
                    name: stored,
                    summary,
                    ..
                }) = blocks.get_mut(slot)
                {
                    *summary = Some(index);
                    if stored == "Agent" && name != "Agent" {
                        *stored = name.to_string();
                    }
                }
                continue;
            }
            slots.insert(agent_id.to_string(), blocks.len());
            blocks.push(Block::SubAgent {
                start: index,
                agent_id: agent_id.to_string(),
                name: name.to_string(),
                summary: Some(index),
                cards: Vec::new(),
            });
            continue;
        }
        if let Some((agent_id, name, _)) = sub_agent_card(card) {
            if let Some(&slot) = slots.get(agent_id) {
                if let Some(Block::SubAgent {
                    name: stored,
                    cards,
                    ..
                }) = blocks.get_mut(slot)
                {
                    cards.push(index);
                    if stored == "Agent" && name != "Agent" {
                        *stored = name.to_string();
                    }
                }
                continue;
            }
            slots.insert(agent_id.to_string(), blocks.len());
            blocks.push(Block::SubAgent {
                start: index,
                agent_id: agent_id.to_string(),
                name: name.to_string(),
                summary: None,
                cards: vec![index],
            });
            continue;
        }
        if is_coordination_card(&card.title) {
            continue;
        }
        blocks.push(Block::Card(index));
    }
}

fn agent_tool_card(card: &ToolCard) -> ToolCard {
    let mut shown = card.clone();
    if let Some((_, _, action)) = sub_agent_card(card) {
        shown.title = action.to_string();
    }
    shown
}

/// Turn slug-like labels (`review-core`) into readable titles (`Review core`).
pub(super) fn humanize_agent_name(name: &str) -> String {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.contains(char::is_whitespace)
        || trimmed.contains('.')
        || trimmed.contains('/')
        || (!trimmed.contains('-') && !trimmed.contains('_'))
        || trimmed.chars().any(char::is_uppercase)
    {
        return trimmed.to_string();
    }
    let spaced: String = trimmed
        .split(['-', '_'])
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let mut chars = spaced.chars();
    let Some(first) = chars.next() else {
        return trimmed.to_string();
    };
    let mut out = first.to_uppercase().to_string();
    out.push_str(chars.as_str());
    out
}

/// Phrase a running tool title naturally (`Read state.rs` -> `Reading state.rs`).
pub(super) fn active_action_label(title: &str) -> String {
    const VERBS: &[(&str, &str)] = &[
        ("Read ", "Reading "),
        ("Write ", "Writing "),
        ("Edit ", "Editing "),
        ("Delete ", "Deleting "),
        ("List ", "Listing "),
        ("Search ", "Searching "),
        ("Run ", "Running "),
        ("Fetch ", "Fetching "),
        ("Update ", "Updating "),
    ];
    for (prefix, active) in VERBS {
        if let Some(rest) = title.strip_prefix(prefix) {
            return format!("{active}{rest}");
        }
    }
    title.to_string()
}

fn is_sub_agent_fault(text: &str) -> bool {
    text.starts_with("Failed") || text.starts_with("Cancelled") || text.starts_with("Interrupted")
}

/// One short human status line for a sub-agent row.
pub(super) fn sub_agent_status_label(
    active: bool,
    finished: bool,
    summary_output: &str,
    cards: &[ToolCard],
) -> String {
    if active {
        return cards
            .last()
            .map(|card| clip_preview(&active_action_label(&card.title)))
            .unwrap_or_else(|| "Starting...".to_string());
    }
    if finished {
        if let Some(fault) = summary_output
            .lines()
            .map(str::trim)
            .find(|line| is_sub_agent_fault(line))
        {
            return clip_preview(fault);
        }
        return "Done".to_string();
    }
    cards
        .last()
        .map(|card| clip_preview(&card.title))
        .unwrap_or_else(|| "Working...".to_string())
}

#[derive(Clone, Debug)]
pub(super) struct AgentRow {
    pub(super) name: String,
    pub(super) summary: String,
    pub(super) tools: Vec<String>,
}

pub(super) fn agent_rows(items: &[String], fallback: &str) -> Vec<AgentRow> {
    let mut rows = Vec::new();
    for text in items {
        let shown = visible_tool_line(text);
        if shown.is_empty() {
            continue;
        }
        if let Some(names) = shown
            .strip_prefix("Spawn: ")
            .or_else(|| shown.strip_prefix("Started "))
        {
            note_agent(&mut rows, fallback, &shown, &shown);
            for name in names.split(", ") {
                let name = name.trim();
                if !name.is_empty() {
                    note_new_agent(&mut rows, name);
                }
            }
        } else if parent_tool(&shown) {
            note_agent(&mut rows, fallback, &shown, &shown);
        } else if let Some((name, action)) = shown.split_once(": ") {
            let name = name.trim();
            let action = action.trim();
            if !name.is_empty() && !action.is_empty() {
                note_agent(&mut rows, name, action, &shown);
            } else {
                note_agent(&mut rows, fallback, &shown, &shown);
            }
        } else {
            note_agent(&mut rows, fallback, &shown, &shown);
        }
    }
    rows
}

/// One offered answer on an `ask_user` card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AskUserChoice {
    pub(super) value: String,
    pub(super) label: String,
}

/// Prompt, choices, and the answer stored on an `ask_user` tool card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AskUserView {
    pub(super) prompt: String,
    pub(super) choices: Vec<AskUserChoice>,
    pub(super) selected_value: Option<String>,
    pub(super) answer: Option<String>,
    pub(super) cancelled: bool,
}

impl AskUserView {
    fn answer_label(&self) -> Option<String> {
        if self.cancelled {
            return Some("Cancelled".to_string());
        }
        self.answer.clone()
    }

    fn choice_selected(&self, choice: &AskUserChoice) -> bool {
        self.selected_value.as_deref() == Some(choice.value.as_str())
    }
}

pub(super) fn is_ask_user_title(title: &str) -> bool {
    title == "ask_user"
}

/// True when a stored `ask_user` body is the tool result.
pub(super) fn ask_user_body_is_result(body: &str) -> bool {
    let trimmed = body.trim();
    if trimmed == "input cancelled" || trimmed == "input unavailable" {
        return true;
    }
    let Some(value) = first_json_object(trimmed) else {
        return false;
    };
    value.get("ok").is_some()
        || (value.get("value").is_some()
            && value.get("prompt").is_none()
            && value.get("options").is_none())
}

/// Read the prompt, the choices, and the answer from an `ask_user` card.
pub(super) fn ask_user_view(card: &ToolCard) -> Option<AskUserView> {
    if !is_ask_user_title(&card.title) {
        return None;
    }
    let input = first_json_object(&card.input).or_else(|| {
        first_json_object(&card.output)
            .filter(|value| value.get("prompt").is_some() || value.get("options").is_some())
    });
    let output_text = card.output.trim();
    let output = first_json_object(output_text);
    let cancelled = output_text == "input cancelled"
        || output_text == "input unavailable"
        || output
            .as_ref()
            .and_then(|value| value.get("ok"))
            .and_then(serde_json::Value::as_bool)
            == Some(false);
    let kind = input
        .as_ref()
        .and_then(|value| json_string(value, "kind"))
        .or_else(|| output.as_ref().and_then(|value| json_string(value, "kind")))
        .unwrap_or_default();
    let prompt = input
        .as_ref()
        .and_then(|value| json_string(value, "prompt"))
        .filter(|prompt| prompt != "[REDACTED]")
        .unwrap_or_default();
    let mut choices = input.as_ref().map(ask_user_choices).unwrap_or_default();
    if choices.is_empty() && kind == "boolean" {
        choices = vec![
            AskUserChoice {
                value: "true".to_string(),
                label: "Yes".to_string(),
            },
            AskUserChoice {
                value: "false".to_string(),
                label: "No".to_string(),
            },
        ];
    }
    let selected_value = output.as_ref().and_then(ask_user_selected_value);
    let answer = if cancelled {
        None
    } else {
        selected_value.as_ref().map(|value| {
            choices
                .iter()
                .find(|choice| choice.value == *value)
                .map(|choice| choice.label.clone())
                .unwrap_or_else(|| value.clone())
        })
    };
    if prompt.is_empty() && choices.is_empty() && answer.is_none() && !cancelled {
        return None;
    }
    Some(AskUserView {
        prompt,
        choices,
        selected_value,
        answer,
        cancelled,
    })
}

fn ask_user_choices(input: &serde_json::Value) -> Vec<AskUserChoice> {
    let Some(options) = input.get("options").and_then(serde_json::Value::as_array) else {
        return Vec::new();
    };
    options
        .iter()
        .filter_map(|option| {
            let value = json_string(option, "value")?;
            let label = json_string(option, "label").unwrap_or_else(|| value.clone());
            Some(AskUserChoice { value, label })
        })
        .collect()
}

fn ask_user_selected_value(output: &serde_json::Value) -> Option<String> {
    let value = output.get("value")?;
    if let Some(text) = value.as_str() {
        return Some(text.to_string());
    }
    if let Some(flag) = value.as_bool() {
        return Some(flag.to_string());
    }
    None
}

fn json_string(value: &serde_json::Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(ToString::to_string)
}

fn first_json_object(text: &str) -> Option<serde_json::Value> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) {
        return value.is_object().then_some(value);
    }
    let start = trimmed.find('{')?;
    let chars: Vec<char> = trimmed[start..].chars().collect();
    let end = code_group_end(&chars, 0, '}')?;
    let slice: String = chars[..=end].iter().collect();
    serde_json::from_str(&slice).ok()
}

fn ask_user_heading(card: &ToolCard, view: &AskUserView) -> String {
    if view.prompt.is_empty() {
        card.title.clone()
    } else {
        view.prompt.clone()
    }
}

fn render_ask_user_card(card: &ToolCard, view: &AskUserView, active: bool, cx: &App) -> AnyElement {
    let mut column = v_flex().w_full().min_w_0().max_w_full().gap_1().child(
        h_flex()
            .w_full()
            .min_w_0()
            .max_w_full()
            .py_0p5()
            .gap_1p5()
            .items_center()
            .text_sm()
            .text_color(cx.theme().foreground)
            .when(active, |row| {
                row.child(Spinner::new().xsmall().color(cx.theme().ring))
            })
            .child(div().flex_1().min_w_0().child(ask_user_heading(card, view))),
    );
    if !view.choices.is_empty() {
        let mut rows = v_flex().w_full().gap_1();
        for (index, choice) in view.choices.iter().enumerate() {
            let selected = view.choice_selected(choice);
            rows = rows.child(
                h_flex()
                    .id(SharedString::from(format!(
                        "ask-user-choice-{}-{index}",
                        card.id
                    )))
                    .w_full()
                    .min_w_0()
                    .px_2()
                    .py_1p5()
                    .gap_2()
                    .items_center()
                    .rounded(cx.theme().radius)
                    .border_1()
                    .border_color(if selected {
                        cx.theme().foreground
                    } else {
                        cx.theme().border
                    })
                    .bg(if selected {
                        cx.theme().secondary
                    } else {
                        cx.theme().background
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .text_color(if selected {
                                cx.theme().foreground
                            } else {
                                cx.theme().muted_foreground
                            })
                            .child(choice.label.clone()),
                    )
                    .when(selected, |row| {
                        row.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().foreground)
                                .child("Selected"),
                        )
                    }),
            );
        }
        column = column.child(rows);
    } else if let Some(answer) = &view.answer {
        column = column.child(
            div()
                .w_full()
                .min_w_0()
                .px_2()
                .py_1p5()
                .rounded(cx.theme().radius)
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().secondary)
                .text_sm()
                .text_color(cx.theme().foreground)
                .child(answer.clone()),
        );
    }
    if view.cancelled {
        column = column.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("Cancelled"),
        );
    }
    column.into_any_element()
}

/// Drop JSON objects and arrays so a tool row stays a sentence.
pub(super) fn visible_tool_line(text: &str) -> String {
    let stripped = strip_code_groups(text);
    let mut out = String::new();
    let mut pending_space = false;
    for ch in stripped.chars() {
        if ch.is_whitespace() {
            pending_space = !out.is_empty();
            continue;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
        }
        out.push(ch);
    }
    out.trim_matches(|ch: char| matches!(ch, ',' | ':' | ';'))
        .trim()
        .to_string()
}

fn strip_code_groups(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut index = 0;
    while index < chars.len() {
        let end = match chars[index] {
            '{' => Some('}'),
            '[' => Some(']'),
            _ => None,
        };
        if let Some(end) = end {
            if let Some(close) = code_group_end(&chars, index, end) {
                index = close + 1;
                continue;
            }
            break;
        }
        out.push(chars[index]);
        index += 1;
    }
    out
}

fn code_group_end(chars: &[char], open: usize, end: char) -> Option<usize> {
    let mut depth = 1usize;
    let mut in_string = false;
    let mut escape = false;
    let mut index = open + 1;
    while index < chars.len() {
        let ch = chars[index];
        if in_string {
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == '"' {
                in_string = false;
            }
            index += 1;
            continue;
        }
        match ch {
            '"' => in_string = true,
            '{' | '[' => depth += 1,
            '}' | ']' => {
                depth -= 1;
                if depth == 0 {
                    return (ch == end).then_some(index);
                }
            }
            _ => {}
        }
        index += 1;
    }
    None
}

pub(super) fn is_coordination_card(title: &str) -> bool {
    let shown = visible_tool_line(title);
    parent_tool(&shown) || shown.starts_with("Spawn: ") || shown.starts_with("Started ")
}

pub(super) fn parent_tool(text: &str) -> bool {
    matches!(
        text,
        "List agents"
            | "Wait for agents"
            | "Agent status"
            | "Agent log"
            | "Cancel agent"
            | "Agents"
            | "Spawn agents"
            | "Starting agents"
            | "Waiting for agents"
            | "Checking agents"
            | "Checking agent"
            | "Cancelling agent"
            | "Reading agent log"
            | "Agent plan"
    )
}

pub(super) fn note_agent(rows: &mut Vec<AgentRow>, name: &str, summary: &str, tool: &str) {
    if let Some(row) = rows.iter_mut().find(|row| row.name == name) {
        row.summary = summary.to_string();
        row.tools.push(tool.to_string());
        return;
    }
    rows.push(AgentRow {
        name: name.to_string(),
        summary: summary.to_string(),
        tools: vec![tool.to_string()],
    });
}

pub(super) fn note_new_agent(rows: &mut Vec<AgentRow>, name: &str) {
    if rows.iter().any(|row| row.name == name) {
        return;
    }
    rows.push(AgentRow {
        name: name.to_string(),
        summary: "Starting".to_string(),
        tools: Vec::new(),
    });
}

#[derive(Clone)]
pub(super) enum TranscriptRow {
    User {
        index: usize,
        text: String,
        can_retry: bool,
    },
    Note {
        index: usize,
        text: SharedString,
    },
    Reply {
        index: usize,
        text: String,
        state: Entity<TextViewState>,
        show_actions: bool,
        can_retry: bool,
    },
    Thinking {
        index: usize,
        text: String,
        open: bool,
    },
    Memory {
        index: usize,
        marker: MemoryMarker,
    },
    Tools {
        start: usize,
        items: Vec<String>,
        shown: usize,
        open: bool,
    },
    Agents {
        start: usize,
        agents: Vec<AgentRow>,
        open_name: Option<String>,
    },
    Card {
        card: ToolCard,
        open: bool,
        active: bool,
    },
    SubAgent {
        start: usize,
        agent_id: String,
        name: String,
        status: String,
        cards: Vec<ToolCard>,
        open: bool,
        open_card: Option<String>,
        active: bool,
        finished: bool,
    },
    Error(String),
    Waiting,
}

fn row_signature(value: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// Show reply actions only on the final reply of a completed turn.
///
/// Intermediate replies between tool calls stay clean, and the active turn
/// waits until it finishes before showing its copy/retry bar.
pub(super) fn reply_shows_actions(lines: &[Entry], index: usize, waiting: bool) -> bool {
    for entry in &lines[index + 1..] {
        match entry {
            Entry::Reply(_) => return false,
            Entry::User(_) => return true,
            _ => {}
        }
    }
    !waiting
}

impl Desk {
    /// Keep `MessageScrollerState` and per-reply `TextViewState` entities aligned with `self.lines`.
    pub(super) fn sync_transcript_states(&mut self, cx: &mut Context<Self>) -> Vec<TranscriptRow> {
        self.reply_views
            .retain(|idx, _| matches!(self.lines.get(*idx), Some(Entry::Reply(_))));

        let waiting = self.thinking();
        let thread_can_retry = !self.is_current_busy()
            && matches!(
                self.thread.target,
                Some(TurnSource::Chief { .. } | TurnSource::Bot { .. })
            );
        // Keep the wait row for the whole run. Hiding it between tool steps
        // changes the transcript length and jumps the scroller.
        let show_wait = waiting;
        let fallback_name = self
            .thread
            .target
            .as_ref()
            .map(target_short_label)
            .unwrap_or_else(|| "harn".to_string());

        let blocks = transcript_blocks(&self.lines);
        let mut rows = Vec::with_capacity(blocks.len() + 2);
        let mut sigs = Vec::with_capacity(blocks.len() + 2);

        for block in blocks {
            match block {
                Block::Line(index) => match self.lines.get(index) {
                    Some(Entry::User(text)) => {
                        let can_retry = thread_can_retry;
                        sigs.push(row_signature(&("user", index, text, can_retry)));
                        rows.push(TranscriptRow::User {
                            index,
                            text: text.clone(),
                            can_retry,
                        });
                    }
                    Some(Entry::Note(text)) => {
                        sigs.push(row_signature(&("note", index, text.as_ref())));
                        rows.push(TranscriptRow::Note {
                            index,
                            text: text.clone(),
                        });
                    }
                    Some(Entry::Memory(marker)) => {
                        let code = match marker {
                            MemoryMarker::Saved => 0u8,
                            MemoryMarker::Injected => 1u8,
                        };
                        sigs.push(row_signature(&("memory", index, code)));
                        rows.push(TranscriptRow::Memory {
                            index,
                            marker: *marker,
                        });
                    }
                    Some(Entry::Thinking(text)) => {
                        let active = waiting && index + 1 == self.lines.len();
                        let open = active || self.thinking_open.contains(&index);
                        sigs.push(row_signature(&("thinking", index, text, open)));
                        rows.push(TranscriptRow::Thinking {
                            index,
                            text: text.clone(),
                            open,
                        });
                    }
                    Some(Entry::Reply(source)) => {
                        let rendered = prepare_markdown_links(source);
                        let state = match self.reply_views.entry(index) {
                            std::collections::hash_map::Entry::Occupied(entry) => {
                                let entity = entry.get().clone();
                                entity.update(cx, |tv, cx| tv.set_text(&rendered, cx));
                                entity
                            }
                            std::collections::hash_map::Entry::Vacant(entry) => {
                                let entity = cx.new(|cx| TextViewState::markdown(&rendered, cx));
                                entry.insert(entity.clone());
                                entity
                            }
                        };
                        let show_actions = reply_shows_actions(&self.lines, index, waiting);
                        let can_retry = show_actions
                            && thread_can_retry
                            && retry_target(&self.lines, index).is_some();
                        sigs.push(row_signature(&(
                            "reply",
                            index,
                            source,
                            show_actions,
                            can_retry,
                        )));
                        rows.push(TranscriptRow::Reply {
                            index,
                            text: source.clone(),
                            state,
                            show_actions,
                            can_retry,
                        });
                    }
                    Some(Entry::Tool(_)) | None => {}
                },
                Block::Tools { start, items } => {
                    let agents = agent_rows(&items, &fallback_name);
                    if agents.len() > 1 {
                        let open_name = self
                            .agent_open
                            .as_ref()
                            .and_then(|(at, name)| (*at == start).then(|| name.clone()));
                        sigs.push(row_signature(&("agents", start, &items, &open_name)));
                        rows.push(TranscriptRow::Agents {
                            start,
                            agents,
                            open_name,
                        });
                    } else {
                        let shown = self.tools.label_at(start, items.len());
                        let open = self.tool_open == Some(start);
                        sigs.push(row_signature(&("tools", start, &items, shown, open)));
                        rows.push(TranscriptRow::Tools {
                            start,
                            items,
                            shown,
                            open,
                        });
                    }
                }
                Block::Card(index) => {
                    if let Some(Entry::Tool(card)) = self.lines.get(index) {
                        let open = self.open_tool.as_deref() == Some(card.id.as_str());
                        let active = waiting && card.output.is_empty();
                        sigs.push(row_signature(&(
                            "card",
                            index,
                            &card.id,
                            &card.title,
                            card.input.len(),
                            card.output.len(),
                            &card.changes,
                            open,
                            active,
                        )));
                        rows.push(TranscriptRow::Card {
                            card: card.clone(),
                            open,
                            active,
                        });
                    }
                }
                Block::SubAgent {
                    start,
                    agent_id,
                    name,
                    summary,
                    cards,
                } => {
                    let open = self
                        .agent_open
                        .as_ref()
                        .is_some_and(|(at, id)| *at == start && id == &agent_id);
                    let summary_card = summary.and_then(|idx| match self.lines.get(idx) {
                        Some(Entry::Tool(card)) => Some(card),
                        _ => None,
                    });
                    let mut nested = Vec::with_capacity(cards.len());
                    let mut card_active = false;
                    let mut card_parts = Vec::with_capacity(cards.len());
                    for index in cards {
                        let Some(Entry::Tool(card)) = self.lines.get(index) else {
                            continue;
                        };
                        let shown = agent_tool_card(card);
                        if waiting && shown.output.is_empty() {
                            card_active = true;
                        }
                        card_parts.push((
                            shown.id.clone(),
                            shown.title.clone(),
                            shown.input.len(),
                            shown.output.len(),
                            shown.changes.clone(),
                        ));
                        nested.push(shown);
                    }
                    let summary_output = summary_card
                        .map(|card| card.output.as_str())
                        .unwrap_or_default();
                    let active = waiting
                        && (card_active || summary_card.is_some_and(|card| card.output.is_empty()));
                    let finished = !active
                        && (!waiting || summary_card.is_some_and(|card| !card.output.is_empty()));
                    let status = sub_agent_status_label(active, finished, summary_output, &nested);
                    let open_card = self
                        .open_tool
                        .clone()
                        .filter(|id| nested.iter().any(|card| &card.id == id));
                    sigs.push(row_signature(&(
                        "subagent",
                        start,
                        &agent_id,
                        &name,
                        &status,
                        open,
                        active,
                        finished,
                        &open_card,
                        &card_parts,
                    )));
                    rows.push(TranscriptRow::SubAgent {
                        start,
                        agent_id,
                        name,
                        status,
                        cards: nested,
                        open,
                        open_card,
                        active,
                        finished,
                    });
                }
            }
        }

        if !self.start_error.is_empty() {
            sigs.push(row_signature(&("error", &self.start_error)));
            rows.push(TranscriptRow::Error(self.start_error.clone()));
        }
        if show_wait {
            sigs.push(row_signature(&"waiting"));
            rows.push(TranscriptRow::Waiting);
        }

        let target_changed = self.thread.target != self.scroller_target;
        let old_len = self.scroller_sigs.len();
        let new_len = sigs.len();

        if target_changed || old_len == 0 || new_len == 0 {
            if target_changed || old_len != new_len || self.scroller_sigs != sigs {
                self.scroller.update(cx, |s, cx| s.reset(new_len, cx));
            }
        } else {
            let common_len = old_len.min(new_len);
            let mut changed_ranges: Vec<std::ops::Range<usize>> = Vec::new();
            let mut run_start: Option<usize> = None;
            for idx in 0..common_len {
                if self.scroller_sigs[idx] != sigs[idx] {
                    if run_start.is_none() {
                        run_start = Some(idx);
                    }
                } else if let Some(start) = run_start.take() {
                    changed_ranges.push(start..idx);
                }
            }
            if let Some(start) = run_start {
                changed_ranges.push(start..common_len);
            }

            if new_len != old_len || !changed_ranges.is_empty() {
                self.scroller.update(cx, |s, cx| {
                    if new_len > old_len {
                        s.append(new_len - old_len, cx);
                    } else if new_len < old_len {
                        s.splice(new_len..old_len, 0, cx);
                    }
                    for range in changed_ranges {
                        s.remeasure_items(range, cx);
                    }
                });
            }
        }

        self.scroller_target = self.thread.target.clone();
        self.scroller_sigs = sigs;
        rows
    }
}

const IMAGE_LIGHTBOX_PREFIX: &str = "mancer-lightbox:";
const MAX_DATA_IMAGE_BYTES: usize = 10 * 1024 * 1024;

/// Accept public `http://` / `https://` URLs and inline `data:image/...` URLs for the lightbox.
pub(crate) fn safe_image_lightbox_url(raw: &str) -> Option<String> {
    if let Some(clean) = safe_browser_url(raw) {
        return Some(clean);
    }
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_DATA_IMAGE_BYTES
        || trimmed
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return None;
    }
    let prefix = trimmed.get(..11)?;
    if prefix.eq_ignore_ascii_case("data:image/") {
        Some(trimmed.to_string())
    } else {
        None
    }
}

/// Extract a validated image target from a `mancer-lightbox:` link destination.
pub(crate) fn lightbox_target(raw: &str) -> Option<String> {
    let inner = raw.strip_prefix(IMAGE_LIGHTBOX_PREFIX)?;
    safe_image_lightbox_url(inner)
}

/// Filter a Markdown link destination through `safe_browser_url`, or validate an internal
/// `mancer-lightbox:` image preview link.
pub(crate) fn safe_text_view_link(link: &TextLink) -> Option<TextLink> {
    if let Some(target) = lightbox_target(link.url.as_ref()) {
        let mut next = link.clone();
        next.url = format!("{IMAGE_LIGHTBOX_PREFIX}{target}").into();
        return Some(next);
    }
    safe_browser_url(link.url.as_ref()).map(|clean| {
        let mut next = link.clone();
        next.url = clean.into();
        next
    })
}

/// Prepare reply Markdown so images and URL code spans become clickable links.
pub(super) fn prepare_markdown_links(source: &str) -> String {
    link_code_span_urls(&link_bare_markdown_images(source))
}

/// Turn an inline code span that holds only an `http` or `https` URL into a link.
///
/// Agents often wrap a service URL in backticks. A code span is not a link, so
/// the user cannot click it until this rewrite runs. Fenced blocks stay code.
pub(super) fn link_code_span_urls(source: &str) -> String {
    if !source.contains('`') {
        return source.to_string();
    }
    let mut out = String::with_capacity(source.len() + 32);
    let mut fence: Option<(char, usize)> = None;
    for line in source.split_inclusive('\n') {
        if let Some((marker, count)) = fence {
            out.push_str(line);
            if is_closing_fence(line, marker, count) {
                fence = None;
            }
            continue;
        }
        if let Some(opened) = opening_fence(line) {
            fence = Some(opened);
            out.push_str(line);
            continue;
        }
        link_code_span_urls_in_line(line, &mut out);
    }
    out
}

fn link_code_span_urls_in_line(line: &str, out: &mut String) {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'`' {
            let ch = line[i..].chars().next().unwrap_or('\0');
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        let run = bytes[i..].iter().take_while(|&&b| b == b'`').count();
        let after_open = i + run;
        let mut close = after_open;
        let mut found = None;
        while close < bytes.len() {
            if bytes[close] == b'`' {
                let close_run = bytes[close..].iter().take_while(|&&b| b == b'`').count();
                if close_run == run {
                    found = Some(close);
                    break;
                }
                close += close_run;
                continue;
            }
            close += 1;
        }
        let Some(close_at) = found else {
            out.push_str(&line[i..i + run]);
            i += run;
            continue;
        };
        let inner = &line[after_open..close_at];
        if let Some(clean) = safe_browser_url(inner) {
            out.push('[');
            out.push_str(inner);
            out.push_str("](<");
            out.push_str(&clean);
            out.push_str(">)");
        } else {
            out.push_str(&line[i..close_at + run]);
        }
        i = close_at + run;
    }
}

/// Wrap bare Markdown images (`![alt](url)`) in an internal lightbox link so GPUI's `TextView`
/// makes them clickable without altering already-linked images or code blocks.
pub(super) fn link_bare_markdown_images(source: &str) -> String {
    if !source.contains("![") {
        return source.to_string();
    }
    let mut out = String::with_capacity(source.len() + 64);
    let mut fence: Option<(char, usize)> = None;
    for line in source.split_inclusive('\n') {
        if let Some((marker, count)) = fence {
            out.push_str(line);
            if is_closing_fence(line, marker, count) {
                fence = None;
            }
            continue;
        }
        if let Some(opened) = opening_fence(line) {
            fence = Some(opened);
            out.push_str(line);
            continue;
        }
        link_bare_images_in_line(line, &mut out);
    }
    out
}

fn opening_fence(line: &str) -> Option<(char, usize)> {
    let trimmed = line
        .strip_prefix("   ")
        .or_else(|| line.strip_prefix("  "))
        .or_else(|| line.strip_prefix(' '))
        .unwrap_or(line);
    let first = trimmed.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = trimmed.chars().take_while(|&ch| ch == first).count();
    if count >= 3 {
        Some((first, count))
    } else {
        None
    }
}

fn is_closing_fence(line: &str, marker: char, min_count: usize) -> bool {
    let trimmed = line.trim();
    trimmed.len() >= min_count && trimmed.chars().all(|ch| ch == marker)
}

fn link_bare_images_in_line(line: &str, out: &mut String) {
    let bytes = line.as_bytes();
    let mut i = 0;
    let mut inline_code: Option<usize> = None;

    while i < bytes.len() {
        if bytes[i] == b'`' {
            let run = bytes[i..].iter().take_while(|&&b| b == b'`').count();
            out.push_str(&line[i..i + run]);
            match inline_code {
                Some(open) if open == run => inline_code = None,
                None => inline_code = Some(run),
                _ => {}
            }
            i += run;
            continue;
        }
        if inline_code.is_some() {
            let ch = line[i..].chars().next().unwrap_or('\0');
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            let next = line[i + 1..].chars().next().unwrap_or('\0');
            out.push('\\');
            out.push(next);
            i += 1 + next.len_utf8();
            continue;
        }
        if bytes[i] == b'!'
            && i + 1 < bytes.len()
            && bytes[i + 1] == b'['
            && !out.ends_with('[')
            && let Some((end, dest)) = parse_inline_image(&line[i..])
            && let Some(clean) = safe_image_lightbox_url(&dest)
        {
            let raw_img = &line[i..i + end];
            out.push('[');
            out.push_str(raw_img);
            out.push_str("](<");
            out.push_str(IMAGE_LIGHTBOX_PREFIX);
            out.push_str(&clean);
            out.push_str(">)");
            i += end;
            continue;
        }
        let ch = line[i..].chars().next().unwrap_or('\0');
        out.push(ch);
        i += ch.len_utf8();
    }
}

/// Parse `![alt](dest ...)` starting at `slice[0] == '!'`, returning `(byte_len, destination)`.
fn parse_inline_image(slice: &str) -> Option<(usize, String)> {
    let bytes = slice.as_bytes();
    if bytes.len() < 5 || bytes[0] != b'!' || bytes[1] != b'[' {
        return None;
    }
    let mut i = 2;
    let mut bracket_depth = 1usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i = (i + 2).min(bytes.len()),
            b'[' => {
                bracket_depth += 1;
                i += 1;
            }
            b']' => {
                bracket_depth -= 1;
                i += 1;
                if bracket_depth == 0 {
                    break;
                }
            }
            _ => i += 1,
        }
    }
    if bracket_depth != 0 || i >= bytes.len() || bytes[i] != b'(' {
        return None;
    }
    let dest_start = i + 1;
    i = dest_start;
    if i < bytes.len() && bytes[i] == b'<' {
        let close_angle = slice[i + 1..].find('>')?;
        let dest = slice[i + 1..i + 1 + close_angle].trim().to_string();
        let after = i + 1 + close_angle + 1;
        let close_paren = slice[after..].find(')')?;
        return Some((after + close_paren + 1, dest));
    }
    let mut paren_depth = 1usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i = (i + 2).min(bytes.len()),
            b'(' => {
                paren_depth += 1;
                i += 1;
            }
            b')' => {
                paren_depth -= 1;
                if paren_depth == 0 {
                    let inner = slice[dest_start..i].trim();
                    let dest = inner.split_whitespace().next().unwrap_or("").to_string();
                    return Some((i + 1, dest));
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    None
}

pub(super) fn render_transcript_row(
    row: &TranscriptRow,
    list_index: usize,
    desk: &Entity<Desk>,
    cx: &App,
) -> AnyElement {
    match row {
        TranscriptRow::User {
            index,
            text,
            can_retry,
        } => Message::new()
            .id(("msg-user", *index))
            .role(Role::ListItem)
            .alignment(MessageAlignment::End)
            .content(
                MessageContent::new()
                    .child(
                        Bubble::new()
                            .alignment(MessageAlignment::End)
                            .with_variant(BubbleVariant::Secondary)
                            .child(
                                TextView::html(("user-text", *index), plain_message_html(text))
                                    .selectable(true),
                            ),
                    )
                    .child(message_actions(
                        ("copy-user", *index),
                        ("retry-user", *index),
                        text,
                        *index,
                        *can_retry,
                        desk,
                    )),
            )
            .into_any_element(),
        TranscriptRow::Reply {
            index,
            text,
            state,
            show_actions,
            can_retry,
        } => {
            let desk_for_link = desk.clone();
            Message::new()
                .id(("msg-reply", *index))
                .role(Role::ListItem)
                .alignment(MessageAlignment::Start)
                .content(
                    MessageContent::new()
                        .child(
                            // A list measures at its text width. Cap the view at the
                            // column so the list wraps instead of painting past the window.
                            div()
                                .debug_selector(|| "reply-body".to_string())
                                .w_full()
                                .min_w_0()
                                .max_w_full()
                                .child(
                                    TextView::new(state)
                                        .selectable(true)
                                        .stream_fade(true)
                                        .link(|link, _| safe_text_view_link(link))
                                        .on_link_click(move |url, event, _, cx| {
                                            handle_markdown_link_click(
                                                &desk_for_link,
                                                url,
                                                event,
                                                cx,
                                            );
                                        }),
                                ),
                        )
                        .when(*show_actions, |content| {
                            content.child(message_actions(
                                ("copy-reply", *index),
                                ("retry-reply", *index),
                                text,
                                *index,
                                *can_retry,
                                desk,
                            ))
                        }),
                )
                .into_any_element()
        }
        TranscriptRow::Note { index, text } => Marker::new()
            .id(("msg-note", *index))
            .alignment(MarkerAlignment::Start)
            .content(MarkerContent::new().text(text.clone()))
            .into_any_element(),
        TranscriptRow::Memory { index, marker } => {
            let icon = match marker {
                MemoryMarker::Saved => IconName::Check,
                MemoryMarker::Injected => IconName::ArrowDown,
            };
            Marker::new()
                .id(("msg-memory", *index))
                .alignment(MarkerAlignment::Start)
                .icon(MarkerIcon::new().child(Icon::new(icon).xsmall()))
                .content(MarkerContent::new().text(memory_mark(*marker)))
                .into_any_element()
        }
        TranscriptRow::Thinking { index, text, open } => {
            render_thinking_row(*index, text, *open, desk, cx)
        }
        TranscriptRow::Tools {
            start,
            items,
            shown,
            open,
        } => render_tool_menu(*start, items, *shown, *open, desk, cx),
        TranscriptRow::Agents {
            start,
            agents,
            open_name,
        } => render_agent_board(*start, agents, open_name.as_deref(), desk, cx),
        TranscriptRow::Card { card, open, active } => {
            render_tool_card(card, *open, *active, desk, cx)
        }
        TranscriptRow::SubAgent {
            start,
            agent_id,
            name,
            status,
            cards,
            open,
            open_card,
            active,
            finished,
        } => render_sub_agent_dropdown(
            &SubAgentDropdown {
                start: *start,
                agent_id,
                name,
                status,
                cards,
                open: *open,
                open_card: open_card.as_deref(),
                active: *active,
                finished: *finished,
            },
            desk,
            cx,
        ),
        TranscriptRow::Error(error) => {
            Alert::error(("transcript-error", list_index), error.clone())
                .small()
                .into_any_element()
        }
        TranscriptRow::Waiting => Marker::new()
            .id("awaiting-model")
            .role(Role::Status)
            .alignment(MarkerAlignment::Start)
            .loading(true)
            .with_loading_style(MarkerLoadingStyle::Shimmer)
            .content(MarkerContent::new().text("Thinking..."))
            .into_any_element(),
    }
}

fn render_thinking_row(
    index: usize,
    text: &str,
    open: bool,
    desk: &Entity<Desk>,
    cx: &App,
) -> AnyElement {
    let desk_handle = desk.clone();
    let chevron = if open {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    };
    let header_label: AnyElement = div()
        .text_sm()
        .italic()
        .text_color(cx.theme().muted_foreground)
        .child("Thought")
        .into_any_element();

    let trigger = h_flex()
        .id(("think-toggle", index))
        .gap_1p5()
        .items_center()
        .cursor_pointer()
        .text_color(cx.theme().muted_foreground)
        .hover(|row| row.text_color(cx.theme().foreground))
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            desk_handle.update(cx, |desk, cx| {
                desk.toggle_thinking(index);
                cx.notify();
            });
        })
        .child(Icon::new(chevron).xsmall())
        .child(header_label);

    let body = v_flex()
        .gap_1()
        .pl_3()
        .border_l_2()
        .border_color(cx.theme().border)
        .text_sm()
        .italic()
        .text_color(cx.theme().muted_foreground)
        .children(text.lines().map(|line| div().child(line.to_string())));

    Collapsible::new()
        .open(open)
        .motion_id(("think-col", index))
        .w_full()
        .min_w_0()
        .gap_1()
        .child(trigger)
        .content(body)
        .into_any_element()
}

fn menu_lines(items: &[String]) -> Vec<String> {
    items
        .iter()
        .map(|item| visible_tool_line(item))
        .filter(|line| !line.is_empty())
        .collect()
}

const STEP_LIST_VISIBLE_ITEMS: usize = 6;
const STEP_LIST_SCROLL_MAX_H: f32 = 164.0;

pub(super) fn step_list_scroll_limit(count: usize) -> Option<gpui::Pixels> {
    (count > STEP_LIST_VISIBLE_ITEMS).then(|| px(STEP_LIST_SCROLL_MAX_H))
}

/// Wraps an expanded step list in a bounded `Scrollable` once it exceeds
/// `STEP_LIST_VISIBLE_ITEMS`.
///
/// `MessageScroller` owns wheel events in the capture phase via `ScrollBounce`.
/// `overflow_y_scrollbar` mounts an inner `ScrollBounce` so wheel input over
/// the step list claims and scrolls the list instead of the outer transcript.
fn step_list_container(id: SharedString, count: usize, list: Div) -> AnyElement {
    if let Some(max_h) = step_list_scroll_limit(count) {
        list.h(max_h)
            .pr_3()
            .overflow_y_scrollbar()
            .id(id)
            .into_any_element()
    } else {
        list.id(id).into_any_element()
    }
}

fn render_tool_menu(
    start: usize,
    items: &[String],
    shown: usize,
    open: bool,
    desk: &Entity<Desk>,
    cx: &App,
) -> AnyElement {
    let chevron = if open {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    };
    let lines = menu_lines(items);
    if lines.len() <= 1 {
        let label = lines.first().cloned().unwrap_or_else(|| "Tool".to_string());
        return h_flex()
            .w_full()
            .min_w_0()
            .max_w_full()
            .py_0p5()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(div().flex_1().min_w_0().truncate().child(label))
            .into_any_element();
    }
    let summary: SharedString = lines
        .get(shown)
        .or_else(|| lines.last())
        .cloned()
        .unwrap_or_default()
        .into();
    let desk_handle = desk.clone();

    let mut trigger = h_flex()
        .id(SharedString::from(format!("tool-head-{start}")))
        .w_full()
        .min_w_0()
        .max_w_full()
        .py_0p5()
        .gap_1p5()
        .items_center()
        .cursor_pointer()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .hover(|row| row.text_color(cx.theme().foreground))
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            desk_handle.update(cx, |desk, cx| {
                desk.toggle_tools(start);
                cx.notify();
            });
        })
        .child(Icon::new(chevron).xsmall())
        .child(div().flex_1().min_w_0().truncate().child(summary));
    trigger = trigger.child(Tag::secondary().xsmall().child(format!("{}", lines.len())));

    let body = step_list_container(
        SharedString::from(format!("tool-list-{start}")),
        lines.len(),
        v_flex()
            .w_full()
            .min_w_0()
            .max_w_full()
            .gap_1()
            .pl_4()
            .border_l_1()
            .border_color(cx.theme().border)
            .children(lines.iter().map(|item| tool_text_block(item, cx))),
    );

    Collapsible::new()
        .open(open)
        .motion_id(("tools-col", start))
        .w_full()
        .min_w_0()
        .max_w_full()
        .gap_1()
        .child(trigger)
        .content(body)
        .into_any_element()
}

fn render_agent_board(
    start: usize,
    agents: &[AgentRow],
    open_name: Option<&str>,
    desk: &Entity<Desk>,
    cx: &App,
) -> AnyElement {
    let mut column = v_flex().w_full().min_w_0().max_w_full().gap_1();
    for (idx, agent) in agents.iter().enumerate() {
        let shown = open_name == Some(agent.name.as_str());
        let name = agent.name.clone();
        let toggle_name = name.clone();
        let summary: SharedString = clip_preview(&agent.summary).into();
        let desk_handle = desk.clone();
        let interactive = agent.tools.len() > 1;
        let chevron = if shown {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };

        let trigger = h_flex()
            .id(SharedString::from(format!("agent-{start}-{name}")))
            .w_full()
            .min_w_0()
            .max_w_full()
            .px_2()
            .py_1()
            .rounded(cx.theme().radius)
            .gap_2()
            .items_center()
            .when(interactive, |row| {
                row.cursor_pointer()
                    .hover(|row| row.bg(cx.theme().list_hover))
                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                        desk_handle.update(cx, |desk, cx| {
                            desk.toggle_agent(start, toggle_name.clone());
                            cx.notify();
                        });
                    })
                    .child(
                        Icon::new(chevron)
                            .xsmall()
                            .text_color(cx.theme().muted_foreground),
                    )
            })
            .child(
                div()
                    .flex_shrink_0()
                    .max_w(px(220.))
                    .min_w_0()
                    .text_sm()
                    .text_color(cx.theme().foreground)
                    .truncate()
                    .child(clip_preview(&name)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .truncate()
                    .child(summary),
            )
            .when(interactive, |row| {
                row.child(
                    Tag::secondary()
                        .xsmall()
                        .child(format!("{}", agent.tools.len())),
                )
            });
        if !interactive {
            column = column.child(trigger);
            continue;
        }

        let mut list = v_flex()
            .w_full()
            .min_w_0()
            .max_w_full()
            .gap_1()
            .pl_4()
            .border_l_1()
            .border_color(cx.theme().border);
        for text in &agent.tools {
            list = list.child(tool_text_block(text, cx));
        }
        let body = step_list_container(
            SharedString::from(format!("agent-tools-{start}-{name}")),
            agent.tools.len(),
            list,
        );

        column = column.child(
            Collapsible::new()
                .open(shown && !agent.tools.is_empty())
                .motion_id(("agent-col", start * 1024 + idx))
                .w_full()
                .min_w_0()
                .gap_1()
                .child(trigger)
                .content(body),
        );
    }
    column.into_any_element()
}

#[derive(Clone, Copy)]
struct SubAgentDropdown<'a> {
    start: usize,
    agent_id: &'a str,
    name: &'a str,
    status: &'a str,
    cards: &'a [ToolCard],
    open: bool,
    open_card: Option<&'a str>,
    active: bool,
    finished: bool,
}

fn render_sub_agent_dropdown(
    row: &SubAgentDropdown<'_>,
    desk: &Entity<Desk>,
    cx: &App,
) -> AnyElement {
    let SubAgentDropdown {
        start,
        agent_id,
        name,
        status,
        cards,
        open,
        open_card,
        active,
        finished,
    } = *row;
    let interactive = !cards.is_empty();
    let chevron = if open {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    };
    let display_name = humanize_agent_name(name);
    let summary: SharedString = status.to_string().into();
    let step_badge = if cards.len() == 1 {
        "1 step".to_string()
    } else {
        format!("{} steps", cards.len())
    };
    let toggle_id = agent_id.to_string();
    let desk_handle = desk.clone();
    let trigger = h_flex()
        .id(SharedString::from(format!("sub-agent-{start}-{agent_id}")))
        .w_full()
        .min_w_0()
        .max_w_full()
        .px_2()
        .py_1()
        .rounded(cx.theme().radius)
        .gap_2()
        .items_center()
        .when(interactive, |row| {
            row.cursor_pointer()
                .hover(|row| row.bg(cx.theme().list_hover))
                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    desk_handle.update(cx, |desk, cx| {
                        desk.toggle_agent(start, toggle_id.clone());
                        cx.notify();
                    });
                })
                .child(
                    Icon::new(chevron)
                        .xsmall()
                        .text_color(cx.theme().muted_foreground),
                )
        })
        .when(active, |row| {
            row.child(Spinner::new().xsmall().color(cx.theme().ring))
        })
        .when(finished && !is_sub_agent_fault(status), |row| {
            row.child(
                Icon::new(IconName::Check)
                    .xsmall()
                    .text_color(cx.theme().muted_foreground),
            )
        })
        .child(
            div()
                .flex_shrink_0()
                .max_w(px(220.))
                .min_w_0()
                .text_sm()
                .text_color(cx.theme().foreground)
                .truncate()
                .child(clip_preview(&display_name)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .truncate()
                .child(summary),
        )
        .when(interactive, |row| {
            row.child(Tag::secondary().xsmall().child(step_badge))
        });
    if !interactive {
        return trigger.into_any_element();
    }
    let body = step_list_container(
        SharedString::from(format!("sub-agent-tools-{start}-{agent_id}")),
        cards.len(),
        v_flex()
            .w_full()
            .min_w_0()
            .max_w_full()
            .gap_1()
            .pl_4()
            .border_l_1()
            .border_color(cx.theme().border)
            .children(cards.iter().map(|card| {
                let card_open = open_card == Some(card.id.as_str());
                let card_active = active && card.output.is_empty();
                render_tool_card(card, card_open, card_active, desk, cx)
            })),
    );
    Collapsible::new()
        .open(open)
        .motion_id(SharedString::from(format!(
            "sub-agent-col-{start}-{agent_id}"
        )))
        .w_full()
        .min_w_0()
        .max_w_full()
        .gap_1()
        .child(trigger)
        .content(body)
        .into_any_element()
}

fn render_tool_card(
    card: &ToolCard,
    open: bool,
    active: bool,
    desk: &Entity<Desk>,
    cx: &App,
) -> AnyElement {
    if let Some(view) = ask_user_view(card) {
        return render_ask_user_card(card, &view, active, cx);
    }
    let id = card.id.clone();
    let toggle_id = id.clone();
    let label = tool_card_label(card, open);
    let desk_handle = desk.clone();
    let input = visible_tool_line(&card.input);
    let output = visible_tool_line(&card.output);
    if active {
        if card.title == "research" {
            let lines = tool_body_lines(&card.input);
            if !lines.is_empty() {
                return live_research_card(card, &lines, desk, cx);
            }
        } else {
            let lines = live_feed_lines(&card.input);
            if !lines.is_empty() {
                return live_tool_card(card, &lines, cx);
            }
        }
    }
    if input.is_empty() && output.is_empty() {
        let mut column = v_flex().w_full().min_w_0().max_w_full().child(
            h_flex()
                .w_full()
                .min_w_0()
                .max_w_full()
                .py_0p5()
                .gap_1p5()
                .items_center()
                .text_sm()
                .text_color(if active {
                    cx.theme().foreground
                } else {
                    cx.theme().muted_foreground
                })
                .when(active, |row| {
                    row.child(Spinner::new().xsmall().color(cx.theme().ring))
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(card.title.clone()),
                ),
        );
        for (index, change) in card.changes.iter().enumerate() {
            column = column.child(file_change_block(&card.id, index, change, desk, cx));
        }
        return column.into_any_element();
    }
    let chevron = if open {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    };

    let trigger = h_flex()
        .id(SharedString::from(format!("tool-card-{id}")))
        .w_full()
        .min_w_0()
        .py_0p5()
        .gap_1p5()
        .items_center()
        .cursor_pointer()
        .text_sm()
        .text_color(if open || active {
            cx.theme().foreground
        } else {
            cx.theme().muted_foreground
        })
        .hover(|row| row.text_color(cx.theme().foreground))
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            desk_handle.update(cx, |desk, cx| {
                desk.toggle_card(toggle_id.clone());
                cx.notify();
            });
        })
        .child(Icon::new(chevron).xsmall())
        .when(active, |row| {
            row.child(Spinner::new().xsmall().color(cx.theme().ring))
        })
        .child(div().flex_1().min_w_0().truncate().child(label));

    let mut body = v_flex().w_full().min_w_0().max_w_full().gap_2();
    let input_body = tool_body_text(&card.input);
    if !input_body.is_empty() {
        let input_label = if card.title == "research" {
            "Activity"
        } else {
            "Input"
        };
        body = body.child(tool_section(
            &card.id,
            "input",
            input_label,
            &input_body,
            card.title == "research",
            desk,
            cx,
        ));
    }
    if !output.is_empty() {
        body = body.child(tool_section(
            &card.id, "output", "Output", &output, false, desk, cx,
        ));
    }

    let mut shell = Collapsible::new()
        .open(open)
        .motion_id(SharedString::from(format!("tool-card-col-{id}")))
        .w_full()
        .min_w_0()
        .max_w_full()
        .gap_2()
        .child(trigger);
    for (index, change) in card.changes.iter().enumerate() {
        shell = shell.child(file_change_block(&card.id, index, change, desk, cx));
    }
    let mut shell = shell.content(body);
    if open {
        shell = shell
            .p_2()
            .rounded(cx.theme().radius_lg)
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background);
    }
    shell.into_any_element()
}

fn file_change_block(
    card_id: &str,
    index: usize,
    change: &FileChange,
    desk: &Entity<Desk>,
    cx: &App,
) -> AnyElement {
    let path = change.path.clone();
    let desk_handle = desk.clone();
    let mut block = v_flex()
        .id(SharedString::from(format!("tool-diff-{card_id}-{index}")))
        .w_full()
        .min_w_0()
        .max_w_full()
        .max_h(px(220.))
        .overflow_scroll()
        .px_2()
        .py_1()
        .rounded(cx.theme().radius)
        .bg(cx.theme().secondary)
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            desk_handle.update(cx, |desk, cx| {
                desk.open_changed_file(&path, cx);
            });
        })
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().foreground)
                .child(change.path.clone()),
        );
    let mono = crate::prefs::current().mono_font_family;
    if !mono.is_empty() {
        block = block.font_family(SharedString::from(mono));
    }
    for (line_index, line) in change.diff.lines().enumerate() {
        let shown = if line.is_empty() { " " } else { line };
        block = block.child(
            div()
                .id(SharedString::from(format!(
                    "tool-diff-line-{card_id}-{index}-{line_index}"
                )))
                .w_full()
                .min_w_0()
                .whitespace_nowrap()
                .text_xs()
                .text_color(diff_line_color(line, cx))
                .child(shown.to_string()),
        );
    }
    block.into_any_element()
}

fn diff_line_color(line: &str, cx: &App) -> gpui::Hsla {
    if line.starts_with('+') && !line.starts_with("+++") {
        cx.theme().success
    } else if line.starts_with('-') && !line.starts_with("---") {
        cx.theme().danger
    } else if line.starts_with("@@") || line == "diff omitted" || line == "no line changes" {
        cx.theme().muted_foreground
    } else {
        cx.theme().foreground
    }
}

const LIVE_FEED_LINES: usize = 12;

fn live_tool_card(card: &ToolCard, lines: &[String], cx: &App) -> AnyElement {
    let mut column = v_flex().w_full().min_w_0().max_w_full().gap_1().child(
        h_flex()
            .w_full()
            .min_w_0()
            .max_w_full()
            .py_0p5()
            .gap_1p5()
            .items_center()
            .text_sm()
            .text_color(cx.theme().foreground)
            .child(Spinner::new().xsmall().color(cx.theme().ring))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(card.title.clone()),
            ),
    );
    column = column.child(
        div()
            .w_full()
            .min_w_0()
            .pl_4()
            .child(tool_text_block(&lines.join("\n"), cx)),
    );
    column.into_any_element()
}

fn tool_card_label(card: &ToolCard, open: bool) -> String {
    if let Some(view) = ask_user_view(card) {
        let heading = ask_user_heading(card, &view);
        if let Some(answer) = view.answer_label() {
            return format!("{heading}  {answer}");
        }
        return heading;
    }
    if open {
        return card.title.clone();
    }
    if card.title == "research" {
        let lines = tool_body_lines(&card.input);
        let summary = ResearchSummary::from_lines(&lines);
        let detail = summary.counts_label();
        if !detail.is_empty() {
            return format!("{}  {detail}", card.title);
        }
        if let Some(phase) = summary.phase {
            return format!("{}  {phase}", card.title);
        }
    }
    let preview = label_preview(card);
    if preview.is_empty() || preview == card.title {
        card.title.clone()
    } else {
        format!("{}  {preview}", card.title)
    }
}

fn label_preview(card: &ToolCard) -> String {
    let output = visible_tool_line(&card.output);
    if !card.output.is_empty() && !output.is_empty() {
        return output;
    }
    if card.output.is_empty() {
        return visible_tool_line(&card.input);
    }
    tool_body_lines(&card.input)
        .last()
        .cloned()
        .unwrap_or_default()
}

fn live_feed_lines(text: &str) -> Vec<String> {
    let lines = tool_body_lines(text);
    let skip = lines.len().saturating_sub(LIVE_FEED_LINES);
    lines.into_iter().skip(skip).collect()
}

pub(super) fn tool_body_lines(text: &str) -> Vec<String> {
    strip_code_groups(text)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(ToString::to_string)
        .collect()
}

pub(super) fn tool_body_text(text: &str) -> String {
    tool_body_lines(text).join("\n")
}

pub(super) fn tool_section(
    card_id: &str,
    kind: &str,
    label: &str,
    text: &str,
    structured: bool,
    desk: &Entity<Desk>,
    cx: &App,
) -> AnyElement {
    let lines = tool_text_lines(text);
    let mut body = v_flex()
        .id(SharedString::from(format!("tool-{kind}-{card_id}")))
        .w_full()
        .min_w_0()
        .max_w_full()
        .max_h(px(180.))
        .overflow_scroll()
        .px_3()
        .py_2()
        .rounded(cx.theme().radius)
        .bg(cx.theme().secondary)
        .text_color(cx.theme().foreground)
        .text_xs();
    if structured {
        body = body.child(research_activity_view(
            &format!("{card_id}-{kind}"),
            &lines,
            desk,
            cx,
        ));
    } else {
        for (index, line) in lines.iter().enumerate() {
            body = body.child(
                div()
                    .id(SharedString::from(format!(
                        "tool-{kind}-line-{card_id}-{index}"
                    )))
                    .w_full()
                    .min_w_0()
                    .flex_shrink_0()
                    .child(activity_line(line, cx.theme().foreground)),
            );
        }
    }
    let copy_value: SharedString = text.to_string().into();
    v_flex()
        .w_full()
        .min_w_0()
        .gap_1()
        .px_1()
        .child(
            h_flex()
                .justify_between()
                .items_center()
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(label.to_string()),
                )
                .when(!text.is_empty(), |head| {
                    head.child(
                        Clipboard::new(SharedString::from(format!("copy-{kind}-{card_id}")))
                            .xsmall()
                            .value(copy_value),
                    )
                }),
        )
        .child(body)
        .into_any_element()
}

fn message_actions(
    copy_id: impl Into<gpui::ElementId>,
    retry_id: impl Into<gpui::ElementId>,
    text: &str,
    index: usize,
    can_retry: bool,
    desk: &Entity<Desk>,
) -> impl gpui::IntoElement {
    h_flex()
        .gap_1()
        .items_center()
        .child(message_copy(copy_id, text))
        .when(can_retry, |row| {
            row.child(message_retry(retry_id, index, desk))
        })
}

fn message_copy(id: impl Into<gpui::ElementId>, text: &str) -> impl gpui::IntoElement {
    Clipboard::new(id)
        .value(SharedString::from(text.to_string()))
        .tooltip("Copy message")
}

fn message_retry(
    id: impl Into<gpui::ElementId>,
    index: usize,
    desk: &Entity<Desk>,
) -> impl gpui::IntoElement {
    let desk_handle = desk.clone();
    icon_button(id)
        .icon(IconName::RotateCw)
        .ghost()
        .xsmall()
        .tooltip("Retry from here")
        .accessibility_label("Retry from here")
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            desk_handle.update(cx, |desk, cx| desk.retry_from(index, cx));
        })
}

/// Plain text as HTML so a user message stays literal and selectable.
pub(super) fn plain_message_html(text: &str) -> String {
    let mut html = String::from("<div>");
    let source = if text.is_empty() { " " } else { text };
    for (index, line) in source.split('\n').enumerate() {
        if index > 0 {
            html.push_str("<br>");
        }
        if line.is_empty() {
            html.push(' ');
        } else {
            push_html_text(&mut html, line);
        }
    }
    html.push_str("</div>");
    html
}

fn push_html_text(out: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
}

/// One source line per row, clipped to the column.
///
/// A single text child inside a centered row paints its extra lines over the
/// rows above and below it.
fn tool_text_block(text: &str, cx: &App) -> AnyElement {
    let mut block = v_flex().w_full().min_w_0().max_w_full();
    for line in tool_text_lines(text) {
        block = block.child(activity_line(&line, cx.theme().muted_foreground));
    }
    block.into_any_element()
}

const FEED_PHASES: &[&str] = &[
    "Planning",
    "Gathering",
    "Context",
    "Searching",
    "Reading",
    "Writing",
];

const LIVE_QUERY_CAP: usize = 4;
const LIVE_READ_CAP: usize = 6;
const LIVE_DOMAIN_CAP: usize = 8;

#[derive(Debug, PartialEq, Eq)]
struct ResearchSource {
    host: String,
    url: String,
    title: String,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct ResearchSummary {
    phase: Option<&'static str>,
    latest_note: Option<(&'static str, String)>,
    notes: Vec<(&'static str, String)>,
    queries: Vec<String>,
    reads: Vec<String>,
    sources: Vec<ResearchSource>,
    domains: Vec<String>,
    empty_searches: usize,
}

impl ResearchSummary {
    fn from_lines(lines: &[String]) -> Self {
        let mut summary = Self::default();
        for line in lines {
            if let Some((label, body)) = phase_parts(line) {
                summary.phase = Some(label);
                let note = clean_phase_note(body);
                if !note.is_empty() {
                    let same_as_last = summary.notes.last().is_some_and(|(_, prev)| prev == &note);
                    if !same_as_last {
                        summary.notes.push((label, note.clone()));
                    }
                    summary.latest_note = Some((label, note));
                }
                continue;
            }
            if let Some(body) = line.strip_prefix("search  ") {
                let query = body.trim();
                if !query.is_empty() && !summary.queries.iter().any(|item| item == query) {
                    summary.queries.push(query.to_string());
                }
                continue;
            }
            if let Some(body) = line.strip_prefix("read  ") {
                let page = compact_url_label(body.trim());
                if !page.is_empty() && !summary.reads.iter().any(|item| item == &page) {
                    summary.reads.push(page);
                }
                continue;
            }
            if line == "no sources" {
                summary.empty_searches += 1;
                continue;
            }
            if let Some((url, title)) = page_parts(line) {
                let host = source_host(&url);
                if !host.is_empty() && !summary.domains.iter().any(|item| item == &host) {
                    summary.domains.push(host.clone());
                }
                if !summary.sources.iter().any(|item| item.url == url) {
                    summary.sources.push(ResearchSource { host, url, title });
                }
            }
        }
        summary
    }

    fn counts_label(&self) -> String {
        let mut parts = Vec::new();
        if !self.queries.is_empty() {
            parts.push(plural(self.queries.len(), "search", "searches"));
        }
        if !self.reads.is_empty() {
            parts.push(plural(self.reads.len(), "page read", "pages read"));
        }
        if !self.sources.is_empty() {
            parts.push(plural(self.sources.len(), "source", "sources"));
        }
        parts.join(" · ")
    }
}

fn plural(count: usize, one: &str, many: &str) -> String {
    if count == 1 {
        format!("1 {one}")
    } else {
        format!("{count} {many}")
    }
}

fn phase_parts(line: &str) -> Option<(&'static str, &str)> {
    for name in FEED_PHASES {
        let Some(rest) = line.strip_prefix(name) else {
            continue;
        };
        if rest.is_empty() {
            return Some((*name, ""));
        }
        if let Some(body) = rest.strip_prefix("  ") {
            return Some((*name, body.trim()));
        }
    }
    None
}

fn is_gate_token(text: &str) -> bool {
    let text = text.trim();
    matches!(
        text,
        "Approve the spec." | "Approve the plan." | "Approve the spec and the plan."
    ) || (text.starts_with("Need: ") && !text.contains('\n'))
}

/// Restore Markdown line breaks for a phase note.
///
/// Old transcripts bundled earlier phases under `## Phase` headings; keep only the newest
/// non-gate section so the card does not repeat earlier steps.
fn clean_phase_note(text: &str) -> String {
    let mut source = text.replace('\u{2028}', "\n");
    if !source.contains('\n') && source.contains(" ## ") {
        source = source.replace(" ## ", "\n\n## ");
        source = source.replace(" - ", "\n- ");
    }
    let sections = phase_sections(&source);
    for (_, body) in sections.into_iter().rev() {
        let body = body.trim();
        if !body.is_empty() && !is_gate_token(body) {
            return body.to_string();
        }
    }
    let fallback = strip_phase_heading(&source);
    if is_gate_token(&fallback) {
        String::new()
    } else {
        fallback
    }
}

fn strip_phase_heading(text: &str) -> String {
    let mut rest = text.trim();
    if rest.starts_with('#') {
        rest = rest.trim_start_matches('#').trim();
    }
    for name in FEED_PHASES {
        if let Some(after) = rest.strip_prefix(name) {
            let after = after.trim();
            if !after.is_empty() {
                return after.to_string();
            }
        }
    }
    rest.to_string()
}

fn page_parts(line: &str) -> Option<(String, String)> {
    let (url, title) = line.split_once("  ")?;
    if url.contains(' ') || !url.contains('.') {
        return None;
    }
    let title = title.trim();
    if title.is_empty() {
        return None;
    }
    Some((url.to_string(), title.to_string()))
}

fn source_host(url: &str) -> String {
    let raw = url.trim().split('/').next().unwrap_or("");
    raw.strip_prefix("www.").unwrap_or(raw).to_string()
}

fn compact_url_label(url: &str) -> String {
    let trimmed = url.trim();
    let clean = trimmed.strip_prefix("www.").unwrap_or(trimmed);
    clip_visible(clean, 36)
}

/// Split bundled `## Phase` history into individual phase sections.
fn phase_sections(text: &str) -> Vec<(&'static str, String)> {
    let mut sections = Vec::new();
    let mut label = "";
    let mut body = String::new();
    for line in text.split_inclusive('\n') {
        if let Some((name, rest)) = phase_heading_line(line) {
            if !label.is_empty() || !body.trim().is_empty() {
                sections.push((label, std::mem::take(&mut body)));
            }
            label = name;
            if !rest.is_empty() {
                body.push_str(&rest);
                body.push('\n');
            }
            continue;
        }
        body.push_str(line);
    }
    if !label.is_empty() || !body.trim().is_empty() {
        sections.push((label, body));
    }
    sections
}

fn phase_heading_line(line: &str) -> Option<(&'static str, String)> {
    let rest = line.trim().strip_prefix("## ")?;
    for name in FEED_PHASES {
        if let Some(after) = rest.strip_prefix(name)
            && (after.is_empty() || after.starts_with(' '))
        {
            return Some((*name, after.trim().to_string()));
        }
    }
    None
}

fn live_research_card(
    card: &ToolCard,
    lines: &[String],
    desk: &Entity<Desk>,
    cx: &App,
) -> AnyElement {
    let summary = ResearchSummary::from_lines(lines);
    let title = match summary.phase {
        Some(phase) => format!("Research · {phase}"),
        None => "Research".to_string(),
    };
    let counts = summary.counts_label();

    let mut header = h_flex()
        .w_full()
        .min_w_0()
        .items_center()
        .gap_2()
        .child(Spinner::new().xsmall().color(cx.theme().ring))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_sm()
                .text_color(cx.theme().foreground)
                .child(title),
        );
    if !counts.is_empty() {
        header = header.child(
            div()
                .flex_shrink_0()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(counts),
        );
    }

    let mut shell = v_flex()
        .w_full()
        .min_w_0()
        .max_w_full()
        .p_3()
        .gap_2()
        .rounded(cx.theme().radius_lg)
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().background)
        .child(header);

    if let Some((_, note)) = &summary.latest_note {
        shell = shell.child(
            div()
                .id(SharedString::from(format!("research-note-{}", card.id)))
                .w_full()
                .min_w_0()
                .max_h(px(160.))
                .overflow_scroll()
                .child(feed_markdown(&card.id, 0, 0, note, desk, cx)),
        );
    }

    if !summary.queries.is_empty() {
        shell = shell.child(research_queries_group(
            &summary.queries,
            Some(LIVE_QUERY_CAP),
            cx,
        ));
    }

    if !summary.reads.is_empty() {
        shell = shell.child(research_pill_group(
            "Reading",
            &summary.reads,
            Some(LIVE_READ_CAP),
            cx,
        ));
    }

    if !summary.domains.is_empty() {
        shell = shell.child(research_pill_group(
            "Sources",
            &summary.domains,
            Some(LIVE_DOMAIN_CAP),
            cx,
        ));
    } else if summary.empty_searches > 0 && !summary.queries.is_empty() {
        shell = shell.child(feed_label("No sources yet", cx));
    }

    shell.into_any_element()
}

fn research_activity_view(
    feed_id: &str,
    lines: &[String],
    desk: &Entity<Desk>,
    cx: &App,
) -> AnyElement {
    let summary = ResearchSummary::from_lines(lines);
    let mut block = v_flex().w_full().min_w_0().max_w_full().gap_2();

    if !summary.queries.is_empty() {
        block = block.child(research_queries_group(&summary.queries, None, cx));
    }

    if !summary.reads.is_empty() {
        block = block.child(research_pill_group("Reading", &summary.reads, None, cx));
    }

    if !summary.sources.is_empty() {
        let mut list = v_flex().w_full().min_w_0().gap_1().child(feed_label(
            &format!("Sources ({})", summary.sources.len()),
            cx,
        ));
        for source in &summary.sources {
            list = list.child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(cx.theme().foreground)
                            .child(source.title.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(source.host.clone()),
                    ),
            );
        }
        block = block.child(list);
    }

    for (index, (label, note)) in summary.notes.iter().enumerate() {
        block = block.child(
            v_flex()
                .w_full()
                .min_w_0()
                .gap_1()
                .child(feed_label(label, cx))
                .child(feed_markdown(feed_id, index, 0, note, desk, cx)),
        );
    }

    block.into_any_element()
}

fn research_queries_group(queries: &[String], limit: Option<usize>, cx: &App) -> AnyElement {
    let total = queries.len();
    let skip = limit.map_or(0, |cap| total.saturating_sub(cap));
    let mut group = v_flex()
        .w_full()
        .min_w_0()
        .gap_1()
        .child(feed_label("Searches", cx));

    for query in queries.iter().skip(skip) {
        group = group.child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap_1p5()
                .px_2()
                .py_1()
                .rounded(cx.theme().radius)
                .bg(cx.theme().secondary)
                .child(
                    Icon::new(IconName::Search)
                        .xsmall()
                        .text_color(cx.theme().muted_foreground),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(cx.theme().foreground)
                        .child(query.clone()),
                ),
        );
    }

    if skip > 0 {
        group = group.child(feed_label(&format!("+{skip} earlier"), cx));
    }

    group.into_any_element()
}

fn research_pill_group(
    label: &str,
    items: &[String],
    limit: Option<usize>,
    cx: &App,
) -> AnyElement {
    let cap = limit.unwrap_or(items.len());
    let mut pills = h_flex().w_full().min_w_0().flex_wrap().gap_1p5();
    for item in items.iter().take(cap) {
        pills = pills.child(Tag::secondary().xsmall().child(item.clone()));
    }
    let extra = items.len().saturating_sub(cap);
    if extra > 0 {
        pills = pills.child(Tag::secondary().xsmall().child(format!("+{extra} more")));
    }
    v_flex()
        .w_full()
        .min_w_0()
        .gap_1()
        .child(feed_label(label, cx))
        .child(pills)
        .into_any_element()
}

fn feed_label(label: &str, cx: &App) -> AnyElement {
    div()
        .w_full()
        .text_xs()
        .line_height(px(16.))
        .text_color(cx.theme().muted_foreground)
        .child(label.to_string())
        .into_any_element()
}

fn feed_markdown(
    feed_id: &str,
    index: usize,
    part: usize,
    markdown: &str,
    desk: &Entity<Desk>,
    cx: &App,
) -> AnyElement {
    let rendered = prepare_markdown_links(markdown);
    let desk_for_link = desk.clone();
    div()
        .w_full()
        .min_w_0()
        .text_xs()
        .text_color(cx.theme().foreground)
        .child(
            TextView::markdown(
                SharedString::from(format!("{feed_id}-{index}-{part}")),
                rendered,
            )
            .selectable(true)
            .text_xs()
            .text_color(cx.theme().foreground)
            .style(TextViewStyle::default().paragraph_gap(gpui::rems(0.35)))
            .link(|link, _| safe_text_view_link(link))
            .on_link_click(move |url, event, _, cx| {
                handle_markdown_link_click(&desk_for_link, url, event, cx);
            }),
        )
        .into_any_element()
}

fn handle_markdown_link_click(
    desk: &Entity<Desk>,
    url: &SharedString,
    event: &gpui::ClickEvent,
    cx: &mut App,
) {
    if let Some(target) = lightbox_target(url.as_ref()) {
        desk.update(cx, |desk, cx| {
            desk.open_image_lightbox(target, cx);
        });
        return;
    }
    if let Some(clean) = safe_browser_url(url.as_ref()) {
        let position = event.position();
        desk.update(cx, |desk, cx| {
            desk.offer_link_choice(clean, position, cx);
        });
    }
}

/// One feed line. The text wraps so a long message stays visible.
///
/// The row does not shrink. A fixed height clips the extra lines.
fn activity_line(line: &str, color: gpui::Hsla) -> AnyElement {
    div()
        .w_full()
        .min_w_0()
        .max_w_full()
        .min_h(px(20.))
        .line_height(px(20.))
        .flex_shrink_0()
        .whitespace_normal()
        .text_xs()
        .text_color(color)
        .child(line.to_string())
        .into_any_element()
}

/// One layout line per source line.
///
/// A single text child does not grow when the string contains newlines, so the
/// tail paints outside the card.
pub(super) fn tool_text_lines(text: &str) -> Vec<String> {
    let source = if text.is_empty() { "(empty)" } else { text };
    source
        .split('\n')
        .map(|line| {
            if line.is_empty() {
                " ".to_string()
            } else {
                line.to_string()
            }
        })
        .collect()
}

pub(super) fn memory_mark(marker: MemoryMarker) -> &'static str {
    match marker {
        MemoryMarker::Saved => "saved",
        MemoryMarker::Injected => "injected",
    }
}

pub(super) fn clip_preview(text: &str) -> String {
    let mut preview = String::new();
    for ch in text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(160)
    {
        preview.push(ch);
    }
    preview
}

pub(super) fn describe(request: &PermissionRequest) -> String {
    let full = if let Some(command) = &request.command {
        format!("execute {command}")
    } else if request.title.is_empty() {
        request.kind.as_str().to_string()
    } else {
        request.title.clone()
    };
    clip_visible(&full, 200)
}

fn clip_visible(text: &str, max: usize) -> String {
    let mut out = String::new();
    for (index, ch) in text.chars().enumerate() {
        if index + 1 == max && text.chars().nth(max).is_some() {
            out.push('…');
            break;
        }
        if index >= max {
            break;
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use mancer_protocol::{MemoryMarker, PermissionRequest, RequestId, ToolKind};

    use super::{
        Block, Entry, ResearchSummary, ToolCard, ToolFace, active_action_label, agent_rows,
        append_reply, append_thinking, ask_user_heading, ask_user_view, clean_phase_note,
        clip_preview, describe, has_conversation, humanize_agent_name, lightbox_target,
        link_bare_markdown_images, link_code_span_urls, live_feed_lines, memory_mark,
        plain_message_html, plain_tool, reply_shows_actions, safe_text_view_link,
        step_list_scroll_limit, sub_agent_card, sub_agent_status_label, sub_agent_summary_card,
        tool_body_lines, tool_card_label, tool_text_lines, transcript_blocks, visible_tool_line,
    };

    #[test]
    fn bare_markdown_images_wrap_in_lightbox_links_and_keep_code_and_linked_images() {
        let cat = "![Cat](https://images.unsplash.com/photo-1?w=900)";
        assert_eq!(
            link_bare_markdown_images(cat),
            "[![Cat](https://images.unsplash.com/photo-1?w=900)](<mancer-lightbox:https://images.unsplash.com/photo-1?w=900>)"
        );

        let with_parens = "![Fresno](https://en.wikipedia.org/wiki/File:Fresno_(CA).jpg \"City\")";
        assert_eq!(
            link_bare_markdown_images(with_parens),
            "[![Fresno](https://en.wikipedia.org/wiki/File:Fresno_(CA).jpg \"City\")](<mancer-lightbox:https://en.wikipedia.org/wiki/File:Fresno_(CA).jpg>)"
        );

        let linked = "[![Badge](https://img.example.com/a.svg)](https://example.com)";
        assert_eq!(link_bare_markdown_images(linked), linked);

        let fenced = "```md\n![Code](https://example.com/a.png)\n```\n`![Inline](https://example.com/b.png)`";
        assert_eq!(link_bare_markdown_images(fenced), fenced);

        let unsafe_img = "![Bad](file:///etc/passwd)";
        assert_eq!(link_bare_markdown_images(unsafe_img), unsafe_img);

        assert_eq!(
            lightbox_target("mancer-lightbox:https://images.unsplash.com/photo-1"),
            Some("https://images.unsplash.com/photo-1".to_string())
        );
        assert!(lightbox_target("mancer-lightbox:file:///etc/passwd").is_none());
        assert!(lightbox_target("mancer-lightbox:javascript:alert(1)").is_none());
        assert!(
            safe_text_view_link(&gpui_kit::base::text::Link::new(
                "mancer-lightbox:https://images.unsplash.com/photo-1"
            ))
            .is_some()
        );
        assert!(
            safe_text_view_link(&gpui_kit::base::text::Link::new(
                "mancer-lightbox:file:///etc/passwd"
            ))
            .is_none()
        );
    }

    #[test]
    fn url_code_spans_become_links_and_fenced_or_plain_code_stays() {
        assert_eq!(
            link_code_span_urls("URL: `http://127.0.0.1:41000/`"),
            "URL: [http://127.0.0.1:41000/](<http://127.0.0.1:41000/>)"
        );
        assert_eq!(
            link_code_span_urls("`https://example.com/a` and `admin`"),
            "[https://example.com/a](<https://example.com/a>) and `admin`"
        );
        let fenced = "```\n`https://example.com`\n```\n";
        assert_eq!(link_code_span_urls(fenced), fenced);
        assert_eq!(
            link_code_span_urls("`file:///etc/passwd`"),
            "`file:///etc/passwd`"
        );
        assert_eq!(link_code_span_urls("`not a url`"), "`not a url`");
    }

    #[test]
    fn a_user_message_stays_literal_html() {
        assert_eq!(
            plain_message_html("a <b> & \"c\"\n"),
            "<div>a &lt;b&gt; &amp; &quot;c&quot;<br> </div>"
        );
    }

    #[test]
    fn an_ask_user_card_keeps_the_options_and_the_selected_answer() {
        let card = ToolCard {
            id: "call-3".to_string(),
            title: "ask_user".to_string(),
            input: r#"{
  "kind": "select",
  "options": [
    {"value": "red", "label": "Red"},
    {"value": "green", "label": "Green"},
    {"value": "blue", "label": "Blue"}
  ],
  "prompt": "Pick a color"
}"#
            .to_string(),
            output: r#"{"ok":true,"kind":"select","value":"green"}"#.to_string(),
            changes: Vec::new(),
        };
        let Some(view) = ask_user_view(&card) else {
            panic!("the ask_user card had no question view");
        };
        assert_eq!(view.prompt, "Pick a color");
        assert_eq!(ask_user_heading(&card, &view), "Pick a color");
        assert_eq!(
            view.choices
                .iter()
                .map(|choice| choice.label.as_str())
                .collect::<Vec<_>>(),
            ["Red", "Green", "Blue"]
        );
        assert_eq!(view.selected_value.as_deref(), Some("green"));
        assert_eq!(view.answer.as_deref(), Some("Green"));
        assert!(view.choice_selected(&view.choices[1]));
        assert!(!view.choice_selected(&view.choices[0]));
        assert_eq!(tool_card_label(&card, false), "Pick a color  Green");
        assert_eq!(visible_tool_line(&card.input), "");
        assert_eq!(visible_tool_line(&card.output), "");
        let redacted = ToolCard {
            input: r#"{"kind":"select","prompt":"[REDACTED]","options":[{"value":"green","label":"Green"}]}"#
                .to_string(),
            ..card
        };
        let Some(redacted_view) = ask_user_view(&redacted) else {
            panic!("the redacted card had no question view");
        };
        assert!(redacted_view.prompt.is_empty());
        assert_eq!(ask_user_heading(&redacted, &redacted_view), "ask_user");
    }

    #[test]
    fn a_finished_tool_card_shows_the_result() {
        let card = ToolCard {
            id: "call-1".to_string(),
            title: "sessions_delegate".to_string(),
            input: r#"{"prompt":"tell me a fact"}"#.to_string(),
            output: r#"{"text":"Octopuses have three hearts."}"#.to_string(),
            changes: Vec::new(),
        };
        assert_eq!(tool_card_label(&card, false), "sessions_delegate");
        assert_eq!(tool_card_label(&card, true), "sessions_delegate");
        let prose = ToolCard {
            output: "Octopuses have three hearts.".to_string(),
            input: String::new(),
            ..card
        };
        let closed = tool_card_label(&prose, false);
        assert!(closed.contains("three hearts"), "{closed}");
    }

    #[test]
    fn a_research_summary_groups_queries_domains_and_skips_gate_tokens() {
        let lines = vec![
            "Planning  Find facts about Fresno.".to_string(),
            "Gathering  Approve the spec.".to_string(),
            "Context  Need: out_of_scope.".to_string(),
            format!(
                "Searching  ## Planning{b}Search city.{b}{b}## Context{b}- Official site.",
                b = '\u{2028}'
            ),
            "search  Fresno California official city".to_string(),
            "search  Fresno California official city".to_string(),
            "www.visitfresnocounty.org/things-to-do  Visit Fresno County".to_string(),
            "www.visitfresnocounty.org/about  About Fresno County".to_string(),
            "en.wikipedia.org/wiki/Fresno,_California  Fresno".to_string(),
            "read  www.fresno.gov/community".to_string(),
        ];
        let summary = ResearchSummary::from_lines(&lines);
        assert_eq!(summary.phase, Some("Searching"));
        assert_eq!(
            summary.latest_note,
            Some(("Searching", "- Official site.".to_string()))
        );
        assert_eq!(summary.notes.len(), 2);
        assert_eq!(summary.queries, vec!["Fresno California official city"]);
        assert_eq!(summary.reads, vec!["fresno.gov/community"]);
        assert_eq!(
            summary.domains,
            vec!["visitfresnocounty.org", "en.wikipedia.org"]
        );
        assert_eq!(summary.sources.len(), 3);
        assert_eq!(summary.counts_label(), "1 search · 1 page read · 3 sources");
        assert_eq!(clean_phase_note("Approve the plan."), "");
        assert_eq!(
            clean_phase_note("## Overview\nFresno is in California."),
            "## Overview\nFresno is in California."
        );
    }

    #[test]
    fn a_research_card_keeps_the_summary_when_the_report_is_json() {
        let card = ToolCard {
            id: "call-1".to_string(),
            title: "research".to_string(),
            input: "Searching\nsearch  harness engineering\narxiv.org/abs/1  Paper".to_string(),
            output: r#"{"report":"long"}"#.to_string(),
            changes: Vec::new(),
        };
        assert_eq!(
            tool_card_label(&card, false),
            "research  1 search · 1 source"
        );
        assert_eq!(tool_body_lines(&card.input).len(), 3);
    }

    #[test]
    fn a_live_feed_shows_the_latest_lines_and_hides_json() {
        let mut input = String::new();
        for index in 0..20 {
            if index > 0 {
                input.push('\n');
            }
            input.push_str(&format!("search  term {index}"));
        }
        let lines = live_feed_lines(&input);
        assert_eq!(lines.len(), 12);
        assert_eq!(lines[0], "search  term 8");
        assert_eq!(lines[11], "search  term 19");
        assert!(live_feed_lines(r#"{"query":"harness engineering"}"#).is_empty());
    }

    #[test]
    fn a_note_does_not_count_as_a_session() {
        let lines = vec![Entry::Note("Invalid params".into())];
        assert!(!has_conversation(&lines));
        assert!(has_conversation(&[Entry::User("hello".to_string())]));
        assert!(!has_conversation(&[Entry::Memory(MemoryMarker::Saved)]));
    }

    #[test]
    fn a_memory_mark_stays_short() {
        assert_eq!(memory_mark(MemoryMarker::Saved), "saved");
        assert_eq!(memory_mark(MemoryMarker::Injected), "injected");
    }

    #[test]
    fn safe_text_view_link_rejects_non_http_schemes() {
        let ok = gpui_kit::base::text::Link::new("https://example.com/docs");
        assert!(safe_text_view_link(&ok).is_some());

        let js = gpui_kit::base::text::Link::new("javascript:alert(1)");
        assert!(safe_text_view_link(&js).is_none());

        let file = gpui_kit::base::text::Link::new("file:///etc/passwd");
        assert!(safe_text_view_link(&file).is_none());
    }

    #[test]
    fn chunks_join_one_reply() -> Result<(), String> {
        let mut lines = Vec::new();
        append_reply(&mut lines, true, "Hello ");
        append_reply(&mut lines, true, "**there**");
        let Entry::Reply(text) = lines.first().ok_or("missing reply")? else {
            return Err("the line was a note".to_string());
        };
        if lines.len() != 1 || text != "Hello **there**" {
            return Err(format!("reply was {text}"));
        }
        Ok(())
    }

    #[test]
    fn reply_joins_across_child_agent_cards_but_splits_on_parent_tool() -> Result<(), String> {
        let mut lines = vec![named_card("agent-abc", "implementer")];
        append_reply(&mut lines, true, "The judges have not yet");
        lines.push(named_card("agent-abc-1", "implementer: List ."));
        append_reply(&mut lines, true, " run.");
        if lines.len() != 3 {
            return Err(format!("expected 3 lines, got {}", lines.len()));
        }
        let Entry::Reply(text) = &lines[1] else {
            return Err("second line was not a reply".to_string());
        };
        if text != "The judges have not yet run." {
            return Err(format!("reply was {text}"));
        }

        lines.push(named_card("call-9", "Run cargo test"));
        append_reply(&mut lines, true, "After tool.");
        if lines.len() != 5 {
            return Err(format!(
                "expected split after parent tool, got {}",
                lines.len()
            ));
        }
        let Entry::Reply(after) = &lines[4] else {
            return Err("last line was not a reply".to_string());
        };
        if after != "After tool." {
            return Err(format!("after was {after}"));
        }
        Ok(())
    }

    #[test]
    fn reply_after_coordination_or_spawn_starts_below_the_tool_cards() -> Result<(), String> {
        let mut lines = Vec::new();
        append_reply(&mut lines, true, "Spawning the wave.");
        lines.push(named_card(
            "call-11",
            "Started swarm-fixtures, swarm-readme",
        ));
        lines.push(named_card("agent-88", "swarm-fixtures"));
        lines.push(named_card("agent-29", "swarm-readme"));
        append_reply(&mut lines, true, "Wave two is launched");

        if lines.len() != 5 {
            return Err(format!("expected 5 lines, got {}", lines.len()));
        }
        if !matches!(&lines[0], Entry::Reply(text) if text == "Spawning the wave.") {
            return Err("pre-spawn reply was mutated".to_string());
        }
        if !matches!(&lines[4], Entry::Reply(text) if text == "Wave two is launched") {
            return Err("post-spawn reply did not start below the tool cards".to_string());
        }

        // Background steps from an already-spawned agent fold into its existing card
        // above the reply, so the reply keeps streaming smoothly at the bottom.
        lines.push(named_card(
            "agent-29-call-12",
            "swarm-readme: Read README.md",
        ));
        append_reply(&mut lines, true, " — three chunks.");
        if !matches!(&lines[4], Entry::Reply(text) if text == "Wave two is launched — three chunks.")
        {
            return Err("streamed continuation did not join the active reply".to_string());
        }

        let blocks = transcript_blocks(&lines);
        let labels: Vec<String> = blocks.iter().map(block_label).collect();
        let expected = ["line 0", "agent 88 @2 []", "agent 29 @3 [5]", "line 4"];
        if labels != expected {
            return Err(format!("blocks were {labels:?}"));
        }

        // A parent coordination call with no spawned agent still ends the reply.
        lines.push(named_card("call-12", "Checking agents"));
        append_reply(&mut lines, true, "Still running.");
        if !matches!(lines.last(), Some(Entry::Reply(text)) if text == "Still running.") {
            return Err("reply after coordination call did not split".to_string());
        }
        Ok(())
    }

    #[test]
    fn reply_after_finished_wave_does_not_join_previous_reply() -> Result<(), String> {
        let mut lines = vec![named_card("agent-9b3", "swarm-recon")];
        append_reply(&mut lines, true, "Recon is active.");
        lines.push(named_card("agent-9b3-call-5", "swarm-recon: List ."));
        if let Entry::Tool(card) = &mut lines[0] {
            card.output = "Done".to_string();
        }
        append_reply(&mut lines, true, "Wave one came back.");
        if lines.len() != 4 {
            return Err(format!("expected 4 lines, got {}", lines.len()));
        }
        if !matches!(&lines[1], Entry::Reply(text) if text == "Recon is active.") {
            return Err("earlier reply was mutated".to_string());
        }
        if !matches!(&lines[3], Entry::Reply(text) if text == "Wave one came back.") {
            return Err("wave-return reply did not split".to_string());
        }
        Ok(())
    }

    #[test]
    fn only_the_final_reply_of_a_finished_turn_shows_actions() {
        let lines = vec![
            Entry::User("first".to_string()),
            Entry::Reply("Narration before tool.".to_string()),
            named_card("call-1", "Run cargo test"),
            Entry::Reply("First turn final answer.".to_string()),
            Entry::User("second".to_string()),
            Entry::Reply("Wave 1 failed.".to_string()),
            named_card("agent-1", "Init workspace skeleton"),
            Entry::Reply("Skeleton child is running.".to_string()),
        ];

        // While turn 2 is still running, only turn 1's final reply shows actions.
        assert!(!reply_shows_actions(&lines, 1, true));
        assert!(reply_shows_actions(&lines, 3, true));
        assert!(!reply_shows_actions(&lines, 5, true));
        assert!(!reply_shows_actions(&lines, 7, true));

        // Once turn 2 finishes, turn 2's final reply shows actions too — never its earlier ones.
        assert!(!reply_shows_actions(&lines, 1, false));
        assert!(reply_shows_actions(&lines, 3, false));
        assert!(!reply_shows_actions(&lines, 5, false));
        assert!(reply_shows_actions(&lines, 7, false));
    }

    #[test]
    fn thinking_joins_and_a_tool_stays_separate() -> Result<(), String> {
        let mut lines = Vec::new();
        append_thinking(&mut lines, true, "Look ");
        append_thinking(&mut lines, true, "at the file.");
        lines.push(plain_tool("shell call echo hello"));
        append_thinking(&mut lines, true, "Next.");
        if lines.len() != 3 {
            return Err(format!("line count was {}", lines.len()));
        }
        let Entry::Thinking(text) = &lines[0] else {
            return Err("the first line was not reasoning".to_string());
        };
        if text != "Look at the file." {
            return Err(text.clone());
        }
        let Entry::Tool(card) = &lines[1] else {
            return Err("the tool line was missing".to_string());
        };
        if card.title != "shell call echo hello" {
            return Err(card.title.clone());
        }
        Ok(())
    }

    fn named_card(id: &str, title: &str) -> Entry {
        Entry::Tool(ToolCard {
            id: id.to_string(),
            title: title.to_string(),
            input: String::new(),
            output: String::new(),
            changes: Vec::new(),
        })
    }

    fn block_label(block: &Block) -> String {
        match block {
            Block::Line(index) => format!("line {index}"),
            Block::Tools { start, items } => format!("tools {start} {}", items.len()),
            Block::Card(index) => format!("card {index}"),
            Block::SubAgent {
                start,
                agent_id,
                cards,
                ..
            } => format!("agent {agent_id} @{start} {cards:?}"),
        }
    }

    #[test]
    fn sub_agent_cards_group_by_agent_and_parent_cards_stay_open() -> Result<(), String> {
        let lines = vec![
            Entry::User("go".to_string()),
            named_card("parent-0", "Started Project inventory, Types"),
            named_card("agent-aaa", "Project inventory"),
            named_card("parent-1", "Wait for agents"),
            named_card("agent-aaa-1", "Project inventory: List ."),
            named_card("agent-bbb-1", "Types: Read types.ts"),
            named_card("agent-aaa-2", "Project inventory: Read README.md"),
            named_card("agent-ccc", "review-tests"),
            named_card("call-9", "Run echo a: b"),
            Entry::Reply("done".to_string()),
            named_card("agent-aaa-3", "Project inventory: Read App.tsx"),
            Entry::User("next".to_string()),
            named_card("agent-aaa-4", "Project inventory: Read main.rs"),
        ];
        let blocks = transcript_blocks(&lines);
        let labels: Vec<String> = blocks.iter().map(block_label).collect();
        let expected = [
            "line 0",
            "agent aaa @2 [4, 6, 10]",
            "agent bbb @5 [5]",
            "agent ccc @7 []",
            "card 8",
            "line 9",
            "line 11",
            "agent aaa @12 [12]",
        ];
        if labels != expected {
            return Err(format!("blocks were {labels:?}"));
        }
        let Block::SubAgent { name, summary, .. } = &blocks[1] else {
            return Err("the inventory group was missing".to_string());
        };
        if name != "Project inventory" || *summary != Some(2) {
            return Err(format!("{name} / {summary:?}"));
        }
        Ok(())
    }

    #[test]
    fn human_labels_and_statuses_are_readable() -> Result<(), String> {
        assert_eq!(humanize_agent_name("review-core"), "Review core");
        assert_eq!(humanize_agent_name("review_tests"), "Review tests");
        assert_eq!(
            humanize_agent_name("Project inventory"),
            "Project inventory"
        );
        assert_eq!(humanize_agent_name("Explorer"), "Explorer");
        assert_eq!(humanize_agent_name("state.rs"), "state.rs");

        assert_eq!(active_action_label("Read state.rs"), "Reading state.rs");
        assert_eq!(
            active_action_label("Run cargo clippy"),
            "Running cargo clippy"
        );
        assert_eq!(active_action_label("Search foo"), "Searching foo");
        assert_eq!(active_action_label("Custom tool"), "Custom tool");

        let card = ToolCard {
            id: "agent-abc-1".to_string(),
            title: "Run cargo clippy".to_string(),
            input: String::new(),
            output: String::new(),
            changes: Vec::new(),
        };
        assert_eq!(sub_agent_status_label(true, false, "", &[]), "Starting...");
        assert_eq!(
            sub_agent_status_label(true, false, "", std::slice::from_ref(&card)),
            "Running cargo clippy"
        );
        assert_eq!(
            sub_agent_status_label(false, true, "all good", std::slice::from_ref(&card)),
            "Done"
        );
        assert_eq!(
            sub_agent_status_label(
                false,
                true,
                "shell cargo clippy\nFailed: build failed",
                std::slice::from_ref(&card),
            ),
            "Failed: build failed"
        );

        let summary_card = ToolCard {
            id: "agent-abc".to_string(),
            title: "review-core".to_string(),
            input: String::new(),
            output: String::new(),
            changes: Vec::new(),
        };
        assert_eq!(
            sub_agent_summary_card(&summary_card),
            Some(("abc", "review-core"))
        );
        assert_eq!(sub_agent_summary_card(&card), None);
        Ok(())
    }

    #[test]
    fn step_lists_scroll_after_six_items() {
        assert_eq!(step_list_scroll_limit(0), None);
        assert_eq!(step_list_scroll_limit(5), None);
        assert_eq!(step_list_scroll_limit(6), None);
        assert_eq!(step_list_scroll_limit(7), Some(gpui::px(164.)));
        assert_eq!(step_list_scroll_limit(20), Some(gpui::px(164.)));
    }

    #[test]
    fn a_parent_title_with_a_colon_stays_a_card() -> Result<(), String> {
        let blocks = transcript_blocks(&[named_card("call-9", "Run echo a: b")]);
        let Block::Card(index) = blocks.first().ok_or("missing block")? else {
            return Err(format!(
                "block was {}",
                blocks.first().map(block_label).unwrap_or_default()
            ));
        };
        if *index != 0 || blocks.len() != 1 {
            return Err(format!("blocks were {}", blocks.len()));
        }
        Ok(())
    }

    #[test]
    fn sub_agent_card_strips_the_owner_prefix() -> Result<(), String> {
        let card = ToolCard {
            id: "agent-abc-call-3".to_string(),
            title: "Project inventory: Read README.md".to_string(),
            input: String::new(),
            output: String::new(),
            changes: Vec::new(),
        };
        let (agent_id, name, action) = sub_agent_card(&card).ok_or("missing agent")?;
        if agent_id != "abc" || name != "Project inventory" || action != "Read README.md" {
            return Err(format!("{agent_id} / {name} / {action}"));
        }
        let bare = ToolCard {
            id: "agent-abc-call-3".to_string(),
            title: "Read README.md".to_string(),
            input: String::new(),
            output: String::new(),
            changes: Vec::new(),
        };
        let (_, name, action) = sub_agent_card(&bare).ok_or("missing fallback")?;
        if name != "Agent" || action != "Read README.md" {
            return Err(format!("{name} / {action}"));
        }
        if sub_agent_card(&ToolCard {
            id: "call-9".to_string(),
            title: "Run echo a: b".to_string(),
            input: String::new(),
            output: String::new(),
            changes: Vec::new(),
        })
        .is_some()
        {
            return Err("a parent call was treated as a child".to_string());
        }
        Ok(())
    }

    #[test]
    fn a_tool_run_waits_then_shows_the_latest() -> Result<(), String> {
        let lines = vec![
            Entry::User("go".to_string()),
            plain_tool("shell call one"),
            plain_tool("grep call two"),
            Entry::Reply("done".to_string()),
            plain_tool("read call three"),
        ];
        let blocks = transcript_blocks(&lines);
        if blocks.len() != 4 {
            return Err(format!("block count was {}", blocks.len()));
        }
        let Block::Tools { start, items } = &blocks[1] else {
            return Err("the first tools were not grouped".to_string());
        };
        if *start != 1 || items.len() != 2 || items[1] != "grep call two" {
            return Err("the first group was wrong".to_string());
        }
        let Block::Tools { start, items } = &blocks[3] else {
            return Err("the later tool was grouped with the first run".to_string());
        };
        if *start != 4 || items.len() != 1 {
            return Err("the later group was wrong".to_string());
        }
        let mut face = ToolFace::new();
        face.note(1, 1);
        face.note(1, 2);
        if face.label_at(1, 2) != 0 {
            return Err("the label jumped before the delay".to_string());
        }
        if face.tick() {
            return Err("the first tick settled".to_string());
        }
        if !face.tick() || face.label_at(1, 2) != 1 {
            return Err("the label did not move to the latest tool".to_string());
        }
        Ok(())
    }

    #[test]
    fn a_tool_row_summary_stays_on_one_line() -> Result<(), String> {
        let raw = "{\n  \"path\": \"test.txt\",\n  \"content\": \"hi\"\n}";
        let line = clip_preview(raw);
        if line.contains('\n') {
            return Err(format!("the summary kept a newline: {line}"));
        }
        if !line.contains("test.txt") {
            return Err(format!("the summary dropped the path: {line}"));
        }
        Ok(())
    }

    #[test]
    fn a_tool_body_keeps_each_source_line() -> Result<(), String> {
        let lines = tool_text_lines("{\n  \"scope\": []\n}\n");
        if lines != ["{", "  \"scope\": []", "}", " "] {
            return Err(format!("lines were {lines:?}"));
        }
        if tool_text_lines("") != ["(empty)"] {
            return Err("an empty body was not marked".to_string());
        }
        Ok(())
    }

    #[test]
    fn a_tool_row_hides_json_and_a_single_step_has_no_menu() -> Result<(), String> {
        let line = visible_tool_line(
            r#"Create test.txt: Write test.txt {"path":"test.txt","content":"hello"}"#,
        );
        if line.contains('{') || line.contains("hello") {
            return Err(format!("the row still shows code: {line}"));
        }
        if line != "Create test.txt: Write test.txt" {
            return Err(format!("the action was {line}"));
        }
        let cut = visible_tool_line(r#"Create test.txt: List . { "ok": true, "path": ".""#);
        if cut != "Create test.txt: List ." {
            return Err(format!("a cut-off object stayed visible: {cut}"));
        }
        let starting = agent_rows(
            &[r#"Spawn: Create test.txt {"action":"spawn"}"#.to_string()],
            "harn",
        );
        let spawned = starting
            .iter()
            .find(|row| row.name == "Create test.txt")
            .ok_or("missing agent")?;
        if !spawned.tools.is_empty() || spawned.summary != "Starting" {
            return Err(format!(
                "a starting agent offered a menu: {} / {}",
                spawned.summary,
                spawned.tools.len()
            ));
        }
        let rows = agent_rows(
            &[
                r#"Spawn: Create test.txt {"action":"spawn"}"#.to_string(),
                r#"Wait for agents {"action":"wait","id":"abc"}"#.to_string(),
                line.clone(),
            ],
            "harn",
        );
        let writer = rows
            .iter()
            .find(|row| row.name == "Create test.txt")
            .ok_or("missing writer")?;
        if writer.tools.len() != 1 {
            return Err(format!(
                "a single step became a menu: {}",
                writer.tools.len()
            ));
        }
        if rows.iter().any(|row| {
            row.name.contains('{')
                || row.summary.contains('{')
                || row.tools.iter().any(|tool| tool.contains('{'))
        }) {
            return Err(format!("a row kept JSON: {rows:?}"));
        }
        Ok(())
    }

    #[test]
    fn each_agent_keeps_its_own_summary() -> Result<(), String> {
        let items = vec![
            "Spawn: create worktree file, check the file".to_string(),
            "List agents".to_string(),
            "create worktree file: Write WORKTREE_TEST.txt".to_string(),
            "Wait for agents".to_string(),
            "check the file: Read WORKTREE_TEST.txt".to_string(),
            "List agents".to_string(),
        ];
        let rows = agent_rows(&items, "Harn");
        if rows.len() != 3 {
            return Err(format!("agent count was {}", rows.len()));
        }
        if rows[0].name != "Harn" || rows[0].summary != "List agents" {
            return Err(format!("harn was {} / {}", rows[0].name, rows[0].summary));
        }
        if rows[1].name != "create worktree file" || rows[1].summary != "Write WORKTREE_TEST.txt" {
            return Err(format!(
                "implementer was {} / {}",
                rows[1].name, rows[1].summary
            ));
        }
        if rows[2].name != "check the file" || rows[2].summary != "Read WORKTREE_TEST.txt" {
            return Err(format!("tester was {} / {}", rows[2].name, rows[2].summary));
        }
        Ok(())
    }

    #[gpui_kit::test]
    fn composer_submit_mention_insert_and_safe_text_view_links(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::base::Root;
        use gpui_kit::{AppContext as _, Entity, px, size};
        use mancer_protocol::TurnSource;

        use crate::desk::dock::{DeskGlobal, MancerWorkspace, register_all_panels};
        use crate::mention::Mention;
        use crate::session::{Command, Link};

        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::theme::apply_mancer_theme(cx);
            register_all_panels(cx);
        });

        let (link, rx) = Link::pair();
        let desk_holder: std::rc::Rc<std::cell::RefCell<Option<Entity<crate::desk::Desk>>>> =
            std::rc::Rc::new(std::cell::RefCell::new(None));
        let desk_slot = desk_holder.clone();
        let link_cell = std::rc::Rc::new(std::cell::RefCell::new(Some(link)));
        let (_, cx) = cx.add_window_view(move |window, cx| {
            let link = match link_cell.borrow_mut().take() {
                Some(link) => link,
                None => Link::pair().0,
            };
            let desk = cx.new(|cx| crate::desk::Desk::build_for_window(link, window, cx));
            cx.set_global(DeskGlobal(desk.clone()));
            let workspace =
                cx.new(|cx| MancerWorkspace::new_with_layout(desk.clone(), false, window, cx));
            *desk_slot.borrow_mut() = Some(desk);
            Root::new(workspace, window, cx)
        });
        cx.simulate_resize(size(px(1200.), px(800.)));
        cx.run_until_parked();

        let Some(desk) = desk_holder.borrow_mut().take() else {
            panic!("desk was not initialized");
        };

        // Test @ mention insertion into TextareaState.
        cx.update(|window, cx| {
            desk.update(cx, |desk, cx| {
                desk.composer.update(cx, |composer, cx| {
                    composer.set_value("Read @ma", window, cx);
                });
                desk.mention = Some(Mention {
                    start: 5,
                    end: 8,
                    query: "ma".to_string(),
                });
                desk.pick_path("src/main.rs".to_string(), window, cx);
                let value = desk.composer.read(cx).value().to_string();
                assert!(
                    value.contains("src/main.rs"),
                    "composer value did not insert mention: {value}"
                );
            });
        });

        // Test submitting composer text dispatches Command::Prompt.
        cx.update(|window, cx| {
            desk.update(cx, |desk, cx| {
                desk.thread.target = Some(TurnSource::Chief {
                    thread_id: "thread-1".to_string(),
                });
                desk.composer.update(cx, |composer, cx| {
                    composer.set_value("Check src/main.rs", window, cx);
                });
                desk.send_draft(window, cx);
            });
        });
        let mut saw_prompt = false;
        while let Ok(cmd) = rx.try_recv() {
            if let Command::Prompt { text, .. } = cmd {
                assert_eq!(text, "Check src/main.rs");
                saw_prompt = true;
            }
        }
        assert!(saw_prompt, "send_draft() did not emit Command::Prompt");

        // Test TextView sync + link filtering on assistant reply.
        let ok_link = gpui_kit::base::text::Link::new("https://example.com/docs");
        assert!(safe_text_view_link(&ok_link).is_some());
        let file_link = gpui_kit::base::text::Link::new("file:///etc/passwd");
        assert!(safe_text_view_link(&file_link).is_none());
        let js_link = gpui_kit::base::text::Link::new("javascript:alert(1)");
        assert!(safe_text_view_link(&js_link).is_none());

        cx.update(|window, cx| {
            desk.update(cx, |desk, cx| {
                desk.lines.push(Entry::Reply(
                    "See [good](https://example.com) and [bad](file:///etc/passwd)".to_string(),
                ));
                desk.sync_transcript_states(cx);
                assert!(!desk.reply_views.is_empty());
            });
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn reply_markdown_wraps_inside_the_thread_column(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::component::text::TextViewState;
        use gpui_kit::{AppContext as _, Entity, ParentElement as _, Render, Styled as _, div, px};

        use super::{TranscriptRow, render_transcript_row};

        use crate::desk::pane::THREAD_COLUMN_WIDTH;
        use crate::session::Link;

        struct ReplyProbe {
            desk: Entity<crate::desk::Desk>,
            state: Entity<TextViewState>,
        }

        impl Render for ReplyProbe {
            fn render(
                &mut self,
                _: &mut gpui_kit::Window,
                cx: &mut gpui_kit::Context<Self>,
            ) -> impl gpui_kit::IntoElement {
                let row = TranscriptRow::Reply {
                    index: 0,
                    text: String::new(),
                    state: self.state.clone(),
                    show_actions: true,
                    can_retry: false,
                };
                div()
                    .w(px(THREAD_COLUMN_WIDTH))
                    .h(px(700.))
                    .child(render_transcript_row(&row, 0, &self.desk, cx))
            }
        }

        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::theme::apply_mancer_theme(cx);
        });

        let bullet = format!(
            "- The daemon owns `mancerd` and listens on a private socket. {}",
            "newline-delimited JSON-RPC ".repeat(16)
        );
        let (_, cx) = cx.add_window_view(move |window, cx| {
            let desk = cx.new(|cx| crate::desk::Desk::build_for_window(Link::pair().0, window, cx));
            let state = cx.new(|cx| TextViewState::markdown(&bullet, cx));
            ReplyProbe { desk, state }
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });

        let bounds = cx
            .debug_bounds("reply-body")
            .unwrap_or_else(|| panic!("reply body is on screen"));
        assert!(
            bounds.size.width <= px(THREAD_COLUMN_WIDTH + 1.),
            "reply width {:?} is wider than the thread column",
            bounds.size.width
        );
        assert!(
            bounds.size.height > px(80.),
            "reply height {:?} means the markdown did not wrap",
            bounds.size.height
        );
    }

    #[test]
    fn a_tool_ask_shows_its_name() -> Result<(), String> {
        let request = PermissionRequest {
            id: RequestId::new("ask").map_err(|error| error.to_string())?,
            source: mancer_protocol::RequestSource::Chief {
                thread_id: "main".to_string(),
            },
            kind: ToolKind::Execute,
            title: "dispatch: This tool is not in the default read-only set.".to_string(),
            command: None,
            path: None,
            project: None,
            resource: None,
            input: String::new(),
            expires_unix: None,
            requires_human: false,
        };
        let label = describe(&request);
        if label != request.title {
            return Err(label);
        }
        Ok(())
    }

    #[gpui_kit::test]
    fn retry_from_drops_tail_and_emits_resume_user_only_on_chief_or_bot(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use gpui_kit::base::Root;
        use gpui_kit::{AppContext as _, Entity};
        use mancer_protocol::TurnSource;

        use super::{Entry, TranscriptRow};
        use crate::desk::dock::{DeskGlobal, MancerWorkspace, register_all_panels};
        use crate::session::{Command, Link};

        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::theme::apply_mancer_theme(cx);
            register_all_panels(cx);
        });

        let (link, rx) = Link::pair();
        let desk_holder: std::rc::Rc<std::cell::RefCell<Option<Entity<crate::desk::Desk>>>> =
            std::rc::Rc::new(std::cell::RefCell::new(None));
        let desk_slot = desk_holder.clone();
        let link_cell = std::rc::Rc::new(std::cell::RefCell::new(Some(link)));
        let (_, cx) = cx.add_window_view(move |window, cx| {
            let link = link_cell
                .borrow_mut()
                .take()
                .unwrap_or_else(|| Link::pair().0);
            let desk = cx.new(|cx| crate::desk::Desk::build_for_window(link, window, cx));
            cx.set_global(DeskGlobal(desk.clone()));
            let workspace =
                cx.new(|cx| MancerWorkspace::new_with_layout(desk.clone(), false, window, cx));
            *desk_slot.borrow_mut() = Some(desk);
            Root::new(workspace, window, cx)
        });
        cx.run_until_parked();

        let Some(desk) = desk_holder.borrow_mut().take() else {
            panic!("desk was initialized");
        };

        // Agent threads hide retry and ignore retry_from.
        cx.update(|_, cx| {
            desk.update(cx, |desk, cx| {
                desk.thread.target = Some(TurnSource::Agent {
                    agent: "harn".to_string(),
                    thread_id: "t-1".to_string(),
                });
                desk.lines = vec![
                    Entry::User("first".to_string()),
                    Entry::Reply("answer".to_string()),
                ];
                let rows = desk.sync_transcript_states(cx);
                assert!(matches!(
                    rows[0],
                    TranscriptRow::User {
                        can_retry: false,
                        ..
                    }
                ));
                assert!(matches!(
                    rows[1],
                    TranscriptRow::Reply {
                        can_retry: false,
                        ..
                    }
                ));
                desk.retry_from(0, cx);
                assert_eq!(desk.lines.len(), 2);
            });
        });
        assert!(rx.try_recv().is_err());

        // Chief threads expose retry, drop the tail, keep one user row, and send resume_user.
        cx.update(|_, cx| {
            desk.update(cx, |desk, cx| {
                desk.thread.target = Some(TurnSource::Chief {
                    thread_id: "main".to_string(),
                });
                desk.lines = vec![
                    Entry::User("first ask".to_string()),
                    Entry::Note("missing API key".into()),
                    Entry::User("try again".to_string()),
                    Entry::Reply("What would you like me to try again?".to_string()),
                ];
                let rows = desk.sync_transcript_states(cx);
                assert!(matches!(
                    rows[0],
                    TranscriptRow::User {
                        can_retry: true,
                        ..
                    }
                ));
                assert!(matches!(
                    rows[3],
                    TranscriptRow::Reply {
                        can_retry: true,
                        ..
                    }
                ));

                desk.retry_from(0, cx);
                assert_eq!(desk.lines.len(), 1);
                assert!(matches!(&desk.lines[0], Entry::User(text) if text == "first ask"));
            });
        });

        let cmd = match rx.try_recv() {
            Ok(cmd) => cmd,
            Err(err) => panic!("retry emitted Command::Prompt: {err}"),
        };
        assert!(matches!(
            cmd,
            Command::Prompt {
                target: TurnSource::Chief { thread_id },
                text,
                resume_user: Some(0),
            } if thread_id == "main" && text == "first ask"
        ));
    }

    #[gpui::test]
    fn step_list_scrolls_inside_message_scroller_without_pushing_content_down(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::{
            AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
            ParentElement as _, Render, ScrollDelta, ScrollEvent, SharedString, Styled as _, div,
            point, px,
        };
        use gpui_kit::component::collapsible::Collapsible;
        use gpui_kit::component::message_scroller::{MessageScroller, MessageScrollerState};
        use gpui_kit::component::v_flex;

        use super::step_list_container;

        struct StepListHarness {
            scroller: Entity<MessageScrollerState>,
        }

        impl Render for StepListHarness {
            fn render(
                &mut self,
                _window: &mut gpui::Window,
                _cx: &mut Context<Self>,
            ) -> impl IntoElement {
                let scroller = MessageScroller::new(
                    "test-transcript",
                    self.scroller.clone(),
                    |index, _window, _cx| match index {
                        0 => div()
                            .h(px(400.))
                            .child("Earlier message")
                            .into_any_element(),
                        1 => Collapsible::new()
                            .open(true)
                            .motion_id("test-agent-col")
                            .w_full()
                            .gap_1()
                            .child(
                                div()
                                    .debug_selector(|| "trigger".to_string())
                                    .h(px(28.))
                                    .child("Review code"),
                            )
                            .content(step_list_container(
                                SharedString::from("test-step-list"),
                                20,
                                v_flex().w_full().gap_1().children((0..20).map(|idx| {
                                    div()
                                        .debug_selector(move || format!("step-row-{idx}"))
                                        .h(px(28.))
                                        .child(format!("Read file_{idx}.rs"))
                                })),
                            ))
                            .into_any_element(),
                        _ => div()
                            .debug_selector(|| "below-row".to_string())
                            .h(px(40.))
                            .child("Content below")
                            .into_any_element(),
                    },
                );
                div().size_full().child(scroller)
            }
        }

        cx.update(gpui_kit::init);
        let scroller_holder: std::rc::Rc<std::cell::RefCell<Option<Entity<MessageScrollerState>>>> =
            std::rc::Rc::new(std::cell::RefCell::new(None));
        let scroller_slot = scroller_holder.clone();
        let (_, cx) = cx.add_window_view(|_, cx| {
            let scroller = cx.new(|cx| MessageScrollerState::new(3, cx));
            *scroller_slot.borrow_mut() = Some(scroller.clone());
            StepListHarness { scroller }
        });
        cx.update(|window, cx| {
            _ = window.draw(cx);
        });
        let _ = cx.refresh();
        cx.update(|window, cx| {
            _ = window.draw(cx);
        });
        let _ = cx.refresh();
        cx.update(|window, cx| {
            _ = window.draw(cx);
        });

        let Some(row0_before) = cx.debug_bounds("step-row-0") else {
            panic!("step-row-0 should be painted");
        };
        let Some(below_bounds) = cx.debug_bounds("below-row") else {
            panic!("below-row should be painted");
        };
        // Expanded list stays bounded around STEP_LIST_SCROLL_MAX_H instead of pushing below-row down by 20 rows (~640px).
        let list_span = below_bounds.origin.y - row0_before.origin.y;
        assert!(
            list_span >= px(160.) && list_span < px(220.),
            "expanded step list height out of expected bounded range: span={list_span:?}"
        );

        let Some(scroller) = scroller_holder.borrow().clone() else {
            panic!("scroller initialized");
        };
        let outer_before = cx.read(|cx| scroller.read(cx).logical_scroll_top());

        // Scroll downward with a pixel-delta trackpad gesture inside the step list.
        let scroll_point = point(
            row0_before.origin.x + px(40.),
            row0_before.origin.y + px(40.),
        );
        cx.simulate_event(ScrollEvent {
            position: scroll_point,
            delta: ScrollDelta::Pixels(point(px(0.), px(-120.))),
            ..Default::default()
        });
        cx.update(|window, cx| {
            _ = window.draw(cx);
        });

        let Some(row0_after_pixels) = cx.debug_bounds("step-row-0") else {
            panic!("step-row-0 bounds after pixel scroll");
        };
        assert!(
            row0_after_pixels.origin.y < row0_before.origin.y - px(50.),
            "step list did not scroll on pixel wheel: before={row0_before:?}, after={row0_after_pixels:?}"
        );

        // Scroll further downward with a line-delta mouse wheel inside the step list.
        cx.simulate_event(ScrollEvent {
            position: scroll_point,
            delta: ScrollDelta::Lines(point(0.0, -3.0)),
            ..Default::default()
        });
        cx.update(|window, cx| {
            _ = window.draw(cx);
        });

        let Some(row0_after_lines) = cx.debug_bounds("step-row-0") else {
            panic!("step-row-0 bounds after line scroll");
        };
        let outer_after = cx.read(|cx| scroller.read(cx).logical_scroll_top());

        assert!(
            row0_after_lines.origin.y < row0_after_pixels.origin.y - px(10.),
            "step list did not scroll on line wheel: before={row0_after_pixels:?}, after={row0_after_lines:?}"
        );
        assert_eq!(
            outer_after.item_ix, outer_before.item_ix,
            "outer MessageScroller should not have scrolled while scrolling the step list"
        );
        assert_eq!(
            outer_after.offset_in_item, outer_before.offset_in_item,
            "outer MessageScroller offset changed while scrolling the step list"
        );
    }

    #[gpui::test]
    fn waiting_row_stays_while_the_turn_runs(cx: &mut gpui::TestAppContext) {
        use gpui::{Context, Entity, Render, Window, div, prelude::*};
        use mancer_protocol::TurnSource;

        use super::{Entry, ToolCard, TranscriptRow};
        use crate::session::Link;

        struct WaitProbe {
            desk: Entity<crate::desk::Desk>,
        }

        impl Render for WaitProbe {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div()
            }
        }

        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::theme::apply_mancer_theme(cx);
        });

        let target = TurnSource::Agent {
            agent: "harn".to_string(),
            thread_id: "t-wait".to_string(),
        };
        let (view, cx) = cx.add_window_view({
            let target = target.clone();
            move |window, cx| {
                let desk = cx.new(|cx| {
                    let mut desk = crate::desk::Desk::build_for_window(Link::pair().0, window, cx);
                    desk.thread.target = Some(target.clone());
                    desk.thread.chosen = true;
                    desk.lines = vec![
                        Entry::User("implement".to_string()),
                        Entry::Tool(ToolCard {
                            id: "agent-1-call-1".to_string(),
                            title: "Combo impl: Read README.md".to_string(),
                            input: String::new(),
                            output: "ok".to_string(),
                            changes: Vec::new(),
                        }),
                    ];
                    desk.runs.insert(
                        target,
                        crate::desk::ActiveRun {
                            title: "harn".to_string(),
                            lines: Vec::new(),
                            tools: super::ToolFace::new(),
                            held: String::new(),
                            tool_open: None,
                            open_tool: None,
                            agent_open: None,
                            parked: false,
                            seeded_from_history: true,
                            received_chunk: true,
                        },
                    );
                    desk
                });
                WaitProbe { desk }
            }
        });

        let wait_after_finished_tool = cx.update(|_, cx| {
            view.update(cx, |probe, cx| {
                probe.desk.update(cx, |desk, cx| {
                    matches!(
                        desk.sync_transcript_states(cx).last(),
                        Some(TranscriptRow::Waiting)
                    )
                })
            })
        });
        assert!(
            wait_after_finished_tool,
            "a running turn hid Thinking after a finished tool"
        );

        cx.update(|_, cx| {
            view.update(cx, |probe, cx| {
                probe.desk.update(cx, |desk, cx| {
                    desk.lines.push(Entry::Tool(ToolCard {
                        id: "agent-1-call-2".to_string(),
                        title: "Combo impl: Read features.py".to_string(),
                        input: String::new(),
                        output: String::new(),
                        changes: Vec::new(),
                    }));
                    cx.notify();
                });
            });
        });
        let wait_during_running_tool = cx.update(|_, cx| {
            view.update(cx, |probe, cx| {
                probe.desk.update(cx, |desk, cx| {
                    matches!(
                        desk.sync_transcript_states(cx).last(),
                        Some(TranscriptRow::Waiting)
                    )
                })
            })
        });
        assert!(
            wait_during_running_tool,
            "a running tool hid the Thinking row and the transcript jumped"
        );

        cx.update(|_, cx| {
            view.update(cx, |probe, cx| {
                probe.desk.update(cx, |desk, cx| {
                    if let Some(Entry::Tool(card)) = desk.lines.last_mut() {
                        card.output = "ok".to_string();
                    }
                    cx.notify();
                });
            });
        });
        let wait_after_second_tool = cx.update(|_, cx| {
            view.update(cx, |probe, cx| {
                probe.desk.update(cx, |desk, cx| {
                    matches!(
                        desk.sync_transcript_states(cx).last(),
                        Some(TranscriptRow::Waiting)
                    )
                })
            })
        });
        assert!(
            wait_after_second_tool,
            "Thinking left after the tool finished"
        );

        cx.update(|_, cx| {
            view.update(cx, |probe, cx| {
                probe.desk.update(cx, |desk, cx| {
                    desk.runs.clear();
                    cx.notify();
                });
            });
        });
        let wait_after_turn = cx.update(|_, cx| {
            view.update(cx, |probe, cx| {
                probe.desk.update(cx, |desk, cx| {
                    matches!(
                        desk.sync_transcript_states(cx).last(),
                        Some(TranscriptRow::Waiting)
                    )
                })
            })
        });
        assert!(!wait_after_turn, "Thinking stayed after the turn ended");
    }

    #[gpui::test]
    fn shrinking_waiting_row_splices_without_resetting_scroll_position(
        cx: &mut gpui::TestAppContext,
    ) {
        use std::rc::Rc;

        use gpui::{Context, Entity, Render, Window, div, prelude::*, px};
        use gpui_kit::component::message_scroller::MessageScroller;
        use mancer_protocol::TurnSource;

        use super::{Entry, ToolCard, render_transcript_row};
        use crate::session::Link;

        struct TranscriptProbe {
            desk: Entity<crate::desk::Desk>,
        }

        impl Render for TranscriptProbe {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let rows = Rc::new(
                    self.desk
                        .update(cx, |desk, cx| desk.sync_transcript_states(cx)),
                );
                let scroller = self.desk.read(cx).scroller.clone();
                let desk_handle = self.desk.clone();
                div().w(px(720.)).h(px(260.)).child(MessageScroller::new(
                    "transcript-probe",
                    scroller,
                    move |index, _, cx| {
                        let Some(row) = rows.get(index) else {
                            return div().into_any_element();
                        };
                        render_transcript_row(row, index, &desk_handle, cx)
                    },
                ))
            }
        }

        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::theme::apply_mancer_theme(cx);
        });

        let target = TurnSource::Chief {
            thread_id: "main".to_string(),
        };
        let (view, cx) = cx.add_window_view({
            let target = target.clone();
            move |window, cx| {
                let desk = cx.new(|cx| {
                    let mut desk = crate::desk::Desk::build_for_window(Link::pair().0, window, cx);
                    desk.thread.target = Some(target.clone());
                    desk.thread.chosen = true;
                    for i in 0..8 {
                        desk.lines.push(Entry::User(format!("User turn {i}")));
                        desk.lines
                            .push(Entry::Reply(format!("Assistant reply {i}\nline 2\nline 3")));
                    }
                    desk.lines.push(Entry::Tool(ToolCard {
                        id: "agent-1-call-1".to_string(),
                        title: "Gates evidence: Reading host.rs".to_string(),
                        input: String::new(),
                        output: "ok".to_string(),
                        changes: Vec::new(),
                    }));
                    desk.runs.insert(
                        target,
                        crate::desk::ActiveRun {
                            title: "Chief".to_string(),
                            lines: Vec::new(),
                            tools: super::ToolFace::new(),
                            held: String::new(),
                            tool_open: None,
                            open_tool: None,
                            agent_open: None,
                            parked: false,
                            seeded_from_history: true,
                            received_chunk: true,
                        },
                    );
                    desk
                });
                TranscriptProbe { desk }
            }
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            _ = window.draw(cx);
        });

        let scroller = cx.read(|cx| view.read(cx).desk.read(cx).scroller.clone());
        let len_with_wait = cx.read(|cx| scroller.read(cx).item_count());

        // Scroll up to read earlier messages; tail following must stop.
        cx.update(|window, cx| {
            scroller.update(cx, |s, cx| {
                assert!(s.scroll_to_item(2, cx));
            });
            _ = window.draw(cx);
        });
        cx.run_until_parked();

        let (following_before, top_before) = cx.read(|cx| {
            let s = scroller.read(cx);
            (s.is_following_tail(), s.logical_scroll_top())
        });
        assert!(
            !following_before,
            "scrolled-up reader stopped tail following"
        );
        assert_eq!(top_before.item_ix, 2);

        // A later running tool stays in the same agent card. The wait row stays.
        cx.update(|window, cx| {
            view.update(cx, |probe, cx| {
                probe.desk.update(cx, |desk, cx| {
                    desk.lines.push(Entry::Tool(ToolCard {
                        id: "agent-1-call-2".to_string(),
                        title: "Gates evidence: Reading tests.rs".to_string(),
                        input: String::new(),
                        output: String::new(),
                        changes: Vec::new(),
                    }));
                    cx.notify();
                });
                cx.notify();
            });
            _ = window.draw(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            _ = window.draw(cx);
        });

        let (len_after_tool, following_after, top_after) = cx.read(|cx| {
            let s = scroller.read(cx);
            (
                s.item_count(),
                s.is_following_tail(),
                s.logical_scroll_top(),
            )
        });
        assert_eq!(len_after_tool, len_with_wait);
        assert!(
            !following_after,
            "a running tool reset scroll back to tail following"
        );
        assert_eq!(
            top_after.item_ix, top_before.item_ix,
            "a running tool jumped scroll item from {} to {}",
            top_before.item_ix, top_after.item_ix
        );
    }
}
