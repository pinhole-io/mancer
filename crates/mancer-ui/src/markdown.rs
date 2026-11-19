//! A small Markdown view for assistant text.
//!
//! The window has no Markdown crate. This parser covers the forms a model
//! actually sends: headings, paragraphs, lists, quotes, fences, and inline marks.

use gpui::{
    FontStyle, FontWeight, HighlightStyle, IntoElement, MouseButton, SharedString, StyledText, div,
    prelude::*, px,
};

use crate::style;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Piece {
    Text(String),
    Bold(String),
    Italic(String),
    BoldItalic(String),
    Code(String),
    Link { label: String, href: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Block {
    Heading(u8, String),
    Paragraph(String),
    Code { lang: String, text: String },
    Quote(String),
    Bullet(Vec<String>),
    Numbered(Vec<String>),
    Rule,
}

/// Draw `source` as Markdown. An open fence or mark stays visible.
pub(crate) fn view(source: &str) -> impl IntoElement {
    let mut column = div().w_full().min_w(px(0.)).flex().flex_col().gap_2();
    for block in parse(source) {
        column = column.child(draw_block(block));
    }
    column
}

fn draw_block(block: Block) -> gpui::AnyElement {
    match block {
        Block::Heading(level, text) => draw_heading(level, &text).into_any_element(),
        Block::Paragraph(text) => lines(&text).into_any_element(),
        Block::Quote(text) => lines(&text)
            .pl_3()
            .border_l_2()
            .border_color(style::focus_border())
            .text_color(style::muted())
            .into_any_element(),
        Block::Bullet(items) => list(items, false).into_any_element(),
        Block::Numbered(items) => list(items, true).into_any_element(),
        Block::Rule => div().h(px(1.)).bg(style::border()).into_any_element(),
        Block::Code { text, .. } => code_block(&text).into_any_element(),
    }
}

fn draw_heading(level: u8, text: &str) -> gpui::Div {
    let row = div()
        .w_full()
        .min_w(px(0.))
        .font_weight(FontWeight::BOLD)
        .child(rich(text));
    match level {
        1 => row.text_xl(),
        2 => row.text_lg(),
        _ => row.text_base(),
    }
}

fn lines(text: &str) -> gpui::Div {
    let mut column = div().w_full().min_w(px(0.)).flex().flex_col();
    for line in text.split('\n') {
        column = column.child(rich(line));
    }
    column
}

fn list(items: Vec<String>, ordered: bool) -> gpui::Div {
    let mut column = div().flex().flex_col().gap_1();
    for (index, item) in items.into_iter().enumerate() {
        column = column.child(
            div()
                .flex()
                .gap_2()
                .child(list_marker(ordered, index))
                .child(div().w_full().min_w(px(0.)).flex_1().child(rich(&item))),
        );
    }
    column
}

fn list_marker(ordered: bool, index: usize) -> gpui::Div {
    let mut mark = div().w(px(22.)).flex_none().text_color(style::muted());
    if ordered {
        mark = mark.child(format!("{}.", index + 1));
    } else {
        mark = mark
            .h(px(22.))
            .flex()
            .items_center()
            .justify_center()
            .child(div().w(px(5.)).h(px(5.)).rounded_full().bg(style::muted()));
    }
    mark
}

fn code_block(text: &str) -> gpui::Div {
    let mut column = style::code_well().text_sm();
    let body = if text.is_empty() { " " } else { text };
    for line in body.split('\n') {
        let shown: SharedString = if line.is_empty() {
            " ".to_string().into()
        } else {
            line.to_string().into()
        };
        column = column.child(div().child(shown));
    }
    column
}

fn rich(source: &str) -> impl IntoElement {
    let mut row = div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_wrap()
        .items_baseline();
    let mut any = false;
    for piece in inline(source) {
        if let Piece::Link { label, href } = piece {
            any = true;
            row = row.child(link_run(label, href));
            continue;
        }
        let style = piece_style(&piece);
        let text = piece_body(&piece);
        if text.is_empty() {
            continue;
        }
        any = true;
        for word in wrap_words(&text) {
            row = row.child(styled_run(&word, style.clone()));
        }
    }
    if !any {
        row = row.child(" ");
    }
    row
}

fn link_run(label: String, href: String) -> gpui::AnyElement {
    let shown: SharedString = if label.is_empty() {
        href.clone().into()
    } else {
        label.into()
    };
    let Some(url) = web_url(&href) else {
        return div()
            .text_color(style::focus_border())
            .underline()
            .child(shown)
            .into_any_element();
    };
    div()
        .cursor_pointer()
        .text_color(style::focus_border())
        .underline()
        .hover(|refine| refine.text_color(style::text()))
        .on_mouse_down(MouseButton::Left, move |_event, _window, cx| {
            cx.open_url(&url);
        })
        .child(shown)
        .into_any_element()
}

/// An address the browser may open. The model writes the address, so other schemes stay closed.
fn web_url(href: &str) -> Option<String> {
    let href = href.trim();
    if href.len() > 2048 || href.chars().any(|ch| ch.is_control() || ch.is_whitespace()) {
        return None;
    }
    let lower = href.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") {
        Some(href.to_string())
    } else {
        None
    }
}

/// One flex child per word so a long line wraps instead of running under the pane edge.
fn wrap_words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    for ch in text.chars() {
        word.push(ch);
        if ch.is_whitespace() {
            words.push(std::mem::take(&mut word));
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
}

fn styled_run(text: &str, style: Option<HighlightStyle>) -> impl IntoElement {
    let owned = text.to_string();
    let mut view = StyledText::new(owned.clone());
    if let Some(style) = style {
        view = view.with_highlights(vec![(0..owned.len(), style)]);
    }
    view
}

fn piece_body(piece: &Piece) -> String {
    match piece {
        Piece::Text(value)
        | Piece::Bold(value)
        | Piece::Italic(value)
        | Piece::BoldItalic(value)
        | Piece::Code(value) => value.clone(),
        Piece::Link { label, .. } => label.clone(),
    }
}

fn piece_style(piece: &Piece) -> Option<HighlightStyle> {
    match piece {
        Piece::Text(_) | Piece::Link { .. } => None,
        Piece::Bold(_) => Some(weight(FontWeight::BOLD)),
        Piece::Italic(_) => Some(slant(FontStyle::Italic)),
        Piece::BoldItalic(_) => Some(HighlightStyle {
            font_weight: Some(FontWeight::BOLD),
            font_style: Some(FontStyle::Italic),
            ..HighlightStyle::default()
        }),
        Piece::Code(_) => Some(HighlightStyle {
            color: Some(style::text().into()),
            background_color: Some(style::chip().into()),
            ..HighlightStyle::default()
        }),
    }
}

fn weight(font_weight: FontWeight) -> HighlightStyle {
    HighlightStyle {
        font_weight: Some(font_weight),
        ..HighlightStyle::default()
    }
}

fn slant(font_style: FontStyle) -> HighlightStyle {
    HighlightStyle {
        font_style: Some(font_style),
        ..HighlightStyle::default()
    }
}

fn parse(source: &str) -> Vec<Block> {
    let lines: Vec<&str> = source.lines().collect();
    let mut blocks = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        if lines[index].trim().is_empty() {
            index += 1;
            continue;
        }
        if let Some(fence) = take_fence(&lines, index) {
            blocks.push(Block::Code {
                lang: fence.lang,
                text: fence.text,
            });
            index = fence.next;
            continue;
        }
        if is_rule(lines[index]) {
            blocks.push(Block::Rule);
            index += 1;
            continue;
        }
        if let Some((level, text)) = heading(lines[index]) {
            blocks.push(Block::Heading(level, text));
            index += 1;
            continue;
        }
        if is_quote(lines[index]) {
            let (text, next) = take_while(&lines, index, is_quote, quote_text);
            blocks.push(Block::Quote(text));
            index = next;
            continue;
        }
        if is_bullet(lines[index]) {
            let (items, next) = take_items(&lines, index, is_bullet);
            blocks.push(Block::Bullet(items));
            index = next;
            continue;
        }
        if is_numbered(lines[index]) {
            let (items, next) = take_items(&lines, index, is_numbered);
            blocks.push(Block::Numbered(items));
            index = next;
            continue;
        }
        let (text, next) = take_paragraph(&lines, index);
        if !text.is_empty() {
            blocks.push(Block::Paragraph(text));
        }
        index = next;
    }
    blocks
}

struct Fence {
    lang: String,
    text: String,
    next: usize,
}

fn take_fence(lines: &[&str], start: usize) -> Option<Fence> {
    let lang = open_fence(lines[start])?;
    let mut text = String::new();
    let mut index = start + 1;
    while index < lines.len() {
        if lines[index].trim() == "```" {
            return Some(Fence {
                lang: lang.to_string(),
                text,
                next: index + 1,
            });
        }
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(lines[index]);
        index += 1;
    }
    Some(Fence {
        lang: lang.to_string(),
        text,
        next: index,
    })
}

fn open_fence(line: &str) -> Option<&str> {
    let rest = line.trim().strip_prefix("```")?;
    if rest.contains('`') {
        return None;
    }
    Some(rest.trim())
}

fn take_while(
    lines: &[&str],
    start: usize,
    keep: fn(&str) -> bool,
    text_of: fn(&str) -> &str,
) -> (String, usize) {
    let mut text = String::new();
    let mut index = start;
    while index < lines.len() && keep(lines[index]) {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(text_of(lines[index]).trim());
        index += 1;
    }
    (text, index)
}

fn take_items(lines: &[&str], start: usize, keep: fn(&str) -> bool) -> (Vec<String>, usize) {
    let mut items = Vec::new();
    let mut index = start;
    while index < lines.len() && keep(lines[index]) {
        items.push(item_text(lines[index]).trim().to_string());
        index += 1;
    }
    (items, index)
}

fn take_paragraph(lines: &[&str], start: usize) -> (String, usize) {
    let mut text = String::new();
    let mut index = start;
    while index < lines.len() && !is_structural(lines[index]) {
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(lines[index].trim());
        index += 1;
    }
    if index == start {
        (String::new(), start + 1)
    } else {
        (text, index)
    }
}

fn is_structural(line: &str) -> bool {
    line.trim().is_empty()
        || open_fence(line).is_some()
        || is_rule(line)
        || heading(line).is_some()
        || is_quote(line)
        || is_bullet(line)
        || is_numbered(line)
}

fn heading(line: &str) -> Option<(u8, String)> {
    let trimmed = line.trim_start();
    let marks = trimmed.chars().take_while(|ch| *ch == '#').count();
    if !(1..=6).contains(&marks) {
        return None;
    }
    let rest = trimmed[marks..].strip_prefix(' ')?;
    Some((marks as u8, rest.trim().to_string()))
}

fn is_rule(line: &str) -> bool {
    let line = line.trim();
    let mut chars = line.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if first != '-' && first != '*' && first != '_' {
        return false;
    }
    let mut count = 1;
    for ch in chars {
        if ch != first {
            return false;
        }
        count += 1;
    }
    count >= 3
}

fn is_quote(line: &str) -> bool {
    line.trim_start().starts_with('>')
}

fn quote_text(line: &str) -> &str {
    let line = line.trim_start();
    let rest = line.trim_start_matches('>');
    rest.strip_prefix(' ').unwrap_or(rest)
}

fn is_bullet(line: &str) -> bool {
    let line = line.trim_start();
    line.starts_with("- ") || line.starts_with("* ") || line.starts_with("+ ")
}

fn is_numbered(line: &str) -> bool {
    let line = line.trim_start();
    let Some(split) = line.find(". ") else {
        return false;
    };
    let digits = &line[..split];
    !digits.is_empty() && digits.len() <= 9 && digits.chars().all(|ch| ch.is_ascii_digit())
}

fn item_text(line: &str) -> &str {
    let line = line.trim_start();
    if let Some(rest) = line
        .strip_prefix("- ")
        .or_else(|| line.strip_prefix("* "))
        .or_else(|| line.strip_prefix("+ "))
    {
        return rest;
    }
    line.find(". ")
        .map(|split| &line[split + 2..])
        .unwrap_or(line)
}

fn inline(source: &str) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let mut plain = String::new();
    let mut rest = source;
    while !rest.is_empty() {
        if let Some(found) = take_code(rest) {
            flush(&mut pieces, &mut plain);
            pieces.push(Piece::Code(found.body));
            rest = found.rest;
            continue;
        }
        if let Some(found) = take_link(rest) {
            flush(&mut pieces, &mut plain);
            pieces.push(Piece::Link {
                label: found.body,
                href: found.href,
            });
            rest = found.rest;
            continue;
        }
        if let Some(found) = take_wrap(rest, "***").or_else(|| take_wrap(rest, "___")) {
            flush(&mut pieces, &mut plain);
            pieces.push(Piece::BoldItalic(found.body));
            rest = found.rest;
            continue;
        }
        if let Some(found) = take_wrap(rest, "**").or_else(|| take_wrap(rest, "__")) {
            flush(&mut pieces, &mut plain);
            pieces.push(Piece::Bold(found.body));
            rest = found.rest;
            continue;
        }
        if at_mark_edge(&plain)
            && let Some(found) = take_wrap(rest, "*").or_else(|| take_wrap(rest, "_"))
        {
            flush(&mut pieces, &mut plain);
            pieces.push(Piece::Italic(found.body));
            rest = found.rest;
            continue;
        }
        let mut chars = rest.chars();
        if let Some(ch) = chars.next() {
            plain.push(ch);
            rest = chars.as_str();
        }
    }
    flush(&mut pieces, &mut plain);
    pieces
}

