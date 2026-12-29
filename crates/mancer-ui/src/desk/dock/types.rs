use super::tab_group::MancerTabGroupRenderer;
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SurfaceRow {
    Code,
    Terminal,
    Git,
    Diff,
    Browser,
}

pub(super) struct PanelSlot {
    pub(super) want: bool,
    pub(super) name: &'static str,
    pub(super) placement: DockPlacement,
    pub(super) size: Pixels,
}

pub(super) struct MancerDockRenderer {
    pub(super) inner: Rc<DockSkin>,
}

impl DockAreaRenderer for MancerDockRenderer {
    fn closed_dock_extent(&self, placement: DockPlacement) -> Pixels {
        self.inner.closed_dock_extent(placement)
    }

    fn frame(&self, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        self.inner.frame(window, cx)
    }

    fn center_frame(&self, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        self.inner.center_frame(window, cx)
    }

    fn render_split_handle(
        &self,
        handle: &ResizeHandleContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        self.inner.render_split_handle(handle, window, cx)
    }

    fn split_frame(
        &self,
        node: NodeId,
        axis: Axis,
        window: &mut Window,
        cx: &mut App,
    ) -> Stateful<Div> {
        self.inner.split_frame(node, axis, window, cx)
    }

    fn render_dock(
        &self,
        dock: &DockContext,
        content: AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        self.inner.render_dock(dock, content, window, cx)
    }

    fn build_placeholder(
        &self,
        state: &PanelState,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Arc<dyn BasePanelView>> {
        self.inner.build_placeholder(state, window, cx)
    }

    fn tab_group_renderer(&self) -> Rc<dyn TabGroupRenderer> {
        Rc::new(MancerTabGroupRenderer {
            inner: self.inner.tab_group_renderer(),
            dock_skin: self.inner.clone(),
            scroll_handle: ScrollHandle::default(),
            last_active_ix: Rc::new(Cell::new(None)),
        })
    }
}

pub(super) struct MancerDragPreview {
    pub(super) panel: Arc<dyn BasePanelView>,
}

impl Render for MancerDragPreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title: AnyElement = match PanelHandle::of(&self.panel) {
            Some(handle) => handle.title(window, cx),
            None => self.panel.panel_name(cx).into_any_element(),
        };
        div()
            .id("mancer-drag-panel")
            .cursor_grab()
            .py_1()
            .px_3()
            .w_24()
            .overflow_hidden()
            .whitespace_nowrap()
            .border_1()
            .border_color(cx.theme().border)
            .rounded(cx.theme().radius)
            .text_color(cx.theme().tab_foreground)
            .bg(cx.theme().tab_active)
            .opacity(0.75)
            .child(title)
    }
}

pub(in super::super) struct SettingsPanel {
    pub(super) desk: Entity<Desk>,
    pub(super) focus_handle: FocusHandle,
    pub(super) _subscription: Subscription,
}

impl SettingsPanel {
    pub(in super::super) const NAME: &'static str = "mancer-settings";

    pub(in super::super) fn new(desk: Entity<Desk>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&desk, |_, _, cx| cx.notify());
        Self {
            desk,
            focus_handle: cx.focus_handle(),
            _subscription: subscription,
        }
    }
}

impl Focusable for SettingsPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EventEmitter<PanelEvent> for SettingsPanel {}

impl BasePanel for SettingsPanel {
    fn panel_name(&self) -> &'static str {
        Self::NAME
    }

    fn closable(&self, _: &App) -> bool {
        true
    }

    fn zoomable(&self, _: &App) -> bool {
        false
    }

    fn on_removed(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.desk.update(cx, |desk, cx| {
            if desk.pane == Pane::Settings {
                desk.pane = Pane::Chat;
                cx.notify();
            }
        });
    }
}

impl Panel for SettingsPanel {
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some("Settings".into())
    }

    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        "Settings"
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }

    fn zoom_control(&self, _: &App) -> Option<PanelControl> {
        None
    }
}

impl Render for SettingsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.desk.update(cx, |desk, cx| {
            desk.sync_ui_states(window, cx);
            if desk.guide.is_none() {
                desk.guide = Some(crate::guide::GuideShowcase::new(window, cx));
            }
            div()
                .size_full()
                .flex()
                .flex_col()
                .bg(cx.theme().background)
                .child(settings::view(
                    desk,
                    cx,
                    settings::SettingsState {
                        section: desk.section,
                    },
                ))
                .into_any_element()
        })
    }
}
