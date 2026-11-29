//! File tree for the active thread folder.

use std::collections::{HashMap, HashSet};

use gpui::{App, Context, Entity, SharedString, div, prelude::*, px};
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::tree::{TreeItem, TreeState, tree};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use mancer_protocol::{FsEntry, FsEntryKind};

use crate::desk::Desk;

const PLACEHOLDER_PREFIX: &str = "__mancer_placeholder__:";

/// Directory cache and `TreeState` adapter for the code pane.
#[derive(Default)]
pub(crate) struct FileTree {
    pub root: String,
    pub expanded: HashSet<String>,
    pub children: HashMap<String, Vec<FsEntry>>,
    pub loading: HashSet<String>,
    pub selected: Option<String>,
    pub error: String,
    pub state: Option<Entity<TreeState>>,
}

impl FileTree {
    pub(crate) fn new(cx: &mut App) -> Self {
        let state = cx.new(|cx| TreeState::new(cx));
        Self {
            state: Some(state),
            ..Self::default()
        }
    }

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

    pub(crate) fn sync_state(&self, cx: &mut App) {
        let Some(state) = &self.state else {
            return;
        };
        let items = self.build_items();
        let selected_item = self
            .selected
            .as_deref()
            .and_then(|id| find_item_in(&items, id));
        state.update(cx, |tree_state, cx| {
            tree_state.set_items(items, cx);
            if let Some(item) = selected_item.as_ref() {
                tree_state.set_selected_item(Some(item), cx);
            }
        });
    }

    pub(crate) fn build_items(&self) -> Vec<TreeItem> {
        let Some(entries) = self.children.get("") else {
            return Vec::new();
        };
        build_tree_items(entries, &self.children, &self.expanded, &self.loading)
    }
}

fn find_item_in(items: &[TreeItem], id: &str) -> Option<TreeItem> {
    for item in items {
        if item.id.as_ref() == id {
            return Some(item.clone());
        }
        if let Some(found) = find_item_in(&item.children, id) {
            return Some(found);
        }
    }
    None
}

fn build_tree_items(
    entries: &[FsEntry],
    children: &HashMap<String, Vec<FsEntry>>,
    expanded: &HashSet<String>,
    loading: &HashSet<String>,
) -> Vec<TreeItem> {
    let mut items = Vec::with_capacity(entries.len());
    for entry in entries {
        if entry.kind == FsEntryKind::Dir {
            let is_open = expanded.contains(&entry.path);
            let child_items = match children.get(&entry.path) {
                Some(nested) if !nested.is_empty() => {
                    build_tree_items(nested, children, expanded, loading)
                }
                Some(_) => vec![
                    TreeItem::new(
                        format!("{PLACEHOLDER_PREFIX}empty:{}", entry.path),
                        "(empty)",
                    )
                    .disabled(true),
                ],
                None => {
                    let label = if loading.contains(&entry.path) {
                        "Loading..."
                    } else {
                        "..."
                    };
                    vec![
                        TreeItem::new(format!("{PLACEHOLDER_PREFIX}load:{}", entry.path), label)
                            .disabled(true),
                    ]
                }
            };
            items.push(
                TreeItem::new(entry.path.clone(), entry.name.clone())
                    .expanded(is_open)
                    .children(child_items),
            );
        } else {
            items.push(TreeItem::new(entry.path.clone(), entry.name.clone()));
        }
    }
    items
}

pub(crate) fn view(cx: &mut Context<Desk>, file_tree: &FileTree) -> impl gpui::IntoElement {
    let title: SharedString = folder_name(&file_tree.root).into();
    let count = file_tree.children.get("").map_or(0, Vec::len);
    let desk = cx.entity();

    let mut body = v_flex()
        .overflow_hidden()
        .bg(cx.theme().background)
        .size_full()
        .child(
            h_flex()
                .h(px(36.))
                .min_h(px(36.))
                .max_h(px(36.))
                .px_2()
                .items_center()
                .justify_between()
                .border_b_1()
                .border_color(cx.theme().border)
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().foreground)
                        .truncate()
                        .child(title),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap_1()
                        .child(
                            Button::new("tree-refresh")
                                .icon(IconName::RotateCw)
                                .xsmall()
                                .ghost()
                                .on_click(cx.listener(|desk, _, _, cx| {
                                    desk.refresh_tree(cx);
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("code-pane-close")
                                .icon(IconName::Close)
                                .xsmall()
                                .ghost()
                                .on_click(cx.listener(|desk, _, _, cx| {
                                    desk.close_code(cx);
                                })),
                        ),
                ),
        );

    if !file_tree.error.is_empty() {
        body = body.child(
            div()
                .px_2()
                .py_1()
                .child(Alert::error("tree-error", file_tree.error.clone()).small()),
        );
    }

    if count == 0 && file_tree.error.is_empty() {
        return body.child(
            div()
                .px_2()
                .py_2()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("No files."),
        );
    }

    if let Some(tree_state) = &file_tree.state {
        let tree_el = tree(tree_state, move |ix, entry, selected, _window, cx| {
            let item = entry.item();
            let path = item.id.clone();
            let is_placeholder = path.as_ref().starts_with(PLACEHOLDER_PREFIX);
            let is_folder = entry.is_folder();
            let is_open = entry.is_expanded();
            let desk = desk.clone();

            let icon_name = if is_folder {
                if is_open {
                    IconName::FolderOpen
                } else {
                    IconName::Folder
                }
            } else {
                IconName::File
            };

            let mut row = h_flex()
                .w_full()
                .min_w(px(0.))
                .pl(px(entry.depth() as f32 * 12.))
                .items_center()
                .gap_1p5()
                .text_xs();
            if is_folder {
                let chevron = if is_open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                };
                row = row.child(
                    Icon::new(chevron)
                        .xsmall()
                        .text_color(cx.theme().muted_foreground),
                );
            } else {
                row = row.child(div().w(px(12.)).flex_none());
            }
            if !is_placeholder {
                row = row.child(Icon::new(icon_name).xsmall().text_color(if selected {
                    cx.theme().foreground
                } else {
                    cx.theme().muted_foreground
                }));
            }
            row = row.child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .truncate()
                    .text_color(if is_placeholder {
                        cx.theme().muted_foreground
                    } else if selected {
                        cx.theme().foreground
                    } else {
                        cx.theme().muted_foreground
                    })
                    .child(item.label.clone()),
            );

            let open_path = path.to_string();
            let mut list_item = ListItem::new(("tree-row", ix))
                .py_0p5()
                .px_1p5()
                .selected(selected)
                .child(row);
            if !is_folder && !is_placeholder {
                list_item = list_item.on_click(move |_, _, cx| {
                    let path = open_path.clone();
                    desk.update(cx, |desk, cx| {
                        desk.open_tree_file(&path);
                        cx.notify();
                    });
                });
            }
            list_item
        });

        body = body.child(div().flex_1().min_h(px(0.)).child(tree_el));
    }

    body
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
        let items = tree.build_items();
        assert_eq!(items.len(), 2);
        assert!(items[0].is_folder());
        assert!(items[0].is_expanded());
        assert_eq!(items[0].children.len(), 1);
        assert_eq!(items[0].children[0].id.as_ref(), "src/main.rs");
    }
}
