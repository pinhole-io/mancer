//! Suggested fixes from a language server.

use std::cell::RefCell;
use std::ops::Range;
use std::path::Path;
use std::rc::Rc;

use gpui::{App, Entity, SharedString, Task, Window};
use gpui_kit::component::input::{CodeActionProvider, EditorState};
use gpui_kit::component::{Rope, RopeExt as _};
use lsp_types::{CodeAction, TextEdit};
use serde::Deserialize;
use serde_json::{Value, json};

use super::document::{DocHandle, reply};
use super::wire::{Encoding, editor_range, uri_path};

const MAX_ACTIONS: usize = 40;
const MAX_RESOLVED: usize = 16;
const MAX_DIAGNOSTICS: usize = 50;
const MAX_EDITS: usize = 1000;
const MAX_EDIT_BYTES: usize = 512 * 1024;
const MAX_TITLE_CHARS: usize = 200;

/// The fixes shown for one version of the text.
struct Offered {
    generation: u64,
    text: Rope,
    fixes: Vec<TextEdit>,
}

pub(super) struct Actions {
    doc: DocHandle,
    offered: Rc<RefCell<Offered>>,
}

impl Actions {
    pub(super) fn new(doc: DocHandle) -> Self {
        Self {
            doc,
            offered: Rc::new(RefCell::new(Offered {
                generation: 0,
                text: Rope::default(),
                fixes: Vec::new(),
            })),
        }
    }
}

/// Diagnostics that touch `range`.
fn overlapping(
    diagnostics: &[Value],
    text: &Rope,
    range: &Range<usize>,
    encoding: Encoding,
) -> Vec<Value> {
    diagnostics
        .iter()
        .filter(|diagnostic| {
            let Some(found) = diagnostic
                .get("range")
                .and_then(|value| lsp_types::Range::deserialize(value).ok())
            else {
                return false;
            };
            encoding.offset(text, found.start) <= range.end
                && range.start <= encoding.offset(text, found.end)
        })
        .take(MAX_DIAGNOSTICS)
        .cloned()
        .collect()
}

impl CodeActionProvider for Actions {
    fn id(&self) -> SharedString {
        "mancer-lsp".into()
    }