struct Found<'a> {
    body: String,
    href: String,
    rest: &'a str,
}

fn take_code(source: &str) -> Option<Found<'_>> {
    let rest = source.strip_prefix('`')?;
    if rest.starts_with('`') {
        return None;
    }
    let end = rest.find('`')?;
    if end == 0 {
        return None;
    }
    Some(Found {
        body: rest[..end].to_string(),
        href: String::new(),
        rest: &rest[end + 1..],
    })
}

fn take_link(source: &str) -> Option<Found<'_>> {
    let (source, image) = if let Some(rest) = source.strip_prefix("![") {
        (rest, true)
    } else {
        (source.strip_prefix('[')?, false)
    };
    let end = source.find(']')?;
    let label = &source[..end];
    if label.contains('\n') {
        return None;
    }
    let after = source[end + 1..].strip_prefix('(')?;
    let close = after.find(')')?;
    let href = &after[..close];
    if href.is_empty() || href.chars().any(char::is_whitespace) {
        return None;
    }
    let label = if image && label.is_empty() {
        href
    } else {
        label
    };
    Some(Found {
        body: label.to_string(),
        href: href.to_string(),
        rest: &after[close + 1..],
    })
}

fn take_wrap<'a>(source: &'a str, marker: &str) -> Option<Found<'a>> {
    let rest = source.strip_prefix(marker)?;
    if marker.chars().count() == 1 && rest.starts_with(marker) {
        return None;
    }
    let end = rest.find(marker)?;
    if end == 0 {
        return None;
    }
    let body = &rest[..end];
    if body.starts_with(char::is_whitespace) || body.ends_with(char::is_whitespace) {
        return None;
    }
    let after = &rest[end + marker.len()..];
    if marker.chars().count() == 1 && after.starts_with(marker) {
        return None;
    }
    Some(Found {
        body: body.to_string(),
        href: String::new(),
        rest: after,
    })
}

