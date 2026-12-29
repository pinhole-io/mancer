use super::*;

pub(super) fn strip_code_groups(text: &str) -> String {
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

pub(super) fn code_group_end(chars: &[char], open: usize, end: char) -> Option<usize> {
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

pub(in super::super) fn is_coordination_card(title: &str) -> bool {
    let shown = visible_tool_line(title);
    parent_tool(&shown) || shown.starts_with("Spawn: ") || shown.starts_with("Started ")
}

pub(super) const IMAGE_LIGHTBOX_PREFIX: &str = "mancer-lightbox:";

pub(super) const MAX_DATA_IMAGE_BYTES: usize = 10 * 1024 * 1024;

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

/// Parse `![alt](dest ...)` starting at `slice[0] == '!'`, returning `(byte_len, destination)`.
pub(super) fn parse_inline_image(slice: &str) -> Option<(usize, String)> {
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

pub(super) fn menu_lines(items: &[String]) -> Vec<String> {
    items
        .iter()
        .map(|item| visible_tool_line(item))
        .filter(|line| !line.is_empty())
        .collect()
}

pub(super) const STEP_LIST_VISIBLE_ITEMS: usize = 6;

pub(super) const STEP_LIST_SCROLL_MAX_H: f32 = 164.0;

pub(in super::super) fn step_list_scroll_limit(count: usize) -> Option<gpui::Pixels> {
    (count > STEP_LIST_VISIBLE_ITEMS).then(|| px(STEP_LIST_SCROLL_MAX_H))
}

/// Wraps an expanded step list in a bounded `Scrollable` once it exceeds
/// `STEP_LIST_VISIBLE_ITEMS`.
///
/// `MessageScroller` owns wheel events in the capture phase via `ScrollBounce`.
/// `overflow_y_scrollbar` mounts an inner `ScrollBounce` so wheel input over
/// the step list claims and scrolls the list instead of the outer transcript.
pub(super) fn step_list_container(id: SharedString, count: usize, list: Div) -> AnyElement {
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

pub(super) fn diff_line_color(line: &str, cx: &App) -> gpui::Hsla {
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

pub(super) const LIVE_FEED_LINES: usize = 12;

pub(super) fn live_feed_lines(text: &str) -> Vec<String> {
    let lines = tool_body_lines(text);
    let skip = lines.len().saturating_sub(LIVE_FEED_LINES);
    lines.into_iter().skip(skip).collect()
}

pub(super) fn message_actions(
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

pub(super) fn message_copy(id: impl Into<gpui::ElementId>, text: &str) -> impl gpui::IntoElement {
    Clipboard::new(id)
        .value(SharedString::from(text.to_string()))
        .tooltip("Copy message")
}

pub(super) fn message_retry(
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
pub(in super::super) fn plain_message_html(text: &str) -> String {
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

pub(super) fn push_html_text(out: &mut String, text: &str) {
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

/// One feed line. The text wraps so a long message stays visible.
///
/// The row does not shrink. A fixed height clips the extra lines.
pub(super) fn activity_line(line: &str, color: gpui::Hsla) -> AnyElement {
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
