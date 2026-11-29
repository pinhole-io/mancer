//! Code editor backed by `gpui-kit` `Editor`, `TabBar`, `ContextMenu`, `Alert`, and `StatusBar`.

use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, SharedString, Subscription, Window,
    actions, div, prelude::*, px,
};
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Editor, EditorState, InputEvent, TabSize};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, h_flex, v_flex};

actions!(mancer_editor, [SaveFile]);

pub(crate) enum EditorEvent {
    Save {
        path: String,
        text: String,
        version: Option<String>,
    },
    Reload {
        path: String,
    },
    /// The last file tab closed. The editor pane should leave the layout.
    PaneClosed,
}

pub(crate) struct CodeEditor {
    focus: FocusHandle,
    tabs: Vec<FileTab>,
    active: usize,
    conflict: Option<String>,
    status: String,
    force: Vec<String>,
    wants_focus: bool,
    applied: Option<EditorOptions>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct EditorOptions {
    line_numbers: bool,
    soft_wrap: bool,
    folding: bool,
    tab_size: u8,
    auto_close: bool,
    smart_indent: bool,
}

impl EditorOptions {
    fn current() -> Self {
        let prefs = crate::prefs::current();
        Self {
            line_numbers: prefs.line_numbers,
            soft_wrap: prefs.soft_wrap,
            folding: prefs.folding,
            tab_size: prefs.tab_size,
            auto_close: prefs.auto_close,
            smart_indent: prefs.smart_indent,
        }
    }
}

struct FileTab {
    path: String,
    version: String,
    dirty: bool,
    pending: Option<String>,
    pending_text: Option<String>,
    state: Option<Entity<EditorState>>,
    _sub: Option<Subscription>,
}

impl FileTab {
    fn open(path: &str, text: &str, version: &str) -> Self {
        Self {
            path: path.to_string(),
            version: version.to_string(),
            dirty: false,
            pending: None,
            pending_text: Some(text.to_string()),
            state: None,
            _sub: None,
        }
    }

    fn current_text(&self, cx: &App) -> String {
        if let Some(state) = &self.state {
            state.read(cx).value().to_string()
        } else {
            self.pending_text.clone().unwrap_or_default()
        }
    }
}

impl EventEmitter<EditorEvent> for CodeEditor {}

impl Focusable for CodeEditor {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        if let Some(tab) = self.tabs.get(self.active)
            && let Some(state) = &tab.state
        {
            return state.read(cx).focus_handle(cx);
        }
        self.focus.clone()
    }
}

