//! Autocomplete from a language server.

use gpui::{App, Task, Window};
use gpui_kit::component::input::CompletionProvider;
use gpui_kit::component::{Rope, RopeExt as _};
use lsp_types::{
    CompletionContext, CompletionItem, CompletionResponse, CompletionTextEdit,
    CompletionTriggerKind, Documentation, InsertTextFormat, MarkupContent, MarkupKind, TextEdit,
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::document::DocHandle;
use super::hover::bounded_markdown;
use super::wire::{Encoding, editor_range};

const MAX_SCANNED: usize = 5000;
const MAX_ITEMS: usize = 100;
const MAX_LABEL_CHARS: usize = 200;
const MAX_INSERT_BYTES: usize = 8 * 1024;
const MAX_PREFIX_BYTES: usize = 256;
const MAX_SNIPPET_DEPTH: usize = 8;

pub(super) struct Completion(pub(super) DocHandle);

fn is_word(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

/// The start of the identifier that ends at `offset`.
fn prefix_start(text: &Rope, offset: usize) -> usize {
    let mut start = offset;
    for ch in text.chars_at(offset).reversed() {
        if !is_word(ch) || offset - start >= MAX_PREFIX_BYTES {
            break;
        }
        start -= ch.len_utf8();
    }
    start
}

fn triggers(chars: &[char], new_text: &str) -> bool {
    let mut typed = new_text.chars();
    let (Some(ch), None) = (typed.next(), typed.next()) else {
        return false;
    };
    is_word(ch) || chars.contains(&ch)
}

/// The editor reports the typed word as the trigger character. Servers expect one character.
fn context(chars: &[char], text: &Rope, offset: usize, given: &CompletionContext) -> Value {
    let last = text.chars_at(offset).reversed().next();
    match last {
        Some(ch)
            if given.trigger_kind == CompletionTriggerKind::TRIGGER_CHARACTER
                && chars.contains(&ch) =>
        {
            json!({ "triggerKind": 2, "triggerCharacter": ch.to_string() })
        }
        _ => json!({ "triggerKind": 1 }),
    }
}

impl CompletionProvider for Completion {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        trigger: CompletionContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<gpui::Result<CompletionResponse>> {
        let doc = &self.0;
        let chars = doc.capabilities.completion.as_deref().unwrap_or_default();
        let request = doc.request(text, "textDocument/completion", |_| {
            json!({
                "textDocument": { "uri": doc.uri },
                "position": doc.encoding().position(text, offset),
                "context": context(chars, text, offset, &trigger)
            })
        });
        let text = text.clone();
        let encoding = doc.encoding();
        doc.ask(
            request,
            CompletionResponse::Array(Vec::new()),
            cx,
            move |reply| CompletionResponse::Array(items(&reply, &text, offset, encoding)),
        )
    }

    fn is_completion_trigger(&self, _: usize, new_text: &str, _: &mut App) -> bool {
        let chars = self
            .0
            .capabilities
            .completion
            .as_deref()
            .unwrap_or_default();
        triggers(chars, new_text)
    }
}

/// How well `candidate` matches `prefix`. Lower is better.
fn rank(candidate: &str, prefix: &str) -> Option<u8> {
    if prefix.is_empty() {
        return Some(0);
    }
    let candidate = candidate.trim().to_lowercase();
    if candidate.starts_with(prefix) {
        return Some(0);
    }
    if candidate.contains(prefix) {
        return Some(1);
    }
    let mut rest = candidate.chars();
    prefix
        .chars()
        .all(|wanted| rest.any(|ch| ch == wanted))
        .then_some(2)
}

/// Filter, sort, and normalize a completion reply for the editor.
pub(super) fn items(
    reply: &Value,
    text: &Rope,
    offset: usize,
    encoding: Encoding,
) -> Vec<CompletionItem> {
    let Some(list) = reply
        .as_array()
        .or_else(|| reply.get("items").and_then(Value::as_array))
    else {
        return Vec::new();
    };
    let start = prefix_start(text, offset);
    let prefix = text.slice(start..offset).to_string().to_lowercase();
    let mut ranked: Vec<(u8, CompletionItem)> = list
        .iter()
        .take(MAX_SCANNED)
        .filter_map(|item| CompletionItem::deserialize(item).ok())
        .filter_map(|item| {
            let candidate = item.filter_text.as_deref().unwrap_or(&item.label);
            Some((rank(candidate, &prefix)?, item))
        })
        .collect();
    ranked.sort_by(|(left_rank, left), (right_rank, right)| {
        fn order(item: &CompletionItem) -> &str {
            item.sort_text.as_deref().unwrap_or(&item.label)
        }
        left_rank
            .cmp(right_rank)
            .then_with(|| order(left).cmp(order(right)))
    });
    ranked
        .into_iter()
        .filter_map(|(_, item)| normalize(item, text, start..offset, encoding))
        .take(MAX_ITEMS)
        .collect()
}

fn short(text: &str) -> String {
    text.chars().take(MAX_LABEL_CHARS).collect()
}

fn normalize(
    item: CompletionItem,
    text: &Rope,
    prefix: std::ops::Range<usize>,
    encoding: Encoding,
) -> Option<CompletionItem> {
    let (server_range, insert) = match item.text_edit {
        Some(CompletionTextEdit::Edit(edit)) => (Some(edit.range), edit.new_text),
        Some(CompletionTextEdit::InsertAndReplace(edit)) => (Some(edit.insert), edit.new_text),
        None => (None, item.insert_text.unwrap_or_else(|| item.label.clone())),
    };
    if insert.len() > MAX_INSERT_BYTES || item.label.trim().is_empty() {
        return None;
    }
    let insert = if item.insert_text_format == Some(InsertTextFormat::SNIPPET) {
        plain_snippet(&insert)
    } else {
        insert
    };
    // Keep a server range on the same line that covers the cursor.
    // Some servers replace more than the identifier, such as a quoted string.
    let line = text.offset_to_point(prefix.end).row;
    let range = server_range
        .map(|range| encoding.offset(text, range.start)..encoding.offset(text, range.end))
        .filter(|range| {
            range.start <= prefix.end
                && prefix.end <= range.end
                && text.offset_to_point(range.start).row == line
                && text.offset_to_point(range.end).row == line
        })
        .unwrap_or(prefix);
    let documentation = item.documentation.map(|documentation| {
        let value = match documentation {
            Documentation::String(value) => value,
            Documentation::MarkupContent(markup) => markup.value,
        };
        Documentation::MarkupContent(MarkupContent {
            kind: MarkupKind::Markdown,
            value: bounded_markdown(&value),
        })
    });
    Some(CompletionItem {
        label: short(item.label.trim()),
        kind: item.kind,
        detail: item.detail.as_deref().map(short),
        documentation,
        deprecated: item.deprecated,
        preselect: item.preselect,
        text_edit: Some(CompletionTextEdit::Edit(TextEdit::new(
            editor_range(text, range),
            insert,
        ))),
        ..CompletionItem::default()
    })
}

/// The text a snippet inserts, with placeholders filled and tab stops removed.
fn plain_snippet(snippet: &str) -> String {
    let chars: Vec<char> = snippet.chars().collect();
    let mut out = String::with_capacity(snippet.len());
    let mut index = 0;
    read_snippet(&chars, &mut index, &mut out, 0);
    out
}

fn read_snippet(chars: &[char], index: &mut usize, out: &mut String, depth: usize) {
    while let Some(&ch) = chars.get(*index) {
        *index += 1;
        match ch {
            '\\' => match chars.get(*index) {
                Some(&next @ ('$' | '}' | '\\' | ',' | '|')) => {
                    out.push(next);
                    *index += 1;
                }
                _ => out.push('\\'),
            },
            '}' if depth > 0 => return,
            '$' => read_variable(chars, index, out, depth),
            _ => out.push(ch),
        }
    }
}

fn read_variable(chars: &[char], index: &mut usize, out: &mut String, depth: usize) {
    let skip_name = |index: &mut usize| {
        let begin = *index;
        while chars.get(*index).is_some_and(|&ch| is_word(ch)) {
            *index += 1;
        }
        *index > begin
    };
    match chars.get(*index) {
        Some('{') if depth < MAX_SNIPPET_DEPTH => {
            let open = *index;
            *index += 1;
            if !skip_name(index) {
                *index = open;
                out.push('$');
                return;
            }
            match chars.get(*index) {
                Some('}') => *index += 1,
                Some(':') => {
                    *index += 1;
                    read_snippet(chars, index, out, depth + 1);
                }
                Some('|') => {
                    *index += 1;
                    let mut first = true;
                    while let Some(&ch) = chars.get(*index) {
                        *index += 1;
                        match ch {
                            '|' => break,
                            ',' => first = false,
                            _ if first => out.push(ch),
                            _ => {}
                        }
                    }
                    if chars.get(*index) == Some(&'}') {
                        *index += 1;
                    }
                }
                _ => {
                    while let Some(&ch) = chars.get(*index) {
                        *index += 1;
                        if ch == '}' {
                            break;
                        }
                    }
                }
            }
        }
        Some(&ch) if is_word(ch) => {
            skip_name(index);
        }
        _ => out.push('$'),
    }
}

#[cfg(test)]
mod tests {
    use lsp_types::{Position, Range};

    use super::*;

    fn edit(item: &CompletionItem) -> &TextEdit {
        match item.text_edit.as_ref().unwrap() {
            CompletionTextEdit::Edit(edit) => edit,
            CompletionTextEdit::InsertAndReplace(_) => panic!("expected a plain edit"),
        }
    }

    #[test]
    fn completions_filter_and_sort_by_the_typed_prefix() {
        let text = Rope::from("x.pr");
        let reply = json!({ "isIncomplete": false, "items": [
            { "label": "sprintf" },
            { "label": "push_range" },
            { "label": "print", "sortText": "2" },
            { "label": "process", "sortText": "1" },
            { "label": "other" },
            { "detail": "no label" }
        ]});
        let found = items(&reply, &text, 4, Encoding::Utf16);
        let labels: Vec<&str> = found.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(labels, ["process", "print", "sprintf", "push_range"]);
        assert_eq!(
            edit(&found[0]).range,
            Range::new(Position::new(0, 2), Position::new(0, 4))
        );
        assert_eq!(edit(&found[0]).new_text, "process");
    }

    #[test]
    fn server_edits_convert_and_snippets_become_text() {
        let text = Rope::from("😀 fo");
        let reply = json!([{
            "label": "foo()",
            "insertTextFormat": 2,
            "textEdit": {
                "range": { "start": { "line": 0, "character": 3 }, "end": { "line": 0, "character": 5 } },
                "newText": "foo(${1:bar})$0"
            }
        }]);
        let found = items(&reply, &text, text.len(), Encoding::Utf16);
        assert_eq!(
            edit(&found[0]).range,
            Range::new(Position::new(0, 2), Position::new(0, 4))
        );
        assert_eq!(edit(&found[0]).new_text, "foo(bar)");
    }

    #[test]
    fn completion_count_is_limited() {
        let reply = Value::Array(
            (0..500)
                .map(|index| json!({ "label": format!("a{index}") }))
                .collect(),
        );
        let found = items(&reply, &Rope::from("a"), 1, Encoding::Utf16);
        assert_eq!(found.len(), MAX_ITEMS);
    }

    #[test]
    fn snippet_syntax_is_removed() {
        assert_eq!(
            plain_snippet("${1|one,two|} ${2:x${3:y}} \\$5 $"),
            "one xy $5 $"
        );
    }

    #[test]
    fn only_declared_characters_are_sent_as_triggers() {
        let given = CompletionContext {
            trigger_kind: CompletionTriggerKind::TRIGGER_CHARACTER,
            trigger_character: Some("abc".to_string()),
        };
        assert_eq!(
            context(&['.'], &Rope::from("abc"), 3, &given),
            json!({ "triggerKind": 1 })
        );
        assert_eq!(
            context(&['.'], &Rope::from("a."), 2, &given),
            json!({ "triggerKind": 2, "triggerCharacter": "." })
        );
        assert!(triggers(&['.'], "."));
        assert!(triggers(&[], "a"));
        assert!(!triggers(&[], " "));
        assert!(!triggers(&[], "pasted"));
    }
}
