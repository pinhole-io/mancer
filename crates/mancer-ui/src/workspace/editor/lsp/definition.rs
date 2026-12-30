//! Go to definition from a language server.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::str::FromStr as _;

use gpui::{App, Task, Window};
use gpui_kit::component::Rope;
use gpui_kit::component::input::{DefinitionProvider, ShowDocumentHandler};
use lsp_types::{LocationLink, Position, Range, Uri};
use mancer_protocol::valid_workspace_path;
use serde::Deserialize;
use serde_json::Value;

use super::document::DocHandle;
use super::wire::{Encoding, file_uri, uri_path};

const MAX_LINKS: usize = 32;
/// Stands for a target the editor will not open.
const OUTSIDE: &str = "mancer-outside:definition";

/// Where a definition lives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    /// Another file in the same folder.
    File(Jump),
    /// A target outside the folder or one that is not a file.
    Outside,
}

/// A cursor move that waits for its file to load. `position` uses server columns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Jump {
    pub(crate) folder: String,
    pub(crate) path: String,
    pub(crate) position: Position,
    pub(crate) encoding: Encoding,
}

pub(crate) type Navigate = Rc<dyn Fn(Target, &mut Window, &mut App)>;

/// The folder a document belongs to, as given and with links resolved.
#[derive(Clone)]
struct Root {
    folder: PathBuf,
    resolved: PathBuf,
    current: String,
}

#[derive(Debug, PartialEq, Eq)]
enum Place {
    Current,
    Other(String),
    Outside,
}

impl Root {
    fn place(&self, uri: &str) -> Place {
        let Some(path) = uri_path(uri) else {
            return Place::Outside;
        };
        let Some(relative) = path
            .strip_prefix(&self.folder)
            .or_else(|_| path.strip_prefix(&self.resolved))
            .ok()
            .and_then(Path::to_str)
        else {
            return Place::Outside;
        };
        if relative.is_empty() || !valid_workspace_path(relative) {
            return Place::Outside;
        }
        if relative == self.current {
            Place::Current
        } else {
            Place::Other(relative.to_string())
        }
    }

    fn uri(&self, relative: &str) -> Option<Uri> {
        Uri::from_str(&file_uri(&self.folder.join(relative))).ok()
    }
}

pub(super) struct Definition {
    doc: DocHandle,
    root: Root,
}

impl Definition {
    pub(super) fn new(doc: DocHandle) -> Self {
        let folder = PathBuf::from(&doc.key.folder);
        let resolved = folder.canonicalize().unwrap_or_else(|_| folder.clone());
        let root = Root {
            folder,
            resolved,
            current: doc.path.clone(),
        };
        Self { doc, root }
    }

    /// Open other files through `navigate`. Only the current file uses the editor default.
    pub(super) fn show_document(&self, navigate: Navigate) -> ShowDocumentHandler {
        let root = self.root.clone();
        let encoding = self.doc.encoding();
        Rc::new(move |params, window, cx| {
            let target = match root.place(params.uri.as_str()) {
                Place::Current => return false,
                Place::Other(path) => Target::File(Jump {
                    folder: root.folder.to_string_lossy().into_owned(),
                    path,
                    position: params
                        .selection
                        .map(|range| range.start)
                        .unwrap_or_default(),
                    encoding,
                }),
                Place::Outside => Target::Outside,
            };
            navigate(target, window, cx);
            true
        })
    }
}

