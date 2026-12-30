//! Keep editor diagnostics current with syntax checks and language servers.

use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gpui::{Div, Task};
use gpui_kit::component::Rope;
use gpui_kit::component::highlighter::{Diagnostic, DiagnosticSeverity};

use super::language::checks_syntax;
use super::lsp::{
    Features, Jump, Published, ServerEvent, ServerKey, ServerState, SharedServers, Target, attach,
};
use super::syntax::syntax_errors;
use super::*;

const DEBOUNCE: Duration = Duration::from_millis(300);

/// Diagnostics state for one open file.
#[derive(Default)]
pub(super) struct FileLint {
    pending: Option<Task<()>>,
    errors: usize,
    warnings: usize,
    /// The server and features the providers were attached for.
    attached: Option<(lsp::Attachment, Features)>,
}

/// Language servers shared by the open files.
#[derive(Default)]
pub(super) struct Linting {
    servers: SharedServers,
    listeners: HashMap<ServerKey, Task<()>>,
    features: Features,
    pub(super) jump: Option<Jump>,
    pub(super) installs: super::install::Installs,
    pub(super) hover: Option<super::hover::HoverCard>,
}

impl CodeEditor {
    /// Recheck `path` after a short pause.
    pub(super) fn schedule_lint(&mut self, path: &str, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.path == path) else {
            return;
        };
        let language = language_from_path(path);
        self.linting
            .servers
            .borrow_mut()
            .discover(&tab.folder, language);
        tab.lint.errors = 0;
        tab.lint.warnings = 0;
        let path = path.to_string();
        let background = cx.background_executor().clone();
        tab.lint.pending = Some(cx.spawn(async move |editor, cx| {
            background.timer(DEBOUNCE).await;
            let Ok(Some(text)) = editor.update(cx, |editor, cx| editor.sync_server(&path, cx))
            else {
                return;
            };
            let checked = text.clone();
            let found = background
                .spawn(async move { syntax_errors(language, &checked) })
                .await;
            let _ = editor.update(cx, |editor, cx| {
                editor.show_diagnostics(&path, &text, found, cx);
            });
        }));
    }

    /// Send the file to its language server. Returns the text when a syntax check is due.
    fn sync_server(&mut self, path: &str, cx: &mut Context<Self>) -> Option<Rope> {
        let tab = self.tabs.iter().find(|tab| tab.path == path)?;
        let text = tab.state.as_ref()?.read(cx).text().clone();
        let folder = tab.folder.clone();
        let language = language_from_path(path);
        let started =
            self.linting
                .servers
                .borrow_mut()
                .sync(&folder, path, language, text.to_string());
        if let Some(started) = started {
            let key = started.key;
            let mut events = started.events;
            let listener_key = key.clone();
            let listener = cx.spawn(async move |editor, cx| {
                while let Some(event) = events.recv().await {
                    let alive = editor.update(cx, |editor, cx| {
                        editor.on_server_event(&listener_key, event, cx);
                    });
                    if alive.is_err() {
                        return;
                    }
                }
            });
            self.linting.listeners.insert(key, listener);
        }
        self.attach_providers(path, cx);
        cx.notify();
        match self.linting.servers.borrow().state(&folder, language) {
            ServerState::Running(_) | ServerState::Starting(_) => None,
            _ if checks_syntax(path) => Some(text),
            _ => None,
        }
    }

    fn on_server_event(&mut self, key: &ServerKey, event: ServerEvent, cx: &mut Context<Self>) {
        match event {
            ServerEvent::Ready(capabilities) => {
                self.linting.servers.borrow_mut().ready(key, capabilities);
                self.attach_all(cx);
            }
            ServerEvent::Diagnostics(published) => self.on_published(key, &published, cx),
            ServerEvent::Stopped => {
                self.linting.listeners.remove(key);
                let stopped = self.linting.servers.borrow_mut().stopped(key);
                for path in stopped {
                    self.attach_providers(&path, cx);
                    self.schedule_lint(&path, cx);
                }
            }
        }
        cx.notify();
    }

    fn on_published(&mut self, key: &ServerKey, published: &Published, cx: &mut Context<Self>) {
        let mut servers = self.linting.servers.borrow_mut();
        let Some((path, seen)) = servers.target(key, published) else {
            return;
        };
        let path = path.to_string();
        let text = Rope::from(seen);
        servers.remember(key, published);
        drop(servers);
        let found = published.to_editor(&text, key.program);
        self.show_diagnostics(&path, &text, found, cx);
    }

    /// Replace the diagnostics of `path` when its buffer still holds `text`.
    fn show_diagnostics(
        &mut self,
        path: &str,
        text: &Rope,
        found: Vec<Diagnostic>,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.path == path) else {
            return;
        };
        let Some(state) = tab.state.clone() else {
            return;
        };
        if state.read(cx).text() != text {
            return;
        }
        let count = |severity| found.iter().filter(|d| d.severity == severity).count();
        tab.lint.errors = count(DiagnosticSeverity::Error);
        tab.lint.warnings = count(DiagnosticSeverity::Warning);
        state.update(cx, |state, cx| {
            if let Some(set) = state.diagnostics_mut() {
                set.reset(text);
                set.extend(found);
            }
            cx.notify();
        });
        cx.notify();
    }

    pub(super) fn lint_saved(&self, path: &str) {
        self.linting.servers.borrow().saved(path);
    }

    pub(super) fn lint_closed(&mut self, path: &str) {
        self.drop_jump(path);
        self.linting.hover.take_if(|card| card.path == path);
        let mut servers = self.linting.servers.borrow_mut();
        servers.close(path);
        self.linting.listeners.retain(|key, _| servers.is_live(key));
    }

    /// Start or stop servers and update the providers of every open file.
    pub(super) fn apply_features(&mut self, features: Features, cx: &mut Context<Self>) {
        let before = std::mem::replace(&mut self.linting.features, features);
        if before == features {
            return;
        }
        if before.servers != features.servers {
            let mut servers = self.linting.servers.borrow_mut();
            servers.set_enabled(features.servers);
            self.linting.listeners.retain(|key, _| servers.is_live(key));
            drop(servers);
            let paths: Vec<String> = self.tabs.iter().map(|tab| tab.path.clone()).collect();
            for path in paths {
                self.recheck(&path, cx);
            }
        }
        self.attach_all(cx);
    }

    /// Look for servers again after an install and recheck every open file.
    pub(super) fn server_installed(&mut self, cx: &mut Context<Self>) {
        self.linting.servers.borrow_mut().rediscover();
        let paths: Vec<String> = self.tabs.iter().map(|tab| tab.path.clone()).collect();
        for path in paths {
            self.recheck(&path, cx);
        }
    }

    pub(super) fn install_offer(&self, tab: &FileTab) -> Option<&'static lsp::Release> {
        self.linting
            .servers
            .borrow()
            .offer(&tab.folder, language_from_path(&tab.path))
    }

    fn recheck(&mut self, path: &str, cx: &mut Context<Self>) {
        if let Some(state) = self.state_of(path) {
            state.update(cx, |state, cx| {
                if let Some(set) = state.diagnostics_mut() {
                    set.clear();
                }
                cx.notify();
            });
        }
        self.schedule_lint(path, cx);
    }

    pub(super) fn state_of(&self, path: &str) -> Option<Entity<EditorState>> {
        self.tabs
            .iter()
            .find(|tab| tab.path == path)
            .and_then(|tab| tab.state.clone())
    }

    fn attach_all(&mut self, cx: &mut Context<Self>) {
        let paths: Vec<String> = self.tabs.iter().map(|tab| tab.path.clone()).collect();
        for path in paths {
            self.attach_providers(&path, cx);
        }
    }

    fn attach_providers(&mut self, path: &str, cx: &mut Context<Self>) {
        let features = self.linting.features;
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.path == path) else {
            return;
        };
        let Some(state) = tab.state.clone() else {
            return;
        };
        let wanted = lsp::Attachment::of(&self.linting.servers, path, features)
            .map(|attachment| (attachment, features));
        if tab.lint.attached == wanted {
            return;
        }
        tab.lint.attached = wanted;
        self.linting.hover.take_if(|card| card.path == path);
        let editor = cx.weak_entity();
        let navigate = Rc::new(move |target: Target, _: &mut Window, cx: &mut App| {
            let _ = editor.update(cx, |editor, cx| editor.navigate(target, cx));
        });
        let show_hover = self.hover_sink(path, cx);
        let servers = &self.linting.servers;
        state.update(cx, |state, cx| {
            state.dismiss_lsp_overlays(cx);
            attach(
                state.lsp_mut(),
                servers,
                path,
                features,
                navigate,
                show_hover,
            );
        });
    }

    fn retry_server(&mut self, path: &str, cx: &mut Context<Self>) {
        let folder = self.folder_of(path);
        let language = language_from_path(path);
        self.linting.servers.borrow_mut().retry(&folder, language);
        let paths: Vec<String> = self
            .tabs
            .iter()
            .filter(|tab| tab.folder == folder)
            .map(|tab| tab.path.clone())
            .collect();
        for path in paths {
            self.recheck(&path, cx);
        }
        cx.notify();
    }
}

