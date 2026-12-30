//! Code pane and terminal pane actions, guarded by active host folder.

use gpui::{Context, Window};
use gpui_kit::component::tree::TreeEvent;
use mancer_protocol::{FsEntry, valid_workspace_path};

use crate::workspace::{EditorEvent, TerminalEvent, TerminalView};

use super::{Desk, DeskEvent, ToggleCode, ToggleTerminal};

impl Desk {
    pub(super) fn toggle_code(&mut self, _: &ToggleCode, _: &mut Window, cx: &mut Context<Self>) {
        if self.active_folder().is_none() {
            self.code_open = false;
            cx.emit(DeskEvent::SyncDocks);
            cx.notify();
            return;
        }
        self.code_open = !self.code_open;
        if self.code_open {
            self.sync_code_folder();
        }
        cx.emit(DeskEvent::SyncDocks);
        cx.notify();
    }

    pub(super) fn toggle_terminal(
        &mut self,
        _: &ToggleTerminal,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.terminal_folder().is_none() {
            self.terminal_open = false;
            cx.emit(DeskEvent::SyncDocks);
            cx.notify();
            return;
        }
        self.terminal_open = !self.terminal_open;
        if self.terminal_open {
            self.terminal
                .update(cx, |terminal, cx| terminal.open_if_needed(cx));
        }
        cx.emit(DeskEvent::SyncDocks);
        cx.notify();
    }

    /// Close or resync workspace panes when switching between host-backed and VM/Chief targets.
    pub(super) fn sync_workspace_after_target_change(&mut self) {
        if let Some(folder) = self.active_folder().map(str::to_owned) {
            if self.code_open {
                self.sync_code_folder();
            }
            if self.git_open {
                self.refresh_git();
            }
            self.link.reviews(folder);
        } else {
            self.code_open = false;
            if self.terminal_folder().is_none() {
                self.terminal_open = false;
            }
            self.git_open = false;
            self.mention = None;
            self.path_query = None;
            self.paths.clear();
        }
    }

    pub(super) fn sync_code_folder(&mut self) {
        if !self.code_open {
            return;
        }
        let Some(folder) = self.active_folder().map(str::to_owned) else {
            self.code_open = false;
            return;
        };
        if self.tree.root == folder && self.tree.children.contains_key("") {
            return;
        }
        self.tree.set_root(folder.clone());
        self.link.fs_list(folder, String::new());
    }

    pub(crate) fn refresh_tree(&mut self, cx: &mut Context<Self>) {
        let Some(folder) = self.active_folder().map(str::to_owned) else {
            return;
        };
        self.tree.children.remove("");
        self.tree.loading.remove("");
        self.tree.sync_state(cx);
        self.link.fs_list(folder, String::new());
    }

    pub(crate) fn open_tree_file(&mut self, path: &str) {
        let Some(folder) = self.active_folder().map(str::to_owned) else {
            return;
        };
        self.tree.selected = Some(path.to_string());
        self.link.fs_read(folder, path.to_string());
    }

    /// Open `path` in the file tree and the editor.
    ///
    /// The path must already be relative to the thread folder. `fs/read`
    /// focuses the editor tab when the file arrives.
    pub(crate) fn open_changed_file(&mut self, path: &str, cx: &mut Context<Self>) {
        if !can_open_workspace_path(path) || self.active_folder().is_none() {
            return;
        }
        self.code_open = true;
        self.sync_code_folder();
        self.reveal_ancestors(path);
        self.open_tree_file(path);
        self.tree.sync_state(cx);
        cx.emit(DeskEvent::SyncDocks);
        cx.notify();
    }

    fn reveal_ancestors(&mut self, path: &str) {
        let Some(folder) = self.active_folder().map(str::to_owned) else {
            return;
        };
        let mut parents = Vec::new();
        let mut rest = path;
        while let Some((parent, _)) = rest.rsplit_once('/') {
            if parent.is_empty() {
                break;
            }
            parents.push(parent.to_string());
            rest = parent;
        }
        for parent in parents.into_iter().rev() {
            self.tree.expanded.insert(parent.clone());
            if !self.tree.children.contains_key(&parent) && self.tree.loading.insert(parent.clone())
            {
                self.link.fs_list(folder.clone(), parent);
            }
        }
    }

