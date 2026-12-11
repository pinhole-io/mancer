//! Linux primary-selection and clipboard helpers for text inputs.

use gpui::{App, ClipboardItem, Div, IntoElement, MouseButton, Window, div, prelude::*};
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::input::AnyInputState;

/// Read non-empty text from the Linux primary selection, falling back to the
/// regular clipboard when primary selection is empty.
pub(crate) fn read_primary_or_clipboard(cx: &App) -> Option<String> {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    if let Some(text) = cx
        .read_from_primary()
        .and_then(|item| item.text())
        .filter(|text| !text.is_empty())
    {
        return Some(text);
    }
    cx.read_from_clipboard()
        .and_then(|item| item.text())
        .filter(|text| !text.is_empty())
}

/// Write non-empty text to the Linux primary selection.
pub(crate) fn write_primary_selection(text: &str, cx: &mut App) {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    if !text.is_empty() {
        cx.write_to_primary(ClipboardItem::new_string(text.to_owned()));
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    let _ = (text, cx);
}

/// Wrap any `Input`, `Textarea`, or `Editor` element so middle-click focuses
/// and pastes from primary selection, and left-button selection syncs to the
/// primary selection.
pub(crate) fn primary_input(state: impl Into<AnyInputState>, child: impl IntoElement) -> Div {
    let state = state.into();
    let state_for_paste = state.clone();
    let state_for_copy = state;
    div()
        .on_mouse_down(MouseButton::Middle, move |_, window, cx| {
            if paste_primary_to(&state_for_paste, window, cx) {
                cx.stop_propagation();
            }
        })
        .on_mouse_up(MouseButton::Left, move |_, _, cx| {
            copy_primary_from(&state_for_copy, cx);
        })
        .child(child)
}

/// Paste primary selection (or clipboard fallback) into the window's currently
/// focused input, if any (covering embedded inputs such as `Combobox` search).
pub(crate) fn paste_primary_to_focused_input(window: &mut Window, cx: &mut App) -> bool {
    let Some(state) = window.focused_input(cx) else {
        return false;
    };
    paste_primary_to(&state, window, cx)
}

/// Focus `state` when editable and replace its selection with the primary
/// selection text. Returns `true` when the input is editable (whether or not
/// the clipboard held text) so outer handlers do not double-handle the click.
pub(crate) fn paste_primary_to(state: &AnyInputState, window: &mut Window, cx: &mut App) -> bool {
    let editable = match state {
        AnyInputState::Input(entity) => entity.read(cx).is_editable(),
        AnyInputState::Textarea(entity) => entity.read(cx).is_editable(),
        AnyInputState::Editor(entity) => entity.read(cx).is_editable(),
        AnyInputState::Otp(_) => return false,
    };
    if !editable {
        return false;
    }

    match state {
        AnyInputState::Input(entity) => {
            entity.update(cx, |input, cx| input.focus(window, cx));
        }
        AnyInputState::Textarea(entity) => {
            entity.update(cx, |input, cx| input.focus(window, cx));
        }
        AnyInputState::Editor(entity) => {
            entity.update(cx, |input, cx| input.focus(window, cx));
        }
        AnyInputState::Otp(_) => return false,
    }

    let Some(text) = read_primary_or_clipboard(cx) else {
        return true;
    };

    match state {
        AnyInputState::Input(entity) => {
            entity.update(cx, |input, cx| input.replace(text, window, cx));
        }
        AnyInputState::Textarea(entity) => {
            entity.update(cx, |input, cx| input.replace(text, window, cx));
        }
        AnyInputState::Editor(entity) => {
            entity.update(cx, |input, cx| input.replace(text, window, cx));
        }
        AnyInputState::Otp(_) => return false,
    }
    true
}

/// Copy any non-masked selection from `state` to the Linux primary selection.
pub(crate) fn copy_primary_from(state: &AnyInputState, cx: &mut App) {
    let selected = match state {
        AnyInputState::Input(entity) => {
            let input = entity.read(cx);
            input
                .is_copyable()
                .then(|| input.selected_value().to_string())
        }
        AnyInputState::Textarea(entity) => {
            let input = entity.read(cx);
            input
                .is_copyable()
                .then(|| input.selected_value().to_string())
        }
        AnyInputState::Editor(entity) => {
            let input = entity.read(cx);
            input
                .is_copyable()
                .then(|| input.selected_value().to_string())
        }
        AnyInputState::Otp(_) => None,
    };
    if let Some(text) = selected {
        write_primary_selection(&text, cx);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui_kit::TestAppContext;
    use gpui_kit::base::Root;
    use gpui_kit::component::input::{
        AnyInputState, Editor, EditorState, InlineToken, Input, InputEvent, InputState, SelectAll,
        Textarea, TextareaState,
    };
    use gpui_kit::{
        AppContext as _, ClipboardItem, Context, Entity, Render, Window, div, prelude::*, px, size,
    };

    use super::{copy_primary_from, paste_primary_to_focused_input, primary_input};

    struct ClipboardHarness {
        input: Entity<InputState>,
        masked: Entity<InputState>,
        textarea: Entity<TextareaState>,
        editor: Entity<EditorState>,
    }

    impl Render for ClipboardHarness {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .flex()
                .flex_col()
                .child(primary_input(self.input.clone(), Input::new(&self.input)))
                .child(primary_input(self.masked.clone(), Input::new(&self.masked)))
                .child(primary_input(
                    self.textarea.clone(),
                    Textarea::new(&self.textarea),
                ))
                .child(primary_input(
                    self.editor.clone(),
                    Editor::new(&self.editor),
                ))
        }
    }

    #[gpui_kit::test]
    fn cua_and_hardware_copy_cut_paste_work_across_all_input_modes(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::theme::apply_mancer_theme(cx);
            cx.bind_keys(crate::desk::app_key_bindings(cx));
        });

        let holder: Rc<RefCell<Option<Entity<ClipboardHarness>>>> = Rc::new(RefCell::new(None));
        let slot = holder.clone();
        let (_, cx) = cx.add_window_view(move |window, cx| {
            let harness = cx.new(|cx| ClipboardHarness {
                input: cx.new(|cx| InputState::new(window, cx)),
                masked: cx.new(|cx| InputState::new(window, cx).masked(true)),
                textarea: cx.new(|cx| TextareaState::new(window, cx)),
                editor: cx.new(|cx| EditorState::new(window, cx)),
            });
            *slot.borrow_mut() = Some(harness.clone());
            Root::new(harness, window, cx)
        });
        cx.simulate_resize(size(px(800.), px(600.)));
        cx.run_until_parked();

        let Some(harness) = holder.borrow_mut().take() else {
            panic!("harness was not initialized");
        };

        // Single-line Input: ctrl-a, ctrl-insert (copy), shift-delete (cut), shift-insert (paste).
        let input = cx.update(|_, cx| harness.read(cx).input.clone());
        cx.update(|window, cx| {
            input.update(cx, |s, cx| {
                s.set_value("hello world", window, cx);
                s.focus(window, cx);
            });
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();

        cx.simulate_keystrokes("ctrl-a ctrl-insert");
        cx.run_until_parked();
        assert_eq!(
            cx.update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text())),
            Some("hello world".to_string())
        );

        cx.simulate_keystrokes("shift-delete");
        cx.run_until_parked();
        assert_eq!(cx.update(|_, cx| input.read(cx).value().to_string()), "");

        cx.simulate_keystrokes("shift-insert");
        cx.run_until_parked();
        assert_eq!(
            cx.update(|_, cx| input.read(cx).value().to_string()),
            "hello world"
        );

        // Hardware XF86 keys: copy / cut / paste.
        cx.simulate_keystrokes("ctrl-a cut");
        cx.run_until_parked();
        assert_eq!(cx.update(|_, cx| input.read(cx).value().to_string()), "");
        cx.simulate_keystrokes("paste");
        cx.run_until_parked();
        assert_eq!(
            cx.update(|_, cx| input.read(cx).value().to_string()),
            "hello world"
        );

        // Multi-line Textarea with InlineToken and Change event on paste.
        let textarea = cx.update(|_, cx| harness.read(cx).textarea.clone());
        let changes = Rc::new(RefCell::new(0usize));
        let changes_ref = changes.clone();
        let _sub = cx.update(|_, cx| {
            cx.subscribe(&textarea, move |_, event: &InputEvent, _| {
                if matches!(event, InputEvent::Change) {
                    *changes_ref.borrow_mut() += 1;
                }
            })
        });
        cx.update(|window, cx| {
            textarea.update(cx, |s, cx| {
                s.set_value("see ", window, cx);
                let end = s.value().len();
                let _ = s.replace_range_with_token(
                    end..end,
                    InlineToken::new("src/main.rs", "@src/main.rs"),
                    window,
                    cx,
                );
                s.focus(window, cx);
            });
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();
        let before_changes = *changes.borrow();
        cx.update(|window, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(" please".to_string()));
            window.dispatch_action(Box::new(gpui_kit::component::input::Paste), cx);
        });
        cx.run_until_parked();
        assert!(*changes.borrow() > before_changes);
        assert_eq!(
            cx.update(|_, cx| textarea.read(cx).value().to_string()),
            "see @src/main.rs please"
        );
        cx.simulate_keystrokes("ctrl-a ctrl-insert");
        cx.run_until_parked();
        assert_eq!(
            cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text())),
            Some("see @src/main.rs please".to_string())
        );

        // EditorState: ctrl-a, copy, cut, paste.
        let editor = cx.update(|_, cx| harness.read(cx).editor.clone());
        cx.update(|window, cx| {
            editor.update(cx, |s, cx| {
                s.set_value("let x = 1;", window, cx);
                s.focus(window, cx);
            });
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("ctrl-a ctrl-insert shift-delete shift-insert");
        cx.run_until_parked();
        assert_eq!(
            cx.update(|_, cx| editor.read(cx).value().to_string()),
            "let x = 1;"
        );
    }

    #[gpui_kit::test]
    fn primary_selection_pastes_focused_input_and_guards_masked_fields(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::theme::apply_mancer_theme(cx);
        });

        let holder: Rc<RefCell<Option<Entity<ClipboardHarness>>>> = Rc::new(RefCell::new(None));
        let slot = holder.clone();
        let (_, cx) = cx.add_window_view(move |window, cx| {
            let harness = cx.new(|cx| ClipboardHarness {
                input: cx.new(|cx| InputState::new(window, cx)),
                masked: cx.new(|cx| InputState::new(window, cx).masked(true)),
                textarea: cx.new(|cx| TextareaState::new(window, cx)),
                editor: cx.new(|cx| EditorState::new(window, cx)),
            });
            *slot.borrow_mut() = Some(harness.clone());
            Root::new(harness, window, cx)
        });
        cx.simulate_resize(size(px(800.), px(600.)));
        cx.run_until_parked();

        let Some(harness) = holder.borrow_mut().take() else {
            panic!("harness was not initialized");
        };

        let (input, masked) = cx.update(|_, cx| {
            let h = harness.read(cx);
            (h.input.clone(), h.masked.clone())
        });

        // Masked input must never leak its selection to the primary buffer.
        cx.update(|window, cx| {
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            cx.write_to_primary(ClipboardItem::new_string("clean".to_string()));
            masked.update(cx, |s, cx| {
                s.set_value("super-secret", window, cx);
                s.focus(window, cx);
            });
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.dispatch_action(Box::new(SelectAll), cx);
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            copy_primary_from(&AnyInputState::Input(masked.clone()), cx);
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            assert_eq!(
                cx.read_from_primary().and_then(|c| c.text()),
                Some("clean".to_string())
            );
        });

        // Focused input receives primary selection paste (fallback to clipboard if primary absent).
        cx.update(|window, cx| {
            input.update(cx, |s, cx| {
                s.set_value("prefix ", window, cx);
                s.focus(window, cx);
            });
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            cx.write_to_primary(ClipboardItem::new_string("primary-text".to_string()));
            #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
            cx.write_to_clipboard(ClipboardItem::new_string("primary-text".to_string()));
            assert!(paste_primary_to_focused_input(window, cx));
        });
        cx.run_until_parked();
        assert_eq!(
            cx.update(|_, cx| input.read(cx).value().to_string()),
            "prefix primary-text"
        );
    }
}
