use super::code_image::code_group_end;
use super::desk::clip_visible;
use super::link::handle_markdown_link_click;
use super::*;

/// Turn slug-like labels (`review-core`) into readable titles (`Review core`).
pub(in super::super) fn humanize_agent_name(name: &str) -> String {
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
pub(in super::super) fn active_action_label(title: &str) -> String {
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

pub(super) fn is_sub_agent_fault(text: &str) -> bool {
    text.starts_with("Failed") || text.starts_with("Cancelled") || text.starts_with("Interrupted")
}

/// One short human status line for a sub-agent row.
pub(in super::super) fn sub_agent_status_label(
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

pub(in super::super) fn agent_rows(items: &[String], fallback: &str) -> Vec<AgentRow> {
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

pub(in super::super) fn is_ask_user_title(title: &str) -> bool {
    title == "ask_user"
}

/// True when a stored `ask_user` body is the tool result.
pub(in super::super) fn ask_user_body_is_result(body: &str) -> bool {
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
pub(in super::super) fn ask_user_view(card: &ToolCard) -> Option<AskUserView> {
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

pub(super) fn ask_user_choices(input: &serde_json::Value) -> Vec<AskUserChoice> {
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

pub(super) fn ask_user_selected_value(output: &serde_json::Value) -> Option<String> {
    let value = output.get("value")?;
    if let Some(text) = value.as_str() {
        return Some(text.to_string());
    }
    if let Some(flag) = value.as_bool() {
        return Some(flag.to_string());
    }
    None
}

pub(super) fn json_string(value: &serde_json::Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(ToString::to_string)
}

pub(super) fn first_json_object(text: &str) -> Option<serde_json::Value> {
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

pub(super) fn ask_user_heading(card: &ToolCard, view: &AskUserView) -> String {
    if view.prompt.is_empty() {
        card.title.clone()
    } else {
        view.prompt.clone()
    }
}

pub(in super::super) fn note_agent(
    rows: &mut Vec<AgentRow>,
    name: &str,
    summary: &str,
    tool: &str,
) {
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

pub(in super::super) fn note_new_agent(rows: &mut Vec<AgentRow>, name: &str) {
    if rows.iter().any(|row| row.name == name) {
        return;
    }
    rows.push(AgentRow {
        name: name.to_string(),
        summary: "Starting".to_string(),
        tools: Vec::new(),
    });
}

pub(super) fn row_signature(value: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// Show reply actions only on the final reply of a completed turn.
///
/// Intermediate replies between tool calls stay clean, and the active turn
/// waits until it finishes before showing its copy/retry bar.
pub(in super::super) fn reply_shows_actions(lines: &[Entry], index: usize, waiting: bool) -> bool {
    for entry in &lines[index + 1..] {
        match entry {
            Entry::Reply(_) => return false,
            Entry::User(_) => return true,
            _ => {}
        }
    }
    !waiting
}

pub(super) fn label_preview(card: &ToolCard) -> String {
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

pub(super) fn compact_url_label(url: &str) -> String {
    let trimmed = url.trim();
    let clean = trimmed.strip_prefix("www.").unwrap_or(trimmed);
    clip_visible(clean, 36)
}

pub(super) fn feed_label(label: &str, cx: &App) -> AnyElement {
    div()
        .w_full()
        .text_xs()
        .line_height(px(16.))
        .text_color(cx.theme().muted_foreground)
        .child(label.to_string())
        .into_any_element()
}

pub(super) fn feed_markdown(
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
