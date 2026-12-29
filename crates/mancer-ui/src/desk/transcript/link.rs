use super::code_image::{IMAGE_LIGHTBOX_PREFIX, parse_inline_image};
use super::*;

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
pub(in super::super) fn prepare_markdown_links(source: &str) -> String {
    link_code_span_urls(&link_bare_markdown_images(source))
}

/// Turn an inline code span that holds only an `http` or `https` URL into a link.
///
/// Agents often wrap a service URL in backticks. A code span is not a link, so
/// the user cannot click it until this rewrite runs. Fenced blocks stay code.
pub(in super::super) fn link_code_span_urls(source: &str) -> String {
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

pub(super) fn link_code_span_urls_in_line(line: &str, out: &mut String) {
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
pub(in super::super) fn link_bare_markdown_images(source: &str) -> String {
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

pub(super) fn opening_fence(line: &str) -> Option<(char, usize)> {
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

pub(super) fn is_closing_fence(line: &str, marker: char, min_count: usize) -> bool {
    let trimmed = line.trim();
    trimmed.len() >= min_count && trimmed.chars().all(|ch| ch == marker)
}

pub(super) fn link_bare_images_in_line(line: &str, out: &mut String) {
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

pub(super) fn handle_markdown_link_click(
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