/// Diagnostic counts and the language server control for the status bar.
pub(super) fn lint_status(editor: &CodeEditor, tab: &FileTab, cx: &mut Context<CodeEditor>) -> Div {
    let mut row = h_flex().gap_2().items_center();
    if tab.lint.errors > 0 {
        row = row.child(
            div()
                .text_color(cx.theme().danger)
                .child(plural(tab.lint.errors, "error")),
        );
    }
    if tab.lint.warnings > 0 {
        row = row.child(
            div()
                .text_color(cx.theme().warning)
                .child(plural(tab.lint.warnings, "warning")),
        );
    }
    row = row.children(super::install::install_status(editor, tab, cx));
    let state = editor
        .linting
        .servers
        .borrow()
        .state(&tab.folder, language_from_path(&tab.path));
    match state {
        ServerState::Unavailable | ServerState::Off => row,
        ServerState::Starting(program) => row.child(format!("{program} starting")),
        ServerState::Running(program) => row.child(program),
        ServerState::Failed(program) => {
            let path = tab.path.clone();
            row.child(
                button("editor-lint")
                    .label(format!("{program} stopped"))
                    .tooltip(format!("Start {program} again"))
                    .xsmall()
                    .ghost()
                    .on_click(cx.listener(move |editor, _, _, cx| {
                        editor.retry_server(&path, cx);
                    })),
            )
        }
    }
}

