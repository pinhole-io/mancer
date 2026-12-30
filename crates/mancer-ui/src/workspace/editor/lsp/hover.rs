//! Hover documentation from a language server.

use std::ops::Range;
use std::rc::Rc;

use gpui::{App, Task, Window};
use gpui_kit::component::input::HoverProvider;
use gpui_kit::component::{Rope, RopeExt as _};
use lsp_types::{HoverContents, MarkedString};
use serde::Deserialize;
use serde_json::Value;

use super::document::{DocHandle, reply};
use super::wire::Encoding;

const MAX_MARKDOWN_CHARS: usize = 8000;
const MAX_PARTS: usize = 16;

/// Documentation for a range of the text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HoverDoc {
    pub(crate) range: Range<usize>,
    pub(crate) markdown: String,
}

/// Receives hover documentation. `None` clears it.
pub(crate) type ShowHover = Rc<dyn Fn(Option<HoverDoc>, &mut App)>;

/// Asks the server for hover documentation and hands it to `show`.
/// The editor's own popover stays closed.
pub(super) struct Hover {
    pub(super) doc: DocHandle,
    pub(super) show: ShowHover,
}

impl HoverProvider for Hover {
    fn hover(
        &self,
        text: &Rope,
        offset: usize,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<gpui::Result<Option<lsp_types::Hover>>> {
        let doc = &self.doc;
        let request = doc.request(text, "textDocument/hover", |_| doc.at(text, offset));
        let reply = reply(request, cx.background_executor().clone());
        let text = text.clone();
        let encoding = doc.encoding();
        let show = self.show.clone();
        cx.spawn(async move |cx| {
            let found = reply
                .await
                .and_then(|reply| decode(&reply, &text, offset, encoding));
            cx.update(|cx| show(found, cx));
            Ok(None)
        })
    }
}

/// Limit server Markdown to a size the popover can show.
pub(super) fn bounded_markdown(value: &str) -> String {
    value.chars().take(MAX_MARKDOWN_CHARS).collect()
}

fn marked(part: MarkedString) -> String {
    match part {
        MarkedString::String(value) => value,
        MarkedString::LanguageString(code) => {
            let language: String = code
                .language
                .chars()
                .filter(|ch| ch.is_ascii_alphanumeric())
                .collect();
            format!("```{language}\n{}\n```", code.value)
        }
    }
}

fn decode(reply: &Value, text: &Rope, offset: usize, encoding: Encoding) -> Option<HoverDoc> {
    let hover = lsp_types::Hover::deserialize(reply).ok()?;
    let value = match hover.contents {
        HoverContents::Scalar(part) => marked(part),
        HoverContents::Array(parts) => parts
            .into_iter()
            .take(MAX_PARTS)
            .map(marked)
            .collect::<Vec<_>>()
            .join("\n\n"),
        HoverContents::Markup(markup) => markup.value,
    };
    if value.trim().is_empty() {
        return None;
    }
    let range = hover
        .range
        .map(|range| encoding.offset(text, range.start)..encoding.offset(text, range.end))
        .filter(|range| range.start <= offset && offset <= range.end && !range.is_empty())
        .or_else(|| text.word_range(offset))
        .unwrap_or(offset..offset);
    Some(HoverDoc {
        range,
        markdown: bounded_markdown(value.trim()),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn hover_converts_its_range_and_limits_its_text() {
        let text = Rope::from("😀name");
        let reply = json!({
            "contents": { "kind": "markdown", "value": "x".repeat(MAX_MARKDOWN_CHARS * 2) },
            "range": { "start": { "line": 0, "character": 2 }, "end": { "line": 0, "character": 6 } }
        });
        let hover = decode(&reply, &text, 5, Encoding::Utf16).unwrap();
        assert_eq!(hover.range, 4..8);
        assert_eq!(hover.markdown.len(), MAX_MARKDOWN_CHARS);
    }

    #[test]
    fn empty_hover_shows_nothing() {
        let text = Rope::from("a");
        assert!(decode(&Value::Null, &text, 0, Encoding::Utf16).is_none());
        assert!(decode(&json!({ "contents": " " }), &text, 0, Encoding::Utf16).is_none());
    }
}
