use super::*;

impl MancerWorkspace {
    /// The setup modal sits beside the desk, so desk actions do not see its focus.
    pub(super) fn setup_layer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let show = {
            let desk = self.desk.read(cx);
            desk.setup_open || (!crate::prefs::current().setup_done && !desk.setup_checked)
        };
        if !show {
            return None;
        }
        let focus = self.desk.read(cx).setup_focus.clone();
        window.defer(cx, move |window, cx| {
            if !focus.contains_focused(window, cx) {
                focus.focus(window, cx);
            }
        });
        Some(self.desk.update(cx, |desk, cx| {
            super::super::setup::layer(desk, cx).into_any_element()
        }))
    }

    /// Full-window image preview over the workspace. Click backdrop or press Escape to close.
    pub(super) fn lightbox_layer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (url, focus) = {
            let desk = self.desk.read(cx);
            let url = desk.lightbox_image.clone()?;
            (url, desk.lightbox_focus.clone())
        };
        window.defer(cx, move |window, cx| {
            if !focus.contains_focused(window, cx) {
                focus.focus(window, cx);
            }
        });
        let source = lightbox_image_source(&url);
        let browser_url = crate::session::safe_browser_url(&url);
        let desk_close_bg = self.desk.clone();
        let desk_close_key = self.desk.clone();
        let desk_close_btn = self.desk.clone();

        let mut toolbar = h_flex()
            .absolute()
            .top_4()
            .right_4()
            .items_center()
            .gap_2()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

        if let Some(open_url) = browser_url {
            toolbar = toolbar.child(
                button("lightbox-open")
                    .label("Open")
                    .small()
                    .secondary()
                    .on_click(move |_, _, cx| {
                        cx.open_url(&open_url);
                    }),
            );
        }

        toolbar = toolbar.child(
            icon_button("lightbox-close")
                .icon(IconName::Close)
                .secondary()
                .tooltip("Close (Esc)")
                .on_click(move |_, _, cx| {
                    desk_close_btn.update(cx, |desk, cx| {
                        desk.close_image_lightbox(cx);
                    });
                }),
        );

        Some(
            div()
                .id("image-lightbox")
                .track_focus(&self.desk.read(cx).lightbox_focus)
                .absolute()
                .inset_0()
                .size_full()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .p_8()
                .bg(gpui_kit::black().opacity(0.88))
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    cx.stop_propagation();
                    desk_close_bg.update(cx, |desk, cx| {
                        desk.close_image_lightbox(cx);
                    });
                })
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
                .on_key_down(move |event, _, cx| {
                    cx.stop_propagation();
                    if event.keystroke.key == "escape" {
                        desk_close_key.update(cx, |desk, cx| {
                            desk.close_image_lightbox(cx);
                        });
                    }
                })
                .child(
                    gpui_kit::img(source)
                        .id("image-lightbox-img")
                        .w(gpui_kit::relative(0.92))
                        .h(gpui_kit::relative(0.88))
                        .object_fit(gpui_kit::ObjectFit::Contain),
                )
                .child(toolbar)
                .into_any_element(),
        )
    }

    /// Choice card after a link click. Preview opens the built-in browser.
    pub(super) fn link_choice_layer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (url, position, focus) = {
            let desk = self.desk.read(cx);
            let choice = desk.link_choice.clone()?;
            (choice.url, choice.position, desk.link_choice_focus.clone())
        };
        window.defer(cx, move |window, cx| {
            if !focus.contains_focused(window, cx) {
                focus.focus(window, cx);
            }
        });
        let desk_close_bg = self.desk.clone();
        let desk_close_key = self.desk.clone();
        let desk_preview = self.desk.clone();
        let desk_browser = self.desk.clone();
        let shown = clip_link_label(&url);

        Some(
            div()
                .id("link-choice")
                .track_focus(&self.desk.read(cx).link_choice_focus)
                .absolute()
                .inset_0()
                .size_full()
                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    cx.stop_propagation();
                    desk_close_bg.update(cx, |desk, cx| {
                        desk.close_link_choice(cx);
                    });
                })
                .on_key_down(move |event, _, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        desk_close_key.update(cx, |desk, cx| {
                            desk.close_link_choice(cx);
                        });
                    }
                })
                .child(
                    anchored()
                        .position(position + point(px(8.), px(8.)))
                        .snap_to_window()
                        .child(
                            div()
                                .id("link-choice-card")
                                .debug_selector(|| "link-choice-card".to_string())
                                .occlude()
                                .w(px(280.))
                                .p_3()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .rounded(cx.theme().radius_lg)
                                .border_1()
                                .border_color(cx.theme().border)
                                .bg(cx.theme().background)
                                .shadow_lg()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .child(
                                    div()
                                        .text_sm()
                                        .text_color(cx.theme().foreground)
                                        .child("Open this link?"),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .overflow_hidden()
                                        .child(shown),
                                )
                                .child(
                                    div()
                                        .debug_selector(|| "link-choice-preview".to_string())
                                        .child(
                                            button("link-choice-preview-btn")
                                                .label("Open in preview")
                                                .small()
                                                .w_full()
                                                .on_click(move |_, _, cx| {
                                                    desk_preview.update(cx, |desk, cx| {
                                                        desk.open_link_in_preview(cx);
                                                    });
                                                }),
                                        ),
                                )
                                .child(
                                    div()
                                        .debug_selector(|| "link-choice-browser".to_string())
                                        .child(
                                            button("link-choice-browser-btn")
                                                .label("Open in default browser")
                                                .small()
                                                .secondary()
                                                .w_full()
                                                .on_click(move |_, _, cx| {
                                                    desk_browser.update(cx, |desk, cx| {
                                                        desk.open_link_in_default_browser(cx);
                                                    });
                                                }),
                                        ),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }
}

pub(super) fn clip_link_label(url: &str) -> String {
    const MAX: usize = 48;
    if url.chars().count() <= MAX {
        return url.to_string();
    }
    let mut out: String = url.chars().take(MAX.saturating_sub(1)).collect();
    out.push('…');
    out
}

pub(super) fn lightbox_image_source(url: &str) -> gpui_kit::ImageSource {
    if let Some(decoded) = decode_data_image_url(url) {
        return gpui_kit::ImageSource::Image(decoded);
    }
    gpui_kit::ImageSource::from(gpui_kit::SharedUri::from(url.to_string()))
}

pub(super) fn decode_data_image_url(url: &str) -> Option<Arc<gpui_kit::Image>> {
    use base64::Engine as _;

    let rest = url
        .strip_prefix("data:")
        .or_else(|| url.strip_prefix("DATA:"))?;
    let (meta, payload) = rest.split_once(',')?;
    let (mime, is_base64) = match meta.strip_suffix(";base64") {
        Some(mime) => (mime, true),
        None => (meta, false),
    };
    let format = gpui_kit::ImageFormat::from_mime_type(mime)?;
    let bytes = if is_base64 {
        base64::engine::general_purpose::STANDARD
            .decode(payload)
            .ok()?
    } else {
        return None;
    };
    Some(Arc::new(gpui_kit::Image::from_bytes(format, bytes)))
}