fn at_mark_edge(plain: &str) -> bool {
    plain
        .chars()
        .last()
        .map(|ch| ch.is_whitespace())
        .unwrap_or(true)
}

fn flush(pieces: &mut Vec<Piece>, plain: &mut String) {
    if plain.is_empty() {
        return;
    }
    pieces.push(Piece::Text(std::mem::take(plain)));
}

#[cfg(test)]
mod tests {
    use super::{Block, Piece, inline, parse, web_url, wrap_words};

    #[test]
    fn marks_and_a_word_with_underscores() -> Result<(), String> {
        let pieces = inline("say **hi** and *there* and `code` plus snake_case");
        let expected = vec![
            Piece::Text("say ".to_string()),
            Piece::Bold("hi".to_string()),
            Piece::Text(" and ".to_string()),
            Piece::Italic("there".to_string()),
            Piece::Text(" and ".to_string()),
            Piece::Code("code".to_string()),
            Piece::Text(" plus snake_case".to_string()),
        ];
        if pieces != expected {
            return Err(format!("pieces were {pieces:?}"));
        }
        Ok(())
    }

    #[test]
    fn an_open_mark_stays_on_screen() -> Result<(), String> {
        let pieces = inline("Hello **wor");
        if pieces != vec![Piece::Text("Hello **wor".to_string())] {
            return Err(format!("pieces were {pieces:?}"));
        }
        Ok(())
    }