    fn code_actions(
        &self,
        state: Entity<EditorState>,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<gpui::Result<Vec<CodeAction>>> {
        let doc = self.doc.clone();
        let text = state.read(cx).text().clone();
        let encoding = doc.encoding();
        let request = doc.request(&text, "textDocument/codeAction", |diagnostics| {
            json!({
                "textDocument": { "uri": doc.uri },
                "range": {
                    "start": encoding.position(&text, range.start),
                    "end": encoding.position(&text, range.end)
                },
                "context": {
                    "diagnostics": overlapping(diagnostics, &text, &range, encoding),
                    "triggerKind": 1
                }
            })
        });
        let executor = cx.background_executor().clone();
        let offered = self.offered.clone();
        let generation = {
            let mut offered = offered.borrow_mut();
            offered.generation += 1;
            offered.fixes.clear();
            offered.text = text.clone();
            offered.generation
        };
        cx.spawn(async move |_| {
            let Some(Value::Array(mut actions)) = reply(request, executor.clone()).await else {
                return Ok(Vec::new());
            };
            actions.retain(is_action);
            actions.truncate(MAX_ACTIONS);
            if doc.capabilities.resolve_code_actions && doc.holds(&text) {
                let resolving: Vec<_> = actions
                    .iter()
                    .enumerate()
                    .filter(|(_, action)| needs_resolve(action))
                    .take(MAX_RESOLVED)
                    .map(|(index, action)| {
                        let request = doc.request(&text, "codeAction/resolve", |_| action.clone());
                        (index, reply(request, executor.clone()))
                    })
                    .collect();
                for (index, resolved) in resolving {
                    if let Some(resolved) = resolved.await
                        && let Some(action) = actions.get_mut(index)
                    {
                        *action = resolved;
                    }
                }
            }
            let mut offered = offered.borrow_mut();
            if offered.generation != generation {
                return Ok(Vec::new());
            }
            let mut shown = Vec::new();
            for action in &actions {
                let Some(title) = action.get("title").and_then(Value::as_str) else {
                    continue;
                };
                let Some(fix) = action
                    .get("edit")
                    .and_then(|edit| file_edits(edit, &doc.file))
                    .and_then(|edits| merge(&edits, &text, encoding))
                else {
                    continue;
                };
                shown.push(CodeAction {
                    title: title.chars().take(MAX_TITLE_CHARS).collect(),
                    data: Some(json!([generation, offered.fixes.len()])),
                    ..CodeAction::default()
                });
                offered.fixes.push(fix);
            }
            Ok(shown)
        })
    }

    fn perform_code_action(
        &self,
        state: Entity<EditorState>,
        action: CodeAction,
        _: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<gpui::Result<()>> {
        let offered = self.offered.borrow();
        let fix = action
            .data
            .as_ref()
            .and_then(|data| <(u64, usize)>::deserialize(data).ok())
            .filter(|(generation, _)| *generation == offered.generation)
            .and_then(|(_, index)| offered.fixes.get(index).cloned());
        let Some(fix) = fix else {
            return Task::ready(Ok(()));
        };
        let expected = offered.text.clone();
        let window = window.window_handle();
        // The editor is borrowed while it calls this method.
        cx.spawn(async move |cx| {
            window.update(cx, |_, window, cx| {
                state.update(cx, |state, cx| {
                    if state.text() == &expected {
                        state.apply_lsp_edits(&vec![fix], window, cx);
                    }
                });
            })
        })
    }
}

/// A `CodeAction` object. A bare `Command` has a string `command`.
fn is_action(action: &Value) -> bool {
    action.get("title").is_some_and(Value::is_string)
        && !action.get("command").is_some_and(Value::is_string)
        && action.get("disabled").is_none_or(Value::is_null)
}

fn needs_resolve(action: &Value) -> bool {
    action.get("edit").is_none_or(Value::is_null)
        && action.get("data").is_some_and(|data| !data.is_null())
}

/// The edits of a `WorkspaceEdit` when it changes only `file`.
fn file_edits(edit: &Value, file: &Path) -> Option<Vec<TextEdit>> {
    let is_file = |uri: &str| uri_path(uri).as_deref() == Some(file);
    let mut found = Vec::new();
    let mut take = |edits: &Value| -> Option<()> {
        for edit in edits.as_array()? {
            if found.len() >= MAX_EDITS {
                return None;
            }
            found.push(TextEdit::deserialize(edit).ok()?);
        }
        Some(())
    };
    if let Some(changes) = edit.get("documentChanges").filter(|value| !value.is_null()) {
        for change in changes.as_array()? {
            let uri = change.pointer("/textDocument/uri")?.as_str()?;
            if !is_file(uri) {
                return None;
            }
            take(change.get("edits")?)?;
        }
    } else {
        for (uri, edits) in edit.get("changes")?.as_object()? {
            if !is_file(uri) {
                return None;
            }
            take(edits)?;
        }
    }
    (!found.is_empty()).then_some(found)
}

/// Join edits into one replacement in editor columns. Overlapping edits give `None`.
fn merge(edits: &[TextEdit], text: &Rope, encoding: Encoding) -> Option<TextEdit> {
    let lines = text.lines_len();
    let mut bytes = 0;
    let mut spans = Vec::with_capacity(edits.len());
    for edit in edits {
        bytes += edit.new_text.len();
        if bytes > MAX_EDIT_BYTES
            || edit.range.start.line as usize > lines
            || edit.range.end.line as usize > lines
        {
            return None;
        }
        let start = encoding.offset(text, edit.range.start);
        let end = encoding.offset(text, edit.range.end);
        if end < start {
            return None;
        }
        spans.push((start, end, edit.new_text.as_str()));
    }
    // A stable sort keeps the server order of inserts at one position.
    spans.sort_by_key(|(start, end, _)| (*start, *end));
    let first = spans.first()?.0;
    let mut cursor = first;
    let mut joined = String::new();
    for (start, end, new_text) in spans {
        if start < cursor {
            return None;
        }
        joined.push_str(&text.slice(cursor..start).to_string());
        joined.push_str(new_text);
        cursor = end;
    }
    Some(TextEdit::new(editor_range(text, first..cursor), joined))
}

#[cfg(test)]
mod tests {
    use lsp_types::Position;

    use super::*;

    fn edit(start: u32, end: u32, new_text: &str) -> TextEdit {
        TextEdit::new(
            lsp_types::Range::new(Position::new(0, start), Position::new(0, end)),
            new_text.to_string(),
        )
    }

    #[test]
    fn edits_merge_into_one_replacement() {
        let text = Rope::from("abcdef");
        let merged = merge(&[edit(4, 5, "E"), edit(1, 2, "B")], &text, Encoding::Utf16).unwrap();
        assert_eq!(merged, edit(1, 5, "BcdE"));
    }

    #[test]
    fn overlapping_or_reversed_edits_are_rejected() {
        let text = Rope::from("abcdef");
        assert_eq!(
            merge(&[edit(1, 3, "x"), edit(2, 4, "y")], &text, Encoding::Utf16),
            None
        );
        assert_eq!(merge(&[edit(3, 1, "x")], &text, Encoding::Utf16), None);
    }

    #[test]
    fn only_edits_to_the_current_file_are_used() {
        let file = Path::new("/w/a.rs");
        let one = json!([edit(0, 1, "x")]);
        assert_eq!(
            file_edits(&json!({ "changes": { "file:///w/a.rs": one } }), file).map(|e| e.len()),
            Some(1)
        );
        let document = json!({ "documentChanges": [
            { "textDocument": { "uri": "file:///w/a.rs", "version": 1 }, "edits": one }
        ]});
        assert!(file_edits(&document, file).is_some());
        let other = json!({ "changes": { "file:///w/a.rs": one, "file:///w/b.rs": one } });
        assert!(file_edits(&other, file).is_none());
        let create = json!({ "documentChanges": [{ "kind": "create", "uri": "file:///w/a.rs" }] });
        assert!(file_edits(&create, file).is_none());
    }

    #[test]
    fn commands_are_not_actions() {
        assert!(!is_action(&json!({ "title": "Run", "command": "run" })));
        let lazy = json!({ "title": "Fix", "data": 1 });
        assert!(is_action(&lazy) && needs_resolve(&lazy));
        assert!(!needs_resolve(&json!({ "title": "Run", "command": {} })));
    }

    #[test]
    fn only_touching_diagnostics_are_sent() {
        let text = Rope::from("abcdef");
        let near = json!({ "range": edit(1, 2, "").range, "message": "near" });
        let far = json!({ "range": edit(4, 5, "").range, "message": "far" });
        let sent = overlapping(&[near.clone(), far], &text, &(2..2), Encoding::Utf16);
        assert_eq!(sent, [near]);
    }
}
