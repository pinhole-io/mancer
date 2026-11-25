//! Tree-sitter colors for the visible file text.

use std::collections::HashMap;
use std::sync::Mutex;

use gpui::Rgba;
use tree_sitter::Language;
use tree_sitter_highlight::{HighlightConfiguration, HighlightEvent, Highlighter};

use crate::style;

const NAMES: &[&str] = &[
    "keyword",
    "function",
    "function.method",
    "type",
    "string",
    "comment",
    "number",
    "constant",
    "property",
    "operator",
    "punctuation",
    "variable",
];

/// One colored range inside a source line. Offsets are bytes in that line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Ink {
    pub start: usize,
    pub end: usize,
    pub color: Rgba,
}

pub(crate) fn color_lines(path: &str, text: &str) -> Vec<Vec<Ink>> {
    let Some(config) = config_for(path) else {
        return Vec::new();
    };
    let mut highlighter = Highlighter::new();
    let mut configs = configs()
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    let Some(config) = configs.get_mut(config) else {
        return Vec::new();
    };
    let events = highlighter.highlight(config, text.as_bytes(), None, |_| None);
    let Ok(events) = events else {
        return Vec::new();
    };
    let mut spans = Vec::new();
    let mut stack: Vec<usize> = Vec::new();
    for event in events.flatten() {
        match event {
            HighlightEvent::HighlightStart(highlight) => stack.push(highlight.0),
            HighlightEvent::HighlightEnd => {
                stack.pop();
            }
            HighlightEvent::Source { start, end } => {
                if let Some(index) = stack.last().copied() {
                    spans.push((start, end, color_at(index)));
                }
            }
        }
    }
    split_lines(text, &spans)
}

fn color_at(index: usize) -> Rgba {
    match NAMES.get(index).copied() {
        Some("keyword") => style::syntax_keyword(),
        Some("function" | "function.method") => style::syntax_function(),
        Some("type") => style::syntax_type(),
        Some("string") => style::syntax_string(),
        Some("comment") => style::syntax_comment(),
        Some("number" | "constant") => style::syntax_number(),
        _ => style::text(),
    }
}

fn split_lines(text: &str, spans: &[(usize, usize, Rgba)]) -> Vec<Vec<Ink>> {
    let mut lines = Vec::new();
    let mut current = Vec::new();
    let mut line_start = 0usize;
    for (index, _) in text.char_indices().filter(|(_, ch)| *ch == '\n') {
        push_line(&mut lines, &mut current, spans, line_start, index);
        line_start = index + 1;
    }
    push_line(&mut lines, &mut current, spans, line_start, text.len());
    lines
}

fn push_line(
    lines: &mut Vec<Vec<Ink>>,
    current: &mut Vec<Ink>,
    spans: &[(usize, usize, Rgba)],
    start: usize,
    end: usize,
) {
    current.clear();
    for (span_start, span_end, color) in spans {
        let left = (*span_start).max(start);
        let right = (*span_end).min(end);
        if left < right {
            current.push(Ink {
                start: left - start,
                end: right - start,
                color: *color,
            });
        }
    }
    lines.push(current.clone());
}

pub(crate) fn language_name(path: &str) -> &'static str {
    config_for(path).unwrap_or("text")
}

fn config_for(path: &str) -> Option<&'static str> {
    let ext = path.rsplit('.').next()?.to_ascii_lowercase();
    let name = match ext.as_str() {
        "rs" => "rust",
        "json" => "json",
        "toml" => "toml",
        "lua" => "lua",
        "md" | "markdown" => "markdown",
        "sh" | "bash" => "bash",
        "js" | "jsx" | "mjs" => "javascript",
        "ts" | "tsx" => "typescript",
        "py" => "python",
        _ => return None,
    };
    Some(name)
}

fn configs() -> &'static Mutex<HashMap<&'static str, HighlightConfiguration>> {
    static CONFIGS: std::sync::OnceLock<Mutex<HashMap<&'static str, HighlightConfiguration>>> =
        std::sync::OnceLock::new();
    CONFIGS.get_or_init(|| {
        let mut map = HashMap::new();
        insert(
            &mut map,
            "rust",
            tree_sitter_rust::LANGUAGE.into(),
            tree_sitter_rust::HIGHLIGHTS_QUERY,
        );
        insert(
            &mut map,
            "json",
            tree_sitter_json::LANGUAGE.into(),
            tree_sitter_json::HIGHLIGHTS_QUERY,
        );
        insert(
            &mut map,
            "toml",
            tree_sitter_toml_ng::LANGUAGE.into(),
            tree_sitter_toml_ng::HIGHLIGHTS_QUERY,
        );
        insert(
            &mut map,
            "lua",
            tree_sitter_lua::LANGUAGE.into(),
            tree_sitter_lua::HIGHLIGHTS_QUERY,
        );
        insert(
            &mut map,
            "markdown",
            tree_sitter_md::LANGUAGE.into(),
            tree_sitter_md::HIGHLIGHT_QUERY_BLOCK,
        );
        insert(
            &mut map,
            "bash",
            tree_sitter_bash::LANGUAGE.into(),
            tree_sitter_bash::HIGHLIGHT_QUERY,
        );
        insert(
            &mut map,
            "javascript",
            tree_sitter_javascript::LANGUAGE.into(),
            tree_sitter_javascript::HIGHLIGHT_QUERY,
        );
        insert(
            &mut map,
            "typescript",
            tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            tree_sitter_typescript::HIGHLIGHTS_QUERY,
        );
        insert(
            &mut map,
            "python",
            tree_sitter_python::LANGUAGE.into(),
            tree_sitter_python::HIGHLIGHTS_QUERY,
        );
        Mutex::new(map)
    })
}

fn insert(
    map: &mut HashMap<&'static str, HighlightConfiguration>,
    name: &'static str,
    language: Language,
    query: &str,
) {
    let Ok(mut config) = HighlightConfiguration::new(language, name, query, "", "") else {
        return;
    };
    config.configure(NAMES);
    map.insert(name, config);
}

#[cfg(test)]
mod tests {
    use super::color_lines;

    #[test]
    fn rust_source_picks_up_a_keyword_color() {
        let lines = color_lines("src/main.rs", "fn main() {}\n");
        assert!(!lines.is_empty());
        assert!(lines[0].iter().any(|ink| ink.end > ink.start));
    }
}