impl CodeEditor {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            tabs: Vec::new(),
            active: 0,
            conflict: None,
            status: String::new(),
            force: Vec::new(),
            wants_focus: false,
            applied: None,
        }
    }

    pub(crate) fn open_file(
        &mut self,
        path: &str,
        text: &str,
        version: &str,
        cx: &mut Context<Self>,
    ) {
        let force = self.force.iter().position(|item| item == path);
        if let Some(index) = force {
            self.force.remove(index);
        }
        if let Some(index) = self.tabs.iter().position(|tab| tab.path == path) {
            let tab = &mut self.tabs[index];
            if tab.dirty && tab.version != version && force.is_none() {
                self.active = index;
                self.conflict = Some(path.to_string());
                self.status = "the file changed".to_string();
                cx.notify();
                return;
            }
            if !tab.dirty || force.is_some() {
                tab.version = version.to_string();
                tab.dirty = false;
                tab.pending = None;
                tab.pending_text = Some(text.to_string());
            }
            self.active = index;
        } else {
            self.tabs.push(FileTab::open(path, text, version));
            self.active = self.tabs.len() - 1;
        }
        self.conflict = None;
        self.status.clear();
        self.wants_focus = true;
        cx.notify();
    }

    pub(crate) fn note_written(&mut self, path: &str, version: &str, cx: &mut Context<Self>) {
        let Some(index) = self.tabs.iter().position(|tab| tab.path == path) else {
            return;
        };
        let current = self.tabs[index].current_text(cx);
        let tab = &mut self.tabs[index];
        tab.version = version.to_string();
        if tab.pending.as_deref() == Some(current.as_str()) {
            tab.dirty = false;
            tab.pending = None;
        }
        self.conflict = None;
        self.status = "saved".to_string();
        cx.notify();
    }

    pub(crate) fn note_failed(&mut self, path: &str, message: &str, cx: &mut Context<Self>) {
        if self.tabs.iter().any(|tab| tab.path == path) {
            self.status = message.to_string();
            if message == "the file changed" {
                self.conflict = Some(path.to_string());
            }
            cx.notify();
        }
    }

    fn tab(&self) -> Option<&FileTab> {
        self.tabs.get(self.active)
    }

    fn sync_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let options = EditorOptions::current();
        for index in 0..self.tabs.len() {
            let needs_create = self.tabs[index].state.is_none();
            if needs_create {
                let path = self.tabs[index].path.clone();
                let lang = language_from_path(&path);
                let initial = self.tabs[index].pending_text.take().unwrap_or_default();
                let state = cx.new(|cx| {
                    EditorState::new(window, cx)
                        .language(lang)
                        .line_number(options.line_numbers)
                        .soft_wrap(options.soft_wrap)
                        .folding(options.folding)
                        .tab_size(TabSize {
                            tab_size: usize::from(options.tab_size),
                            hard_tabs: false,
                        })
                        .auto_close(options.auto_close)
                        .smart_indent(options.smart_indent)
                        .active_line_only_when_focused(true)
                        .default_value(&initial)
                });
                let path_for_sub = path;
                let sub = cx.subscribe(&state, move |editor, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change)
                        && let Some(tab) = editor.tabs.iter_mut().find(|t| t.path == path_for_sub)
                    {
                        tab.dirty = true;
                        editor.status.clear();
                        cx.notify();
                    }
                });
                self.tabs[index].state = Some(state);
                self.tabs[index]._sub = Some(sub);
            } else if let Some(pending_text) = self.tabs[index].pending_text.take()
                && let Some(state) = self.tabs[index].state.clone()
            {
                state.update(cx, |s, cx| s.set_value(&pending_text, window, cx));
                self.tabs[index].dirty = false;
                self.tabs[index].pending = None;
            }
        }

        if self.wants_focus {
            if let Some(tab) = self.tabs.get(self.active)
                && let Some(state) = &tab.state
            {
                state.read(cx).focus_handle(cx).focus(window, cx);
            }
            self.wants_focus = false;
        }
        if self.applied != Some(options) {
            self.applied = Some(options);
            self.apply_options(options, window, cx);
        }
    }

    fn apply_options(&self, options: EditorOptions, window: &mut Window, cx: &mut Context<Self>) {
        let tab = TabSize {
            tab_size: usize::from(options.tab_size),
            hard_tabs: false,
        };
        for tab_state in self.tabs.iter().filter_map(|tab| tab.state.clone()) {
            tab_state.update(cx, |state, cx| {
                state.set_line_number(options.line_numbers, window, cx);
                state.set_soft_wrap(options.soft_wrap, window, cx);
                state.set_folding(options.folding, window, cx);
                state.set_tab_size(tab, cx);
                state.set_auto_close(options.auto_close, window, cx);
                state.set_smart_indent(options.smart_indent, window, cx);
            });
        }
    }

    fn save(&mut self, overwrite: bool, cx: &mut Context<Self>) {
        let Some(index) = self.tabs.get(self.active).map(|_| self.active) else {
            return;
        };
        let text = self.tabs[index].current_text(cx);
        let path = self.tabs[index].path.clone();
        let version = (!overwrite).then(|| self.tabs[index].version.clone());
        self.tabs[index].pending = Some(text.clone());
        self.status = "saving".to_string();
        cx.emit(EditorEvent::Save {
            path,
            text,
            version,
        });
        cx.notify();
    }

    fn close_index(&mut self, index: usize, cut: TabCut, cx: &mut Context<Self>) {
        if !close_tabs(&mut self.tabs, &mut self.active, index, cut) {
            return;
        }
        self.conflict = None;
        self.status.clear();
        if self.tabs.is_empty() {
            cx.emit(EditorEvent::PaneClosed);
        }
        cx.notify();
    }
}