    #[test]
    fn a_click_opens_only_a_web_address() {
        assert!(web_url("https://example.com/animals").is_some());
        assert!(web_url("http://example.com").is_some());
        assert!(web_url("javascript:alert(1)").is_none());
        assert!(web_url("file:///etc/passwd").is_none());
        assert!(web_url("https://example.com/a b").is_none());
    }

    #[test]
    fn a_link_keeps_its_label() -> Result<(), String> {
        let pieces = inline("see [docs](https://example.com)");
        let expected = vec![
            Piece::Text("see ".to_string()),
            Piece::Link {
                label: "docs".to_string(),
                href: "https://example.com".to_string(),
            },
        ];
        if pieces != expected {
            return Err(format!("pieces were {pieces:?}"));
        }
        Ok(())
    }

    #[test]
    fn a_broken_sentence_stays_one_paragraph() -> Result<(), String> {
        let blocks = parse("This project is Mancer\n, a Rust-based chief of staff.\n");
        let expected = vec![Block::Paragraph(
            "This project is Mancer , a Rust-based chief of staff.".to_string(),
        )];
        if blocks != expected {
            return Err(format!("blocks were {blocks:?}"));
        }
        let words = wrap_words("aims to coordinate ");
        if words != ["aims ", "to ", "coordinate "] {
            return Err(format!("words were {words:?}"));
        }
        Ok(())
    }

