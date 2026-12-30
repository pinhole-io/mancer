use super::history::render_history_drawer;
use super::page::{page_canvas, start_page_driver};
use super::*;

impl Render for BrowserPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.handles.blur_page.take() {
            self.page_focus.focus(window, cx);
        }
        if self.handles.blur_devtools.take() {
            self.devtools_focus.focus(window, cx);
        }
        if self.handles.blur_popup.take() {
            self.popup_focus.focus(window, cx);
        }
        self.ensure_surface(window);
        self.ensure_popup_surface(window);
        if self.devtools_open {
            self.ensure_devtools_surface(window);
        }
        if let Ok(mut panel) = self.handles.panel.try_borrow_mut() {
            *panel = Some(cx.entity());
        }
        let message = self
            .rejected
            .clone()
            .or_else(|| self.composition_error.clone())
            .or_else(|| self.handles.notice.borrow().clone());
        let devtools_message = self.handles.devtools_notice.borrow().clone();
        let page = self
            .surface
            .clone()
            .map(|surface| page_canvas(&self.handles, PageKind::Main, surface));
        let devtools_page = if self.devtools_open {
            self.devtools_surface
                .clone()
                .map(|surface| page_canvas(&self.handles, PageKind::Devtools, surface))
        } else {
            None
        };

        let history_drawer = if self.history_open {
            Some(render_history_drawer(&self.history, &self.current_url, cx))
        } else {
            None
        };

        let devtools_pane = if self.devtools_open {
            Some(
                div()
                    .w_full()
                    .h(px(280.))
                    .min_h(px(140.))
                    .flex()
                    .flex_col()
                    .border_t_1()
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
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("DevTools"),
                            )
                            .child(
                                h_flex()
                                    .gap_1()
                                    .items_center()
                                    .child(
                                        button("browser-devtools-targets")
                                            .label("Targets")
                                            .xsmall()
                                            .ghost()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.open_devtools_targets(cx);
                                            })),
                                    )
                                    .child(
                                        icon_button("browser-devtools-close")
                                            .icon(IconName::Close)
                                            .xsmall()
                                            .ghost()
                                            .tooltip("Close DevTools")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.close_devtools(window, cx);
                                            })),
                                    ),
                            ),
                    )
                    .children(devtools_message.map(|text| {
                        div()
                            .px_2()
                            .py_1()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(text)
                    }))
                    .child(
                        div()
                            .id("browser-devtools")
                            .flex_1()
                            .min_h(px(0.))
                            .track_focus(&self.devtools_focus)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    this.devtools_focus.focus(window, cx);
                                }),
                            )
                            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, _| {
                                this.forward_key(
                                    &this.handles.devtools_slot,
                                    &event.keystroke,
                                    true,
                                );
                            }))
                            .on_key_up(cx.listener(|this, event: &KeyUpEvent, _, _| {
                                this.forward_key(
                                    &this.handles.devtools_slot,
                                    &event.keystroke,
                                    false,
                                );
                            }))
                            .children(devtools_page),
                    ),
            )
        } else {
            None
        };

        let popup_pane = self.render_popup(cx);
        let prompt = self.render_prompt(window, cx);

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(cx.theme().background)
            .child(
                h_flex()
                    .w_full()
                    .gap_1()
                    .p_1()
                    .items_center()
                    .child(
                        icon_button("browser-back")
                            .icon(IconName::ArrowLeft)
                            .xsmall()
                            .ghost()
                            .disabled(!self.can_go_back)
                            .tooltip("Back")
                            .on_click(cx.listener(|this, _, _, cx| this.go_back(cx))),
                    )
                    .child(
                        icon_button("browser-forward")
                            .icon(IconName::ArrowRight)
                            .xsmall()
                            .ghost()
                            .disabled(!self.can_go_forward)
                            .tooltip("Forward")
                            .on_click(cx.listener(|this, _, _, cx| this.go_forward(cx))),
                    )
                    .child(
                        icon_button("browser-reload")
                            .icon(IconName::RotateCw)
                            .xsmall()
                            .ghost()
                            .tooltip("Reload")
                            .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                    )
                    .child(
                        crate::clipboard::primary_input(
                            self.address.clone(),
                            Input::new(&self.address).small().w_full(),
                        )
                        .flex_1()
                        .min_w(px(0.)),
                    )
                    .child(
                        icon_button("browser-history")
                            .icon(Icon::from(AssetIcon::Clock))
                            .xsmall()
                            .ghost()
                            .selected(self.history_open)
                            .tooltip("History")
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_history(cx))),
                    )
                    .child(
                        icon_button("browser-devtools")
                            .icon(IconName::Inspector)
                            .xsmall()
                            .ghost()
                            .selected(self.devtools_open)
                            .tooltip("DevTools")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_devtools(window, cx);
                            })),
                    ),
            )
            .children(message.map(|text| {
                div()
                    .px_2()
                    .pb_1()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(text)
            }))
            .children(history_drawer)
            .child(
                h_flex()
                    .flex_1()
                    .min_h(px(0.))
                    .w_full()
                    .items_stretch()
                    .child(
                        div()
                            .id("browser-page")
                            .flex_1()
                            .min_w(px(0.))
                            .h_full()
                            .track_focus(&self.page_focus)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    this.page_focus.focus(window, cx);
                                }),
                            )
                            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                                if !event.keystroke.modifiers.control
                                    && !event.keystroke.modifiers.alt
                                    && !event.keystroke.modifiers.platform
                                    && event.keystroke.key == "f5"
                                {
                                    this.reload(cx);
                                    return;
                                }
                                this.forward_key(&this.handles.slot, &event.keystroke, true);
                            }))
                            .on_key_up(cx.listener(|this, event: &KeyUpEvent, _, _| {
                                this.forward_key(&this.handles.slot, &event.keystroke, false);
                            }))
                            .children(page),
                    )
                    .children(popup_pane),
            )
            .children(devtools_pane)
            .children(prompt)
    }
}