impl Render for CodeEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_tabs(window, cx);

        let count = self.tabs.len();
        let editor_entity = cx.entity();
        let mut bar = TabBar::new("editor-tabs")
            .h(px(36.))
            .small()
            .selected_index(self.active)
            .on_click(cx.listener(|editor, index: &usize, _, cx| {
                if *index < editor.tabs.len() {
                    editor.active = *index;
                    editor.conflict = None;
                    editor.wants_focus = true;
                    cx.notify();
                }
            }));

        for (index, tab) in self.tabs.iter().enumerate() {
            let title: SharedString = if tab.dirty {
                format!("{} *", tab_name(&tab.path))
            } else {
                tab_name(&tab.path).to_string()
            }
            .into();
            let entity_for_ctx = editor_entity.clone();
            let label_with_menu = div()
                .id(SharedString::from(format!("tab-label-{index}")))
                .truncate()
                .child(title)
                .context_menu(move |mut menu, _, _| {
                    let commands = [
                        (TabCut::One, "Close", true),
                        (TabCut::Others, "Close others", count > 1),
                        (TabCut::Left, "Close to the left", index > 0),
                        (TabCut::Right, "Close to the right", index + 1 < count),
                        (TabCut::All, "Close all", count > 0),
                    ];
                    for (cut, label, enabled) in commands {
                        if !enabled {
                            continue;
                        }
                        let editor = entity_for_ctx.clone();
                        menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                            editor.update(cx, |ed, cx| ed.close_index(index, cut, cx));
                        }));
                    }
                    menu
                });

            let close_btn = Button::new(SharedString::from(format!("tab-close-{index}")))
                .icon(IconName::Close)
                .xsmall()
                .ghost()
                .on_click(cx.listener(move |editor, _, _, cx| {
                    editor.close_index(index, TabCut::One, cx);
                }));

            bar = bar.child(Tab::new().child(label_with_menu).suffix(close_btn));
        }

        let active_editor = self
            .tab()
            .and_then(|tab| tab.state.as_ref())
            .map(|state| {
                crate::clipboard::primary_input(
                    state.clone(),
                    Editor::new(state)
                        .appearance(false)
                        .bordered(false)
                        .size_full(),
                )
                .size_full()
                .into_any_element()
            })
            .unwrap_or_else(|| {
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("Pick a file to view.")
                    .into_any_element()
            });

        let mut root = v_flex()
            .key_context("CodeEditor")
            .track_focus(&self.focus)
            .on_action(cx.listener(|editor, _: &SaveFile, _, cx| {
                editor.save(false, cx);
            }))
            .overflow_hidden()
            .bg(cx.theme().background)
            .size_full()
            .child(bar);

        if let Some(conflict) = self.conflict.clone() {
            root = root.child(conflict_bar(cx, conflict));
        }

        root.child(div().flex_1().min_h(px(0.)).w_full().child(active_editor))
            .child(status_bar(self, cx))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TabCut {
    One,
    Others,
    Left,
    Right,
    All,
}

fn tab_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

pub(crate) fn language_from_path(path: &str) -> &'static str {
    let ext = path
        .rsplit('.')
        .next()
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match ext.as_str() {
        "rs" => "rust",
        "py" | "pyi" => "python",
        "js" | "mjs" | "cjs" => "javascript",
        "ts" | "mts" | "cts" | "tsx" | "jsx" => "typescript",
        "lua" => "lua",
        "sh" | "bash" | "zsh" => "bash",
        "md" | "markdown" => "markdown",
        "toml" => "toml",
        "json" | "jsonc" => "json",
        _ => "text",
    }
}

