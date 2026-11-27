//! Transcript lines, tool groups, and agent rows.

use std::collections::HashMap;

use gpui::{AnyElement, Context, MouseButton, SharedString, div, prelude::*, px};
use mancer_protocol::{MemoryMarker, PermissionRequest};

use crate::composer::Composer;
use crate::markdown;
use crate::mention::{Mention, insert_mention};
use crate::style;

use super::Desk;

#[derive(Clone, Debug)]
pub(super) struct ToolCard {
    pub(super) id: String,
    pub(super) title: String,
    pub(super) input: String,
    pub(super) output: String,
}

pub(super) fn plain_tool(title: &str) -> Entry {
    Entry::Tool(ToolCard {
        id: String::new(),
        title: title.to_string(),
        input: String::new(),
        output: String::new(),
    })
}

/// The model has not written a reply, a thought, or a tool yet.
///
/// Memory marks and notes sit after the answer. They do not bring the wait label back.
pub(super) fn awaiting_model(lines: &[Entry]) -> bool {
    for entry in lines.iter().rev() {
        match entry {
            Entry::Memory(_) | Entry::Note(_) => continue,
            Entry::Reply(_) | Entry::Thinking(_) | Entry::Tool(_) => return false,
            Entry::User(_) => return true,
        }
    }
    true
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
    if sending && let Some(Entry::Reply(current)) = lines.last_mut() {
        current.push_str(text);
        return;
    }
    lines.push(Entry::Reply(text.to_string()));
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
    Tools { start: usize, items: Vec<String> },
    Card(usize),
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
    let mut index = 0;
    while index < lines.len() {
        if let Entry::Tool(card) = &lines[index] {
            if !card.id.is_empty() {
                blocks.push(Block::Card(index));
                index += 1;
                continue;
            }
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
        } else {
            blocks.push(Block::Line(index));
            index += 1;
        }
    }
    blocks
}

pub(super) fn tool_menu(
    cx: &mut Context<Desk>,
    start: usize,
    items: &[String],
    _shown: usize,
    open: bool,
) -> AnyElement {
    let mut column = div().w_full().flex().flex_col().gap_2();
    for (index, text) in items.iter().enumerate() {
        column = column.child(
            style::quiet_line(SharedString::from(format!("tool-head-{start}-{index}")))
                .child(style::disclosure_line(open, text.clone()))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |desk, _, _, cx| {
                        desk.toggle_tools(start);
                        cx.notify();
                    }),
                ),
        );
    }
    column.into_any_element()
}

pub(super) struct AgentRow {
    pub(super) name: String,
    pub(super) summary: String,
    pub(super) tools: Vec<String>,
}

pub(super) fn agent_rows(items: &[String], fallback: &str) -> Vec<AgentRow> {
    let mut rows = Vec::new();
    for text in items {
        if let Some(names) = text.strip_prefix("Spawn: ") {
            note_agent(&mut rows, fallback, text, text);
            for name in names.split(", ") {
                let name = name.trim();
                if !name.is_empty() {
                    note_new_agent(&mut rows, name);
                }
            }
        } else if parent_tool(text) {
            note_agent(&mut rows, fallback, text, text);
        } else if let Some((name, action)) = text.split_once(": ") {
            let name = name.trim();
            let action = action.trim();
            if !name.is_empty() && !action.is_empty() {
                note_agent(&mut rows, name, action, text);
            } else {
                note_agent(&mut rows, fallback, text, text);
            }
        } else {
            note_agent(&mut rows, fallback, text, text);
        }
    }
    rows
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

pub(super) fn agent_board(
    cx: &mut Context<Desk>,
    start: usize,
    agents: &[AgentRow],
    open: Option<&(usize, String)>,
) -> AnyElement {
    let mut column = div().flex().flex_col().gap_1();
    for agent in agents {
        let shown = open.is_some_and(|(at, name)| *at == start && name == &agent.name);
        let name = agent.name.clone();
        let toggle_name = name.clone();
        let summary: SharedString = agent.summary.clone().into();
        column = column.child(
            style::hover_row(SharedString::from(format!("agent-{start}-{name}")))
                .flex()
                .items_center()
                .gap_2()
                .w_full()
                .child(style::disclosure(shown))
                .child(
                    style::line_ink(name.clone())
                        .flex_shrink_0()
                        .text_sm()
                        .text_color(style::text()),
                )
                .child(
                    style::line_ink(summary)
                        .flex_1()
                        .min_w(px(0.))
                        .text_sm()
                        .text_color(style::muted())
                        .truncate(),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |desk, _, _, cx| {
                        desk.toggle_agent(start, toggle_name.clone());
                        cx.notify();
                    }),
                ),
        );
        if shown && !agent.tools.is_empty() {
            let mut list = div()
                .id(SharedString::from(format!("agent-tools-{start}-{name}")))
                .max_h(px(220.))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_1()
                .pl_3();
            for text in &agent.tools {
                list = list.child(
                    div()
                        .text_sm()
                        .py_1()
                        .text_color(style::muted())
                        .child(style::disclosure_line(false, text.clone())),
                );
            }
            column = column.child(list);
        }
    }
    column.into_any_element()
}