    pub(super) fn on_tree_event(&mut self, event: &TreeEvent, cx: &mut Context<Self>) {
        match event {
            TreeEvent::Expanded(id) => {
                let path = id.to_string();
                self.tree.expanded.insert(path.clone());
                if !self.tree.children.contains_key(&path)
                    && let Some(folder) = self.active_folder().map(str::to_owned)
                {
                    self.tree.loading.insert(path.clone());
                    self.tree.sync_state(cx);
                    self.link.fs_list(folder, path);
                }
            }
            TreeEvent::Collapsed(id) => {
                self.tree.expanded.remove(id.as_ref());
            }
        }
    }

    pub(super) fn on_listed(
        &mut self,
        root: String,
        path: String,
        entries: Vec<FsEntry>,
        cx: &mut Context<Self>,
    ) {
        if path.is_empty() && !root.is_empty() {
            if self.active_folder() != Some(root.as_str()) {
                return;
            }
            self.tree.set_root(root);
        }
        self.tree.apply_list(&path, entries);
        self.tree.sync_state(cx);
    }

    pub(crate) fn close_code(&mut self, cx: &mut Context<Self>) {
        self.code_open = false;
        cx.emit(DeskEvent::SyncDocks);
        cx.notify();
    }

    pub(super) fn on_editor(&mut self, event: &EditorEvent, cx: &mut Context<Self>) {
        let active = self.active_folder().map(str::to_owned);
        match event {
            EditorEvent::Save {
                path,
                text,
                version,
                folder,
            } => {
                let Some(folder) = file_folder(active.as_deref(), folder) else {
                    return;
                };
                self.link
                    .fs_write(folder, path.clone(), text.clone(), version.clone());
            }
            EditorEvent::Reload { path, folder } => {
                let Some(folder) = file_folder(active.as_deref(), folder) else {
                    return;
                };
                self.link.fs_read(folder, path.clone());
            }
            EditorEvent::OpenDefinition { path, folder } => {
                let open = self.editor.read(cx).contains(path);
                let open_folder = self.editor.read(cx).folder_of(path);
                // A read file is filed under the active folder.
                if !can_open_workspace_path(path)
                    || active.as_deref() != Some(folder.as_str())
                    || (open && open_folder != *folder)
                {
                    self.editor.update(cx, |editor, _| editor.drop_jump(path));
                } else if open {
                    self.editor
                        .update(cx, |editor, cx| editor.focus_path(path, cx));
                    cx.emit(DeskEvent::OpenFile(path.clone()));
                } else {
                    self.open_changed_file(path, cx);
                }
            }
            EditorEvent::PaneClosed => cx.notify(),
        }
    }

    pub(super) fn on_terminal(
        &mut self,
        terminal: &gpui::Entity<TerminalView>,
        event: &TerminalEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            TerminalEvent::Open { cols, rows } => {
                let Some(folder) = self.terminal_folder() else {
                    self.terminal_open = false;
                    return;
                };
                self.link.terminal_open(folder, *cols, *rows);
            }
            TerminalEvent::Restart { cols, rows } => {
                if let Some(id) = terminal.read(cx).session_id() {
                    self.link.terminal_close(id.to_string());
                }
                let Some(folder) = self.terminal_folder() else {
                    self.terminal_open = false;
                    return;
                };
                self.link.terminal_open(folder, *cols, *rows);
            }
            TerminalEvent::Write { data } => {
                if let Some(id) = terminal.read(cx).session_id() {
                    self.link.terminal_write(id.to_string(), data.clone());
                }
            }
            TerminalEvent::Resize { cols, rows } => {
                if let Some(id) = terminal.read(cx).session_id() {
                    self.link.terminal_resize(id.to_string(), *cols, *rows);
                }
            }
            TerminalEvent::Close => {
                if let Some(id) = terminal.read(cx).session_id() {
                    self.link.terminal_close(id.to_string());
                }
                self.terminal_open = false;
                cx.emit(DeskEvent::SyncDocks);
            }
        }
    }
}

/// A click may open this path. An empty path, an absolute path, and `..` stay closed.
fn can_open_workspace_path(path: &str) -> bool {
    !path.is_empty() && valid_workspace_path(path)
}

/// Folder a file buffer belongs to. The saved folder wins over the active thread.
fn file_folder(active: Option<&str>, saved: &str) -> Option<String> {
    if !saved.is_empty() {
        Some(saved.to_string())
    } else {
        active.map(str::to_string)
    }
}

#[cfg(test)]
mod tests {
    use super::can_open_workspace_path;

    #[test]
    fn a_changed_path_must_stay_in_the_workspace() {
        assert!(can_open_workspace_path("src/main.rs"));
        assert!(!can_open_workspace_path("../secret"));
        assert!(!can_open_workspace_path("/etc/passwd"));
        assert!(!can_open_workspace_path(""));
    }
}