fn close_tabs(tabs: &mut Vec<FileTab>, active: &mut usize, index: usize, cut: TabCut) -> bool {
    if index >= tabs.len() {
        return false;
    }
    let active_path = tabs.get(*active).map(|tab| tab.path.clone());
    let clicked_path = Some(tabs[index].path.clone());
    match cut {
        TabCut::One => {
            tabs.remove(index);
        }
        TabCut::Others => {
            tabs.retain(|tab| Some(&tab.path) == clicked_path.as_ref());
        }
        TabCut::Left => {
            tabs.drain(..index);
        }
        TabCut::Right => {
            tabs.truncate(index + 1);
        }
        TabCut::All => {
            tabs.clear();
        }
    }
    *active = tabs
        .iter()
        .position(|tab| Some(&tab.path) == active_path.as_ref())
        .or_else(|| {
            tabs.iter()
                .position(|tab| Some(&tab.path) == clicked_path.as_ref())
        })
        .unwrap_or(0);
    if tabs.is_empty() {
        *active = 0;
    }
    true
}

fn conflict_bar(cx: &mut Context<CodeEditor>, path: String) -> impl IntoElement {
    let reload = path;
    h_flex()
        .w_full()
        .items_center()
        .gap_2()
        .px_2()
        .py_1()
        .border_b_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().secondary)
        .child(
            div().flex_1().min_w(px(0.)).child(
                Alert::warning("editor-conflict", "The file changed on disk.")
                    .banner()
                    .small(),
            ),
        )
        .child(
            Button::new("editor-reload")
                .label("Reload")
                .xsmall()
                .ghost()
                .on_click(cx.listener(move |editor, _, _, cx| {
                    editor.force.push(reload.clone());
                    cx.emit(EditorEvent::Reload {
                        path: reload.clone(),
                    });
                })),
        )
        .child(
            Button::new("editor-overwrite")
                .label("Overwrite")
                .xsmall()
                .danger()
                .on_click(cx.listener(|editor, _, _, cx| editor.save(true, cx))),
        )
}