pub(super) fn tool_card(cx: &mut Context<Desk>, card: &ToolCard, open: bool) -> AnyElement {
    let id = card.id.clone();
    let label = tool_card_label(card, open);
    let mut column = if open {
        style::panel()
    } else {
        div().w_full().min_w(px(0.)).flex().flex_col().gap_1()
    };
    column = column.child(
        style::quiet_line(SharedString::from(format!("tool-card-{id}")))
            .child(style::disclosure_line(open, label))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |desk, _, _, cx| {
                    desk.toggle_card(id.clone());
                    cx.notify();
                }),
            ),
    );
    if open {
        column = column.child(tool_section(&card.id, "input", "Raw Input", &card.input));
        column = column.child(tool_section(&card.id, "output", "Output", &card.output));
    }
    column.into_any_element()
}

fn tool_card_label(card: &ToolCard, open: bool) -> String {
    if open {
        return card.title.clone();
    }
    let args = compact_tool_preview(&card.input, 96);
    if args.is_empty() {
        card.title.clone()
    } else {
        format!("{}  {args}", card.title)
    }
}

fn compact_tool_preview(raw: &str, max_chars: usize) -> String {
    let mut collapsed = String::new();
    let mut prev_space = false;
    for ch in raw.trim().chars() {
        if ch.is_whitespace() {
            if !prev_space {
                collapsed.push(' ');
                prev_space = true;
            }
        } else {
            collapsed.push(ch);
            prev_space = false;
        }
        if collapsed.chars().count() >= max_chars {
            collapsed.push('…');
            break;
        }
    }
    collapsed
}

pub(super) fn tool_section(card_id: &str, kind: &str, label: &str, text: &str) -> AnyElement {
    let lines = tool_text_lines(text);
    let mut body = style::code_well()
        .id(SharedString::from(format!("tool-{kind}-{card_id}")))
        .max_h(px(180.))
        .overflow_y_scroll()
        .text_xs();
    for (index, line) in lines.iter().enumerate() {
        body = body.child(
            div()
                .id(SharedString::from(format!(
                    "tool-{kind}-line-{card_id}-{index}"
                )))
                .w_full()
                .min_w(px(0.))
                .whitespace_normal()
                .child(line.clone()),
        );
    }
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap_1()
        .px_1()
        .child(style::meta(label.to_string()))
        .child(body)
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

pub(super) fn draw_entry(entry: &Entry) -> AnyElement {
    match entry {
        Entry::User(text) => div()
            .w_full()
            .flex()
            .justify_end()
            .child(
                style::bubble().children(
                    tool_text_lines(text)
                        .into_iter()
                        .map(|line| div().child(line)),
                ),
            )
            .into_any_element(),
        Entry::Note(text) => div()
            .text_sm()
            .text_color(style::muted())
            .child(text.clone())
            .into_any_element(),
        Entry::Reply(source) => markdown::view(source).into_any_element(),
        Entry::Thinking(text) => div()
            .text_sm()
            .italic()
            .text_color(style::muted())
            .flex()
            .flex_col()
            .gap_1()
            .children(text.lines().map(|line| div().child(line.to_string())))
            .into_any_element(),
        Entry::Tool(card) => div()
            .w_full()
            .text_sm()
            .text_color(style::muted())
            .child(style::disclosure_line(false, card.title.clone()))
            .into_any_element(),
        Entry::Memory(marker) => div()
            .text_sm()
            .text_color(style::muted())
            .child(memory_mark(*marker))
            .into_any_element(),
    }
}

pub(super) fn memory_mark(marker: MemoryMarker) -> &'static str {
    match marker {
        MemoryMarker::Saved => "✓ saved",
        MemoryMarker::Injected => "↓ injected",
    }
}

pub(super) fn thinking_label(phase: u8) -> SharedString {
    match phase {
        0 => "Thinking.",
        1 => "Thinking..",
        _ => "Thinking...",
    }
    .into()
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

pub(super) fn composer_insert(
    composer: &Composer,
    mention: &Mention,
    path: &str,
) -> (String, usize) {
    insert_mention(composer.text(), mention, path)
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
    use mancer_protocol::{PermissionRequest, RequestId, ToolKind};

    use mancer_protocol::MemoryMarker;

    use super::{
        Block, Entry, ToolFace, agent_rows, append_reply, append_thinking, awaiting_model,
        describe, has_conversation, memory_mark, plain_tool, tool_text_lines, transcript_blocks,
    };

    #[test]
    fn a_note_does_not_count_as_a_session() {
        let lines = vec![Entry::Note("Invalid params".into())];
        assert!(!has_conversation(&lines));
        assert!(has_conversation(&[Entry::User("hello".to_string())]));
        assert!(!has_conversation(&[Entry::Memory(MemoryMarker::Saved)]));
    }

    #[test]
    fn a_saved_mark_does_not_bring_the_wait_back() {
        let lines = vec![
            Entry::User("hi".to_string()),
            Entry::Memory(MemoryMarker::Injected),
            Entry::Reply("Hi! How can I help?".to_string()),
            Entry::Memory(MemoryMarker::Saved),
        ];
        assert!(!awaiting_model(&lines));
        assert!(awaiting_model(&[
            Entry::User("hi".to_string()),
            Entry::Memory(MemoryMarker::Injected),
        ]));
    }

    #[test]
    fn a_memory_mark_stays_short() {
        assert_eq!(memory_mark(MemoryMarker::Saved), "✓ saved");
        assert_eq!(memory_mark(MemoryMarker::Injected), "↓ injected");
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
}
