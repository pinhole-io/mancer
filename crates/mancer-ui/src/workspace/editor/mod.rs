//! Code editor backed by `gpui-kit` `Editor`, `Alert`, and `StatusBar`.
//!
//! Each open file is a tab in the center dock. This type keeps the buffer.

use crate::control::button;
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, Subscription, Window,
    actions, div, prelude::*, px,
};
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::{Editor, EditorState, InputEvent, TabSize};
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};

mod hover;
mod install;
mod jump;
mod language;
mod lint;
mod lsp;
mod path;
mod syntax;

pub(crate) use language::language_from_path;

actions!(mancer_editor, [SaveFile]);

pub(crate) enum EditorEvent {
    Save {
        path: String,
        text: String,
        version: Option<String>,
        /// Host folder the file was opened from. Empty means the active folder.
        folder: String,
    },
    Reload {
        path: String,
        /// Host folder the file was opened from. Empty means the active folder.
        folder: String,
    },
    /// Open the file that holds a definition.
    OpenDefinition { path: String, folder: String },
    /// The last file tab closed.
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
    linting: lint::Linting,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct EditorOptions {
    line_numbers: bool,
    soft_wrap: bool,
    folding: bool,
    tab_size: u8,
    auto_close: bool,
    smart_indent: bool,
    features: lsp::Features,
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
            features: lsp::Features {
                // Unit tests must not start the servers of the machine that runs them.
                servers: prefs.language_servers && !cfg!(test),
                completion: prefs.completion,
                actions: prefs.code_actions,
                hover: prefs.hover,
                definition: prefs.go_to_definition,
            },
        }
    }
}

struct FileTab {
    path: String,
    /// Host folder this buffer belongs to. A later thread must not inherit it.
    folder: String,
    version: String,
    dirty: bool,
    pending: Option<String>,
    pending_text: Option<String>,
    state: Option<Entity<EditorState>>,
    _sub: Option<Subscription>,
    lint: lint::FileLint,
}

impl FileTab {
    fn open(path: &str, text: &str, version: &str) -> Self {
        Self {
            path: path.to_string(),
            folder: String::new(),
            version: version.to_string(),
            dirty: false,
            pending: None,
            pending_text: Some(text.to_string()),
            state: None,
            _sub: None,
            lint: lint::FileLint::default(),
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
    /// Draw one open file. The center dock supplies the tab.
    pub(crate) fn view_for_path(
        &mut self,
        path: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.sync_tabs(window, cx);

        let save_path = path.to_string();
        let active_editor = self
            .tabs
            .iter()
            .find(|tab| tab.path == path)
            .and_then(|tab| tab.state.clone())
            .map(|state| {
                crate::clipboard::primary_input(
                    state.clone(),
                    Editor::new(&state)
                        .appearance(false)
                        .bordered(false)
                        .size_full(),
                )
                .size_full()
                .into_any_element()
            })
            .unwrap_or_else(|| {
                let label = if path.is_empty() {
                    "Pick a file to view."
                } else {
                    "Loading..."
                };
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(label)
                    .into_any_element()
            });

        let mut root = v_flex()
            .key_context("CodeEditor")
            .track_focus(&self.focus)
            .on_action(cx.listener(move |editor, _: &SaveFile, _, cx| {
                editor.save_path(&save_path, false, cx);
            }))
            .overflow_hidden()
            .bg(cx.theme().background)
            .size_full();

        if self.conflict.as_deref() == Some(path) {
            root = root.child(conflict_bar(cx, path.to_string()));
        }

        let hover = self.hover_card(path, window, cx);
        root.capture_key_down(cx.listener(|editor, _, _, cx| editor.hide_hover(cx)))
            .child(div().flex_1().min_h(px(0.)).w_full().child(active_editor))
            .child(status_bar(self, path, cx))
            .children(hover)
            .into_any_element()
    }
}

impl Render for CodeEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let path = self.tab().map(|tab| tab.path.clone()).unwrap_or_default();
        self.view_for_path(&path, window, cx)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TabCut {
    One,
}

fn tab_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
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
    let reload = path.clone();
    let overwrite_path = path;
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
            button("editor-reload")
                .label("Reload")
                .xsmall()
                .ghost()
                .on_click(cx.listener(move |editor, _, _, cx| {
                    editor.force.push(reload.clone());
                    let folder = editor.folder_of(&reload);
                    cx.emit(EditorEvent::Reload {
                        path: reload.clone(),
                        folder,
                    });
                })),
        )
        .child(
            button("editor-overwrite")
                .label("Overwrite")
                .xsmall()
                .danger()
                .on_click(cx.listener(move |editor, _, _, cx| {
                    editor.save_path(&overwrite_path, true, cx);
                })),
        )
}

fn status_bar(editor: &CodeEditor, path: &str, cx: &mut Context<CodeEditor>) -> impl IntoElement {
    let tab = editor.tabs.iter().find(|tab| tab.path == path);
    let lint = tab.map(|tab| lint::lint_status(editor, tab, cx));
    let dirty = tab.is_some_and(|tab| tab.dirty);
    let (path, line, column, language) = tab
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
        if dirty {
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
                .items_center()
                .children(lint)
                .child(format!("Ln {line}, Col {column}"))
                .child(language)
                .when(!state_text.is_empty(), |row| row.child(state_text)),
        )
}

#[cfg(test)]
mod tests;