impl DefinitionProvider for Definition {
    fn definitions(
        &self,
        text: &Rope,
        offset: usize,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<gpui::Result<Vec<LocationLink>>> {
        let doc = &self.doc;
        let request = doc.request(text, "textDocument/definition", |_| doc.at(text, offset));
        let text = text.clone();
        let root = self.root.clone();
        let encoding = doc.encoding();
        doc.ask(request, Vec::new(), cx, move |reply| {
            links(&reply, &root, &text, encoding)
        })
    }
}

fn range(value: &Value, name: &str) -> Option<Range> {
    Range::deserialize(value.get(name)?).ok()
}

/// Read a `Location` or a `LocationLink`.
fn location(value: &Value) -> Option<(&str, Range, Option<Range>)> {
    if let Some(uri) = value.get("targetUri") {
        let target =
            range(value, "targetSelectionRange").or_else(|| range(value, "targetRange"))?;
        return Some((uri.as_str()?, target, range(value, "originSelectionRange")));
    }
    Some((value.get("uri")?.as_str()?, range(value, "range")?, None))
}

/// Normalize a definition reply. Other files keep server columns until they load.
fn links(reply: &Value, root: &Root, text: &Rope, encoding: Encoding) -> Vec<LocationLink> {
    let values: Vec<&Value> = match reply {
        Value::Array(values) => values.iter().take(MAX_LINKS).collect(),
        Value::Object(_) => vec![reply],
        _ => Vec::new(),
    };
    let mut found: Vec<(bool, LocationLink)> = values
        .into_iter()
        .filter_map(location)
        .filter_map(|(uri, target, origin)| {
            let place = root.place(uri);
            let (target_uri, target) = match &place {
                Place::Current => (
                    root.uri(&root.current)?,
                    encoding.range_to_editor(text, target)?,
                ),
                Place::Other(path) => (root.uri(path)?, target),
                Place::Outside => (Uri::from_str(OUTSIDE).ok()?, Range::default()),
            };
            let link = LocationLink {
                origin_selection_range: origin
                    .and_then(|origin| encoding.range_to_editor(text, origin)),
                target_uri,
                target_range: target,
                target_selection_range: target,
            };
            Some((place == Place::Outside, link))
        })
        .collect();
    // Prefer a target the editor can open.
    found.sort_by_key(|(outside, _)| *outside);
    found.into_iter().map(|(_, link)| link).collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn root() -> Root {
        Root {
            folder: PathBuf::from("/work"),
            resolved: PathBuf::from("/real/work"),
            current: "src/a.rs".to_string(),
        }
    }

    fn at(line: u32, character: u32) -> Value {
        json!({ "start": { "line": line, "character": character },
                "end": { "line": line, "character": character } })
    }

    #[test]
    fn targets_stay_inside_the_folder() {
        let root = root();
        assert_eq!(root.place("file:///work/src/a.rs"), Place::Current);
        assert_eq!(
            root.place("file:///real/work/src/b.rs"),
            Place::Other("src/b.rs".to_string())
        );
        for uri in [
            "file:///work/../etc/passwd",
            "file:///workshop/a.rs",
            "file:///work",
            "https://example.com/a.rs",
            "jdt://contents/a",
        ] {
            assert_eq!(root.place(uri), Place::Outside, "{uri}");
        }
    }

    #[test]
    fn every_reply_shape_becomes_a_link() {
        let text = Rope::from("😀x");
        let one = json!({ "uri": "file:///work/src/a.rs", "range": at(0, 2) });
        let found = links(&one, &root(), &text, Encoding::Utf16);
        assert_eq!(found[0].target_selection_range.start, Position::new(0, 1));

        let many = json!([
            { "uri": "file:///usr/lib/x.rs", "range": at(1, 0) },
            { "uri": "file:///work/src/b.rs", "range": at(3, 4) }
        ]);
        let found = links(&many, &root(), &text, Encoding::Utf16);
        assert_eq!(found[0].target_uri.as_str(), "file:///work/src/b.rs");
        assert_eq!(found[0].target_selection_range.start, Position::new(3, 4));
        assert_eq!(found[1].target_uri.as_str(), OUTSIDE);

        let linked = json!([{
            "targetUri": "file:///work/src/b.rs",
            "targetRange": at(5, 0),
            "targetSelectionRange": at(6, 1),
            "originSelectionRange": at(0, 2)
        }]);
        let found = links(&linked, &root(), &text, Encoding::Utf16);
        assert_eq!(found[0].target_selection_range.start, Position::new(6, 1));
        assert_eq!(
            found[0].origin_selection_range.unwrap().start,
            Position::new(0, 1)
        );
        assert!(links(&Value::Null, &root(), &text, Encoding::Utf16).is_empty());
    }
}
