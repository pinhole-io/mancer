use super::agent_label::{ask_user_heading, label_preview};
use super::code_image::{activity_line, strip_code_groups};
use super::research::research_activity_view;
use super::types::ResearchSummary;
use super::*;

pub(super) fn fold_tool_run(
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

pub(super) fn agent_tool_card(card: &ToolCard) -> ToolCard {
    let mut shown = card.clone();
    if let Some((_, _, action)) = sub_agent_card(card) {
        shown.title = action.to_string();
    }
    shown
}

/// Drop JSON objects and arrays so a tool row stays a sentence.
pub(in super::super) fn visible_tool_line(text: &str) -> String {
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

pub(in super::super) fn parent_tool(text: &str) -> bool {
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

pub(super) fn live_tool_card(card: &ToolCard, lines: &[String], cx: &App) -> AnyElement {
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

pub(super) fn tool_card_label(card: &ToolCard, open: bool) -> String {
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

pub(in super::super) fn tool_body_lines(text: &str) -> Vec<String> {
    strip_code_groups(text)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(ToString::to_string)
        .collect()
}

pub(in super::super) fn tool_body_text(text: &str) -> String {
    tool_body_lines(text).join("\n")
}

pub(in super::super) fn tool_section(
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

/// One source line per row, clipped to the column.
///
/// A single text child inside a centered row paints its extra lines over the
/// rows above and below it.
pub(super) fn tool_text_block(text: &str, cx: &App) -> AnyElement {
    let mut block = v_flex().w_full().min_w_0().max_w_full();
    for line in tool_text_lines(text) {
        block = block.child(activity_line(&line, cx.theme().muted_foreground));
    }
    block.into_any_element()
}

/// One layout line per source line.
///
/// A single text child does not grow when the string contains newlines, so the
/// tail paints outside the card.
pub(in super::super) fn tool_text_lines(text: &str) -> Vec<String> {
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

pub(in super::super) fn memory_mark(marker: MemoryMarker) -> &'static str {
    match marker {
        MemoryMarker::Saved => "saved",
        MemoryMarker::Injected => "injected",
    }
}

pub(in super::super) fn clip_preview(text: &str) -> String {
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
