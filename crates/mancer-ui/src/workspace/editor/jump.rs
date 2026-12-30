//! Follow a definition into another file.

use super::lsp::Target;
use super::*;

impl CodeEditor {
    pub(super) fn navigate(&mut self, target: Target, cx: &mut Context<Self>) {
        match target {
            Target::Outside => {
                self.status = "the definition is outside this folder".to_string();
            }
            Target::File(jump) => {
                cx.emit(EditorEvent::OpenDefinition {
                    path: jump.path.clone(),
                    folder: jump.folder.clone(),
                });
                self.linting.jump = Some(jump);
            }
        }
        cx.notify();
    }

    /// Move the cursor to a definition once its file is open.
    pub(super) fn finish_jump(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(jump) = &self.linting.jump else {
            return;
        };
        let Some(tab) = self.tabs.iter().find(|tab| tab.path == jump.path) else {
            return;
        };
        let Some(state) = tab.state.clone() else {
            return;
        };
        if tab.folder == jump.folder {
            state.update(cx, |state, cx| {
                let position = jump.encoding.to_editor(state.text(), jump.position);
                state.set_cursor_position(position, window, cx);
            });
        }
        self.linting.jump = None;
    }

    /// Forget a pending jump to `path`.
    pub(crate) fn drop_jump(&mut self, path: &str) {
        if self
            .linting
            .jump
            .as_ref()
            .is_some_and(|jump| jump.path == path)
        {
            self.linting.jump = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui_kit::TestAppContext;
    use lsp_types::Position;

    use super::super::lint::tests::{editor, open};
    use super::super::lsp::Jump;
    use super::*;

    #[gpui_kit::test]
    fn a_definition_in_another_file_moves_the_cursor_after_it_loads(cx: &mut TestAppContext) {
        let (editor, cx) = editor(cx);
        open(&editor, "a.rs", "/work", cx);
        let asked = Rc::new(RefCell::new(Vec::new()));
        let seen = asked.clone();
        let _sub = cx.update(|_, cx| {
            cx.subscribe(&editor, move |_, event: &EditorEvent, _| {
                if let EditorEvent::OpenDefinition { path, .. } = event {
                    seen.borrow_mut().push(path.clone());
                }
            })
        });
        cx.update(|_, cx| {
            editor.update(cx, |editor, cx| {
                editor.navigate(Target::Outside, cx);
                assert!(!editor.status.is_empty());
                editor.navigate(
                    Target::File(Jump {
                        folder: "/work".to_string(),
                        path: "b.rs".to_string(),
                        position: Position::new(0, 3),
                        encoding: lsp::Encoding::Utf16,
                    }),
                    cx,
                );
            });
        });
        cx.run_until_parked();
        assert_eq!(*asked.borrow(), ["b.rs"]);
        open(&editor, "b.rs", "/work", cx);
        cx.update(|_, cx| {
            let editor = editor.read(cx);
            let state = editor.tabs[1].state.clone().unwrap();
            assert_eq!(state.read(cx).cursor_position(), Position::new(0, 3));
            assert!(editor.linting.jump.is_none());
        });
    }

    #[gpui_kit::test]
    fn a_language_server_edit_marks_the_file_dirty(cx: &mut TestAppContext) {
        let (editor, cx) = editor(cx);
        open(&editor, "a.rs", "/work", cx);
        cx.update(|window, cx| {
            let state = editor.read(cx).tabs[0].state.clone().unwrap();
            let edit = lsp_types::TextEdit::new(lsp_types::Range::default(), "x".to_string());
            state.update(cx, |state, cx| {
                state.apply_lsp_edits(&vec![edit], window, cx)
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| assert!(editor.read(cx).tabs[0].dirty));
    }
}