    #[test]
    fn blocks_cover_the_common_forms() -> Result<(), String> {
        let source = "# Title\n\nHello **there**.\n\n- one\n- two\n\n```rust\nlet x = 1;\n```\n";
        let blocks = parse(source);
        let expected = vec![
            Block::Heading(1, "Title".to_string()),
            Block::Paragraph("Hello **there**.".to_string()),
            Block::Bullet(vec!["one".to_string(), "two".to_string()]),
            Block::Code {
                lang: "rust".to_string(),
                text: "let x = 1;".to_string(),
            },
        ];
        if blocks != expected {
            return Err(format!("blocks were {blocks:?}"));
        }
        Ok(())
    }

    #[test]
    fn a_quote_and_a_numbered_list() -> Result<(), String> {
        let blocks = parse("> note\n\n1. first\n2. second\n");
        let expected = vec![
            Block::Quote("note".to_string()),
            Block::Numbered(vec!["first".to_string(), "second".to_string()]),
        ];
        if blocks != expected {
            return Err(format!("blocks were {blocks:?}"));
        }
        Ok(())
    }

    #[test]
    fn an_open_fence_keeps_the_tail() -> Result<(), String> {
        let blocks = parse("```\nlet x\n");
        let expected = vec![Block::Code {
            lang: String::new(),
            text: "let x".to_string(),
        }];
        if blocks != expected {
            return Err(format!("blocks were {blocks:?}"));
        }
        Ok(())
    }
}
