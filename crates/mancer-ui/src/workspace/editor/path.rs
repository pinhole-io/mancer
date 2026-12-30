use super::*;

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
            linting: lint::Linting::default(),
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

    pub(crate) fn contains(&self, path: &str) -> bool {
        self.tabs.iter().any(|tab| tab.path == path)
    }

    pub(crate) fn tab_title(&self, path: &str) -> String {
        let name = tab_name(path);
        if self.tabs.iter().any(|tab| tab.path == path && tab.dirty) {
            format!("{name} *")
        } else {
            name.to_string()
        }
    }

    /// Remember the host folder a buffer was read from.
    pub(crate) fn set_folder(&mut self, path: &str, folder: &str) {
        if folder.is_empty() {
            return;
        }
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.path == path) {
            tab.folder = folder.to_string();
        }
    }

    pub(crate) fn folder_of(&self, path: &str) -> String {
        self.tabs
            .iter()
            .find(|tab| tab.path == path)
            .map(|tab| tab.folder.clone())
            .unwrap_or_default()
    }

    pub(crate) fn focus_path(&mut self, path: &str, cx: &mut Context<Self>) {
        let Some(index) = self.tabs.iter().position(|tab| tab.path == path) else {
            return;
        };
        if self.active != index {
            self.active = index;
            self.conflict = None;
        }
        self.wants_focus = true;
        cx.notify();
    }

    pub(crate) fn close_path(&mut self, path: &str, cx: &mut Context<Self>) {
        let Some(index) = self.tabs.iter().position(|tab| tab.path == path) else {
            return;
        };
        self.close_index(index, TabCut::One, cx);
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
        self.lint_saved(path);
        cx.notify();
    }

    pub(crate) fn note_failed(&mut self, path: &str, message: &str, cx: &mut Context<Self>) {
        self.drop_jump(path);
        if self.tabs.iter().any(|tab| tab.path == path) {
            self.status = message.to_string();
            if message == "the file changed" {
                self.conflict = Some(path.to_string());
            }
            cx.notify();
        }
    }

    pub(super) fn tab(&self) -> Option<&FileTab> {
        self.tabs.get(self.active)
    }

    pub(super) fn sync_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let options = EditorOptions::current();
        let mut refreshed = Vec::new();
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
                        editor.hide_hover(cx);
                        editor.schedule_lint(&path_for_sub, cx);
                        cx.notify();
                    }
                });
                self.tabs[index].state = Some(state);
                self.tabs[index]._sub = Some(sub);
                refreshed.extend(self.tabs.get(index).map(|tab| tab.path.clone()));
            } else if let Some(pending_text) = self.tabs[index].pending_text.take()
                && let Some(state) = self.tabs[index].state.clone()
            {
                state.update(cx, |s, cx| s.set_value(&pending_text, window, cx));
                self.tabs[index].dirty = false;
                self.tabs[index].pending = None;
                refreshed.extend(self.tabs.get(index).map(|tab| tab.path.clone()));
            }
        }
        for path in refreshed {
            self.schedule_lint(&path, cx);
        }

        if self.wants_focus {
            if let Some(tab) = self.tabs.get(self.active)
                && let Some(state) = &tab.state
            {
                state.read(cx).focus_handle(cx).focus(window, cx);
            }
            self.wants_focus = false;
        }
        self.finish_jump(window, cx);
        if self.applied != Some(options) {
            self.applied = Some(options);
            self.apply_options(options, window, cx);
        }
    }

    pub(super) fn apply_options(
        &mut self,
        options: EditorOptions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
        self.apply_features(options.features, cx);
    }

    pub(super) fn save_path(&mut self, path: &str, overwrite: bool, cx: &mut Context<Self>) {
        let Some(index) = self.tabs.iter().position(|tab| tab.path == path) else {
            return;
        };
        self.active = index;
        let text = self.tabs[index].current_text(cx);
        let path = self.tabs[index].path.clone();
        let folder = self.tabs[index].folder.clone();
        let version = (!overwrite).then(|| self.tabs[index].version.clone());
        self.tabs[index].pending = Some(text.clone());
        self.status = "saving".to_string();
        cx.emit(EditorEvent::Save {
            path,
            text,
            version,
            folder,
        });
        cx.notify();
    }

    pub(super) fn close_index(&mut self, index: usize, cut: TabCut, cx: &mut Context<Self>) {
        let closed = self.tabs.get(index).map(|tab| tab.path.clone());
        if !close_tabs(&mut self.tabs, &mut self.active, index, cut) {
            return;
        }
        if let Some(path) = closed {
            self.lint_closed(&path);
        }
        self.conflict = None;
        self.status.clear();
        if self.tabs.is_empty() {
            cx.emit(EditorEvent::PaneClosed);
        }
        cx.notify();
    }
}
