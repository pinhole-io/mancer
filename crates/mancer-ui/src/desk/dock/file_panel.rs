use super::*;

/// One file, shown as a tab in the center next to the thread and settings.
pub(in super::super) struct FilePanel {
    pub(super) desk: Entity<Desk>,
    pub(super) path: String,
    pub(super) folder: String,
    pub(super) read_sent: bool,
    pub(super) focus_handle: FocusHandle,
    pub(super) _subscriptions: Vec<Subscription>,
}

impl FilePanel {
    pub(in super::super) const NAME: &'static str = "mancer-file";

    pub(in super::super) fn new(
        desk: Entity<Desk>,
        path: String,
        folder: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor = desk.read(cx).editor.clone();
        let subscriptions = vec![
            cx.observe(&desk, |_, _, cx| cx.notify()),
            cx.observe(&editor, |_, _, cx| cx.notify()),
        ];
        Self {
            desk,
            path,
            folder,
            read_sent: false,
            focus_handle: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }

    pub(in super::super) fn path(&self) -> &str {
        &self.path
    }

    pub(super) fn ensure_loaded(&mut self, cx: &mut Context<Self>) {
        let path = self.path.clone();
        if path.is_empty() {
            return;
        }
        let known = self.desk.read(cx).editor.read(cx).contains(&path);
        if known {
            return;
        }
        let folder = if self.folder.is_empty() {
            self.desk.read(cx).active_folder().unwrap_or("").to_string()
        } else {
            self.folder.clone()
        };
        if folder.is_empty() || self.read_sent {
            return;
        }
        self.read_sent = true;
        self.desk.update(cx, |desk, _| {
            desk.link.fs_read(folder, path);
        });
    }
}

impl Focusable for FilePanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EventEmitter<PanelEvent> for FilePanel {}

impl BasePanel for FilePanel {
    fn panel_name(&self) -> &'static str {
        Self::NAME
    }

    fn closable(&self, _: &App) -> bool {
        true
    }

    fn zoomable(&self, _: &App) -> bool {
        false
    }

    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(Self::NAME);
        state.info = PanelInfo::panel(serde_json::json!({
            "path": self.path,
            "folder": self.folder,
        }));
        state
    }

    fn set_active(&mut self, active: bool, _: &mut Window, cx: &mut Context<Self>) {
        if !active {
            return;
        }
        self.ensure_loaded(cx);
        let path = self.path.clone();
        self.desk.update(cx, |desk, cx| {
            desk.editor
                .update(cx, |editor, cx| editor.focus_path(&path, cx));
        });
    }

    fn on_removed(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let path = self.path.clone();
        self.desk.update(cx, |desk, cx| {
            desk.editor
                .update(cx, |editor, cx| editor.close_path(&path, cx));
        });
    }
}

impl Panel for FilePanel {
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        let name = self.path.rsplit('/').next().unwrap_or(self.path.as_str());
        if name.is_empty() {
            Some("File".into())
        } else {
            Some(name.to_string().into())
        }
    }

    fn title(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.path.is_empty() {
            return "File".to_string();
        }
        self.desk.read(cx).editor.read(cx).tab_title(&self.path)
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }

    fn zoom_control(&self, _: &App) -> Option<PanelControl> {
        None
    }
}

impl Render for FilePanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let path = self.path.clone();
        let editor = self.desk.read(cx).editor.clone();
        editor.update(cx, |editor, cx| editor.view_for_path(&path, window, cx))
    }
}
