//! Code pane and terminal pane actions.

use gpui::{Context, Window};
use mancer_protocol::{FsEntry, FsEntryKind};

use crate::workspace::{EditorEvent, TerminalEvent, TerminalView};

use super::{Desk, ToggleCode, ToggleTerminal};

impl Desk {
    pub(super) fn toggle_code(&mut self, _: &ToggleCode, _: &mut Window, cx: &mut Context<Self>) {
        self.code_open = !self.code_open;
        if self.code_open {
            self.sync_code_folder();
        }
        cx.notify();
    }

    pub(super) fn toggle_terminal(
        &mut self,
        _: &ToggleTerminal,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.terminal_open = !self.terminal_open;
        if self.terminal_open {
            self.terminal
                .update(cx, |terminal, cx| terminal.open_if_needed(cx));
        }
        cx.notify();
    }

    pub(super) fn sync_code_folder(&mut self) {
        if !self.code_open {
            return;
        }
        if self.tree.root == self.thread.folder && self.tree.children.contains_key("") {
            return;
        }
        self.tree.set_root(self.thread.folder.clone());
        self.link.fs_list(String::new());
    }

    pub(crate) fn refresh_tree(&mut self) {
        self.tree.children.remove("");
        self.tree.loading.remove("");
        self.link.fs_list(String::new());
    }

    pub(crate) fn pick_tree(&mut self, path: &str) {
        let Some(row) = self.tree.rows().into_iter().find(|row| row.path == path) else {
            return;
        };
        self.tree.selected = Some(path.to_string());
        if row.kind == FsEntryKind::Dir {
            if !self.tree.expanded.insert(path.to_string()) {
                self.tree.expanded.remove(path);
                return;
            }
            if !self.tree.children.contains_key(path) {
                self.tree.loading.insert(path.to_string());
                self.link.fs_list(path.to_string());
            }
            return;
        }
        self.link.fs_read(path.to_string());
    }

    pub(super) fn on_listed(&mut self, root: String, path: String, entries: Vec<FsEntry>) {
        if path.is_empty() && !root.is_empty() {
            self.tree.root = root;
        }
        self.tree.apply_list(&path, entries);
    }

    pub(crate) fn close_code(&mut self, cx: &mut Context<Self>) {
        self.code_open = false;
        cx.notify();
    }

    pub(super) fn on_editor(&mut self, event: &EditorEvent, cx: &mut Context<Self>) {
        match event {
            EditorEvent::Save {
                path,
                text,
                version,
            } => {
                self.link
                    .fs_write(path.clone(), text.clone(), version.clone());
            }
            EditorEvent::Reload { path } => self.link.fs_read(path.clone()),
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
            TerminalEvent::Open { cols, rows } => self.link.terminal_open(*cols, *rows),
            TerminalEvent::Restart { cols, rows } => {
                if let Some(id) = terminal.read(cx).session_id() {
                    self.link.terminal_close(id.to_string());
                }
                self.link.terminal_open(*cols, *rows);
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
            }
        }
    }
}