fn plural(count: usize, noun: &str) -> String {
    if count == 1 {
        format!("1 {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::cell::RefCell;

    use super::*;
    use gpui_kit::TestAppContext;
    use gpui_kit::base::Root;

    pub(in crate::workspace::editor) fn editor(
        cx: &mut TestAppContext,
    ) -> (Entity<CodeEditor>, &mut gpui_kit::VisualTestContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::theme::apply_mancer_theme(cx);
        });
        let holder = Rc::new(RefCell::new(None));
        let slot = holder.clone();
        let (_, cx) = cx.add_window_view(move |window, cx| {
            let editor = cx.new(CodeEditor::new);
            *slot.borrow_mut() = Some(editor.clone());
            Root::new(editor, window, cx)
        });
        let editor = holder.borrow_mut().take().unwrap();
        (editor, cx)
    }

    pub(in crate::workspace::editor) fn open(
        editor: &Entity<CodeEditor>,
        path: &str,
        folder: &str,
        cx: &mut gpui_kit::VisualTestContext,
    ) {
        cx.update(|window, cx| {
            editor.update(cx, |editor, cx| {
                editor.open_file(path, "fn main( {\n", "v1", cx);
                editor.set_folder(path, folder);
                editor.sync_tabs(window, cx);
            });
        });
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn turning_servers_off_returns_to_the_syntax_check(cx: &mut TestAppContext) {
        let root = std::env::temp_dir().join(format!("mancer-features-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let folder = root.to_str().unwrap().to_string();
        let (editor, cx) = editor(cx);
        cx.update(|_, cx| lsp::tests::install_fake(&editor.read(cx).linting.servers, &root));
        open(&editor, "a.rs", &folder, cx);
        let state = |cx: &mut gpui_kit::VisualTestContext| {
            cx.update(|_, cx| {
                editor
                    .read(cx)
                    .linting
                    .servers
                    .borrow()
                    .state(&folder, "rust")
            })
        };
        assert_eq!(state(cx), ServerState::Off);
        let on = Features {
            servers: true,
            hover: true,
            ..Features::default()
        };
        cx.update(|window, cx| {
            editor.update(cx, |editor, cx| {
                let options = EditorOptions {
                    features: on,
                    ..EditorOptions::current()
                };
                editor.apply_options(options, window, cx);
                editor.sync_server("a.rs", cx);
                let servers = editor.linting.servers.clone();
                assert_eq!(
                    servers.borrow().state(&folder, "rust"),
                    ServerState::Starting("fake")
                );
                assert_eq!(editor.linting.listeners.len(), 1);
                editor.apply_options(EditorOptions::current(), window, cx);
                assert!(editor.linting.listeners.is_empty());
            });
        });
        assert_eq!(state(cx), ServerState::Off);
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        cx.update(|_, cx| assert!(editor.read(cx).tabs[0].lint.errors > 0));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