impl BrowserPanel {
    pub(super) fn set_page_shown(&mut self, shown: bool, window: &mut Window, cx: &App) {
        if !shown {
            self.prompt = None;
            self.handles.armed.set(false);
            if let Ok(mut driver) = self.handles.driver.try_borrow_mut() {
                *driver = None;
            }
        }
        if let Ok(mut page) = self.handles.slot.try_borrow_mut()
            && let Some(host) = page.host.as_mut()
        {
            host.set_shown(shown);
        }
        if let Ok(mut devtools) = self.handles.devtools_slot.try_borrow_mut()
            && let Some(host) = devtools.host.as_mut()
        {
            host.set_shown(shown && self.devtools_open);
        }
        let popup_open = self.popup_open();
        if let Ok(mut popup) = self.handles.popup_slot.try_borrow_mut()
            && let Some(host) = popup.host.as_mut()
        {
            host.set_shown(shown);
        }
        if let Some(surface) = self.popup_surface.as_ref()
            && let Ok(platform) = surface.platform_surface()
        {
            let _ = platform.set_visible(shown && popup_open);
        }
        if let Some(surface) = self.surface.as_ref()
            && let Ok(platform) = surface.platform_surface()
        {
            let _ = platform.set_visible(shown);
        }
        if let Some(surface) = self.devtools_surface.as_ref()
            && let Ok(platform) = surface.platform_surface()
        {
            let _ = platform.set_visible(shown && self.devtools_open);
        }
        let has_host = self.handles.slot.borrow().host.is_some()
            || (self.devtools_open && self.handles.devtools_slot.borrow().host.is_some());
        if shown && !self.handles.armed.get() && has_host {
            self.handles.armed.set(true);
            start_page_driver(self.handles.clone(), window, cx);
        }
    }
}
