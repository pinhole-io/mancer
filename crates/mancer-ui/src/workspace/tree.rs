//! File tree for the active thread folder.

use std::collections::{HashMap, HashSet};

use gpui::{Context, Entity, MouseButton, SharedString, div, prelude::*, px, uniform_list};
use mancer_protocol::{FsEntry, FsEntryKind};

use crate::desk::Desk;
use crate::style;

/// One visible row after open directories are expanded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TreeRow {
    pub path: String,
    pub name: String,
    pub depth: usize,
    pub kind: FsEntryKind,
    pub open: bool,
}

/// Directory cache for the code pane.
#[derive(Default)]
pub(crate) struct FileTree {
    pub root: String,
    pub expanded: HashSet<String>,
    pub children: HashMap<String, Vec<FsEntry>>,
    pub loading: HashSet<String>,
    pub selected: Option<String>,
    pub error: String,
}

impl FileTree {
    pub(crate) fn set_root(&mut self, root: String) {
        if self.root == root {
            return;
        }
        self.root = root;
        self.expanded.clear();
        self.children.clear();
        self.loading.clear();
        self.selected = None;
        self.error.clear();
    }

    pub(crate) fn apply_list(&mut self, path: &str, entries: Vec<FsEntry>) {
        self.error.clear();
        self.loading.remove(path);
        self.children.insert(path.to_string(), entries);
    }

    pub(crate) fn fail(&mut self, message: String) {
        self.error = message;
    }

    pub(crate) fn rows(&self) -> Vec<TreeRow> {
        let Some(entries) = self.children.get("") else {
            return Vec::new();
        };
        let mut rows = Vec::new();
        walk(entries, &self.children, &self.expanded, 0, &mut rows);
        rows
    }
}

fn walk(
    entries: &[FsEntry],
    children: &HashMap<String, Vec<FsEntry>>,
    expanded: &HashSet<String>,
    depth: usize,
    rows: &mut Vec<TreeRow>,
) {
    for entry in entries {
        let open = entry.kind == FsEntryKind::Dir && expanded.contains(&entry.path);
        rows.push(TreeRow {
            path: entry.path.clone(),
            name: entry.name.clone(),
            depth,
            kind: entry.kind,
            open,
        });
        if open && let Some(nested) = children.get(&entry.path) {
            walk(nested, children, expanded, depth + 1, rows);
        }
    }
}

pub(crate) fn view(cx: &mut Context<Desk>, tree: &FileTree, width: f32) -> impl gpui::IntoElement {
    let rows = tree.rows();
    let selected = tree.selected.clone();
    let title: SharedString = folder_name(&tree.root).into();
    let desk = cx.entity();
    let count = rows.len();
    let list = uniform_list("file-tree", count, move |range, _, _| {
        let desk = desk.clone();
        let rows = rows.clone();
        let selected = selected.clone();
        range
            .filter_map(|index| rows.get(index).cloned())
            .map(|row| tree_row(desk.clone(), row, selected.clone()))
            .collect()
    })
    .size_full();
    let mut body = style::pane()
        .w(px(width))
        .h_full()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .border_r_1()
        .border_color(style::border())
        .child(
            div()
                .h(style::bar())
                .min_h(style::bar())
                .max_h(style::bar())
                .px_2()
                .flex()
                .items_center()
                .justify_between()
                .border_b_1()
                .border_color(style::border())
                .child(style::line_ink(title).text_xs().truncate())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(style::mark_button(
                            "tree-refresh",
                            "↻",
                            false,
                            cx.listener(|desk, _, _, cx| {
                                desk.refresh_tree();
                                cx.notify();
                            }),
                        ))
                        .child(style::mark_button(
                            "code-pane-close",
                            "×",
                            false,
                            cx.listener(|desk, _, _, cx| {
                                desk.close_code(cx);
                            }),
                        )),
                ),
        );
    if !tree.error.is_empty() {
        body = body.child(div().px_2().py_1().child(style::alarm(tree.error.clone())));
    }
    if count == 0 && tree.error.is_empty() {
        body = body.child(div().px_2().py_2().child(style::meta("No files.")));
    }
    body.child(div().flex_1().min_h(px(0.)).child(list))
}

fn folder_name(path: &str) -> String {
    let path = path.trim();
    if path.is_empty() {
        return "folder".to_string();
    }
    std::path::Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or(path)
        .to_string()
}

fn tree_row(
    desk: Entity<Desk>,
    row: TreeRow,
    selected: Option<String>,
) -> gpui::Stateful<gpui::Div> {
    let path = row.path.clone();
    let on = selected.as_deref() == Some(row.path.as_str());
    let mark = match row.kind {
        FsEntryKind::Dir if row.open => "▾",
        FsEntryKind::Dir => "▸",
        FsEntryKind::File => " ",
    };
    let label: SharedString = row.name.into();
    let mut face = div()
        .id(SharedString::from(format!("tree-{path}")))
        .h(px(24.))
        .w_full()
        .flex()
        .items_center()
        .pl(px(8. + row.depth as f32 * 12.))
        .pr_2()
        .gap_1()
        .text_xs()
        .cursor_pointer()
        .child(style::meta(mark).flex_none())
        .child(style::line_ink(label).truncate());
    if on {
        face = face.bg(style::selected()).text_color(style::text());
    } else {
        face = face
            .text_color(style::muted())
            .hover(|item| item.bg(style::row_hover()).text_color(style::text()));
    }
    let open_path = path.clone();
    face.on_mouse_down(MouseButton::Left, move |_, _, cx| {
        let path = open_path.clone();
        desk.update(cx, |desk, cx| {
            desk.pick_tree(&path);
            cx.notify();
        });
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, path: &str, kind: FsEntryKind) -> FsEntry {
        FsEntry {
            name: name.to_string(),
            path: path.to_string(),
            kind,
            size: 1,
        }
    }

    #[test]
    fn an_open_directory_lists_its_children_under_it() {
        let mut tree = FileTree::default();
        tree.apply_list(
            "",
            vec![
                entry("src", "src", FsEntryKind::Dir),
                entry("readme.md", "readme.md", FsEntryKind::File),
            ],
        );
        tree.apply_list(
            "src",
            vec![entry("main.rs", "src/main.rs", FsEntryKind::File)],
        );
        tree.expanded.insert("src".to_string());
        let rows = tree.rows();
        assert_eq!(rows[0].name, "src");
        assert!(rows[0].open);
        assert_eq!(rows[1].path, "src/main.rs");
        assert_eq!(rows[1].depth, 1);
        assert_eq!(rows[2].name, "readme.md");
    }
}