fn status_bar(editor: &CodeEditor, cx: &App) -> impl IntoElement {
    let (path, line, column, language) = editor
        .tab()
        .map(|tab| {
            let (line, col) = tab
                .state
                .as_ref()
                .map(|state| {
                    let pos = state.read(cx).cursor_position();
                    (pos.line + 1, pos.character + 1)
                })
                .unwrap_or((1, 1));
            (tab.path.clone(), line, col, language_from_path(&tab.path))
        })
        .unwrap_or_else(|| (String::new(), 1, 1, "text"));
    let state_text = if editor.status.is_empty() {
        if editor.tab().is_some_and(|tab| tab.dirty) {
            "edited".to_string()
        } else {
            String::new()
        }
    } else {
        editor.status.clone()
    };

    StatusBar::new()
        .h(px(24.))
        .px_2()
        .border_t_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().background)
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .left(div().min_w(px(0.)).truncate().child(path))
        .right(
            h_flex()
                .gap_3()
                .child(format!("Ln {line}, Col {column}"))
                .child(language)
                .when(!state_text.is_empty(), |row| row.child(state_text)),
        )
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui_kit::TestAppContext;
    use gpui_kit::base::Root;
    use gpui_kit::{AppContext as _, Entity, px, size};

    use super::{
        CodeEditor, EditorEvent, FileTab, TabCut, close_tabs, language_from_path, tab_name,
    };

    #[gpui_kit::test]
    fn editor_tab_open_edit_save_and_conflict_flow(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::theme::apply_mancer_theme(cx);
        });

        let saved: Rc<RefCell<Vec<(String, String)>>> = Rc::new(RefCell::new(Vec::new()));
        let editor_holder: Rc<RefCell<Option<Entity<CodeEditor>>>> = Rc::new(RefCell::new(None));
        let editor_slot = editor_holder.clone();

        let (_, cx) = cx.add_window_view(move |window, cx| {
            let editor = cx.new(CodeEditor::new);
            *editor_slot.borrow_mut() = Some(editor.clone());
            Root::new(editor, window, cx)
        });
        cx.simulate_resize(size(px(900.), px(600.)));
        cx.run_until_parked();

        let Some(editor) = editor_holder.borrow_mut().take() else {
            panic!("editor was not initialized");
        };

        let _keep_sub = cx.update(|_, cx| {
            let saved_ref = saved.clone();
            cx.subscribe(&editor, move |_, event: &EditorEvent, _| {
                if let EditorEvent::Save { path, text, .. } = event {
                    saved_ref.borrow_mut().push((path.clone(), text.clone()));
                }
            })
        });

        // Open file and sync tabs via frame draw.
        cx.update(|window, cx| {
            editor.update(cx, |ed, cx| {
                ed.open_file("src/main.rs", "fn main() {}\n", "v1", cx);
                ed.sync_tabs(window, cx);
            });
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();

        cx.update(|_, cx| {
            let ed = editor.read(cx);
            assert_eq!(ed.tabs.len(), 1);
            assert!(!ed.tabs[0].dirty);
            assert_eq!(ed.tabs[0].current_text(cx), "fn main() {}\n");
        });

        // Edit EditorState via user input (`insert`) -> emits InputEvent::Change and marks tab dirty.
        cx.update(|window, cx| {
            let state = editor.read(cx).tabs[0].state.clone();
            let Some(state) = state else {
                panic!("EditorState was not created");
            };
            state.update(cx, |s, cx| {
                s.insert("// edited\n", window, cx);
            });
        });
        cx.run_until_parked();

        cx.update(|_, cx| {
            assert!(editor.read(cx).tabs[0].dirty);
        });

        // Save emits EditorEvent::Save with updated text.
        cx.update(|_, cx| {
            editor.update(cx, |ed, cx| ed.save(false, cx));
        });
        cx.run_until_parked();
        assert_eq!(
            saved.borrow().as_slice(),
            [(
                "src/main.rs".to_string(),
                "// edited\nfn main() {}\n".to_string()
            )]
        );

        // External update while dirty triggers conflict banner; forced reload clears it.
        cx.update(|window, cx| {
            editor.update(cx, |ed, cx| {
                ed.open_file("src/main.rs", "fn main() { /* disk */ }\n", "v2", cx);
            });
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(editor.read(cx).conflict.as_deref(), Some("src/main.rs"));
        });

        cx.update(|window, cx| {
            editor.update(cx, |ed, cx| {
                ed.force.push("src/main.rs".to_string());
                ed.open_file("src/main.rs", "fn main() { /* disk */ }\n", "v2", cx);
                ed.sync_tabs(window, cx);
            });
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert!(editor.read(cx).conflict.is_none());
            assert_eq!(
                editor.read(cx).tabs[0].current_text(cx),
                "fn main() { /* disk */ }\n"
            );
        });
    }

    #[test]
    fn close_left_keeps_the_clicked_file() {
        let mut tabs = vec![
            FileTab::open("a.rs", "a\n", "0"),
            FileTab::open("b.rs", "b\n", "0"),
            FileTab::open("c.rs", "c\n", "0"),
        ];
        let mut active = 0;
        assert!(close_tabs(&mut tabs, &mut active, 1, TabCut::Left));
        assert_eq!(
            tabs.iter().map(|tab| tab.path.as_str()).collect::<Vec<_>>(),
            ["b.rs", "c.rs"]
        );
        assert_eq!(active, 0);
        assert!(close_tabs(&mut tabs, &mut active, 0, TabCut::All));
        assert!(tabs.is_empty());
    }

    #[test]
    fn language_from_path_maps_supported_extensions() {
        assert_eq!(language_from_path("src/main.rs"), "rust");
        assert_eq!(language_from_path("app.tsx"), "typescript");
        assert_eq!(language_from_path("Cargo.toml"), "toml");
        assert_eq!(language_from_path("README.md"), "markdown");
        assert_eq!(language_from_path("notes.txt"), "text");
        assert_eq!(tab_name("crates/mancer-ui/src/main.rs"), "main.rs");
    }
}
