//! The pane for a page that the main page opened.

use super::devtool_surface::wayland_surface;
use super::mask::wayland_display;
use super::page::{Turn, page_canvas};
use super::*;

impl BrowserPanel {
    pub(super) fn apply_turn(&mut self, turn: Turn, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(snapshot) = turn.nav {
            self.apply_nav_snapshot(snapshot, window, cx);
        }
        if let Some(kind) = turn.focus
            && self.prompt.is_none()
        {
            self.focus_for(kind).focus(window, cx);
        }
        if turn.popup_closed {
            self.close_popup(window, cx);
        }
        if let Some(popup) = turn.popup {
            self.handles.popup_slot.borrow_mut().host = Some(popup);
            self.popup_title.clear();
            self.popup_focus.focus(window, cx);
            cx.notify();
        }
        if let Some(snapshot) = turn.popup_nav
            && self.popup_open()
        {
            self.popup_title = if snapshot.title.trim().is_empty() {
                snapshot.uri
            } else {
                snapshot.title
            };
            cx.notify();
        }
        for (kind, change) in turn.prompts {
            self.apply_prompt_change(kind, change, window, cx);
        }
        if turn.cursor_changed {
            cx.notify();
        }
    }

    pub(super) fn focus_for(&self, kind: PageKind) -> FocusHandle {
        match kind {
            PageKind::Main => self.page_focus.clone(),
            PageKind::Devtools => self.devtools_focus.clone(),
            PageKind::Popup => self.popup_focus.clone(),
        }
    }

    pub(super) fn popup_open(&self) -> bool {
        self.handles
            .popup_slot
            .try_borrow()
            .is_ok_and(|slot| slot.host.is_some())
    }

    /// Keep a hidden surface ready, because WebKit needs a popup view at once.
    pub(super) fn ensure_popup_surface(&mut self, window: &mut Window) {
        if self.popup_surface.is_some() || self.surface.is_none() {
            return;
        }
        let Ok(composition) = window.enable_window_composition() else {
            return;
        };
        self.popup_surface = self.attach_surface(
            &composition,
            self.handles.popup_slot.clone(),
            self.handles.blur_popup.clone(),
            PageKind::Popup,
        );
        let Some(surface) = self.popup_surface.as_ref() else {
            return;
        };
        if let Ok(platform) = surface.platform_surface() {
            let _ = platform.set_visible(false);
        }
        if let (Some(display), Some(surface)) = (wayland_display(window), wayland_surface(surface))
        {
            self.handles
                .popup_target
                .set(Some(PopupSurface { display, surface }));
        }
    }

    pub(super) fn close_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let popup = self.handles.popup_slot.borrow_mut().host.take();
        if popup.is_none() {
            return;
        }
        self.forget_prompt(PageKind::Popup);
        drop(popup);
        self.popup_title.clear();
        if let Some(host) = self.handles.slot.borrow().host.as_ref() {
            host.popup_closed();
            host.wake_signal().wake();
        }
        if let Some(surface) = self.popup_surface.as_ref()
            && let Ok(platform) = surface.platform_surface()
        {
            let _ = platform.set_visible(false);
        }
        self.page_focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn render_popup(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let surface = self.popup_surface.clone().filter(|_| self.popup_open())?;
        let title = if self.popup_title.is_empty() {
            "Popup".to_string()
        } else {
            self.popup_title.clone()
        };
        Some(
            div()
                .flex_1()
                .min_w(px(0.))
                .h_full()
                .flex()
                .flex_col()
                .border_l_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().background)
                .child(
                    h_flex()
                        .w_full()
                        .px_2()
                        .py_1()
                        .gap_1()
                        .items_center()
                        .justify_between()
                        .border_b_1()
                        .border_color(cx.theme().border)
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .truncate()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(title),
                        )
                        .child(
                            icon_button("browser-popup-close")
                                .icon(IconName::Close)
                                .xsmall()
                                .ghost()
                                .tooltip("Close Popup")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.close_popup(window, cx);
                                })),
                        ),
                )
                .child(
                    div()
                        .id("browser-popup")
                        .flex_1()
                        .min_h(px(0.))
                        .track_focus(&self.popup_focus)
                        .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, _| {
                            this.forward_key(&this.handles.popup_slot, &event.keystroke, true);
                        }))
                        .on_key_up(cx.listener(|this, event: &KeyUpEvent, _, _| {
                            this.forward_key(&this.handles.popup_slot, &event.keystroke, false);
                        }))
                        .child(page_canvas(&self.handles, PageKind::Popup, surface)),
                ),
        )
    }
}
