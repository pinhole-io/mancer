use super::*;

impl Panel for TerminalPanel {
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some("Terminal".into())
    }

    fn title(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let status = self.header_status(cx);
        h_flex()
            .w_full()
            .h_5()
            .min_w(px(0.))
            .items_center()
            .gap_2()
            .child(
                h_flex()
                    .flex_shrink_0()
                    .h_5()
                    .items_center()
                    .child("Terminal"),
            )
            .when_some(status, |this, (label, _)| {
                this.child(
                    h_flex()
                        .flex_1()
                        .h_5()
                        .min_w(px(0.))
                        .items_center()
                        .overflow_hidden()
                        .child(
                            div()
                                .min_w(px(0.))
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .text_color(cx.theme().muted_foreground)
                                .child(label),
                        ),
                )
            })
    }

    fn title_suffix(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (live, dot) = {
            let (_, live) = self.header_status(cx)?;
            let dot = if live {
                cx.theme().green
            } else {
                cx.theme().muted_foreground
            };
            (live, dot)
        };
        Some(
            h_flex()
                .flex_shrink_0()
                .items_center()
                .gap_1()
                .ml_2()
                .child(
                    h_flex()
                        .h_5()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .flex_shrink_0()
                                .size(px(6.))
                                .rounded_full_style(cx)
                                .bg(dot),
                        )
                        .child(
                            div()
                                .text_color(cx.theme().muted_foreground)
                                .child(if live { "live" } else { "idle" }),
                        ),
                )
                .child(
                    icon_button("term-restart")
                        .icon(IconName::RotateCw)
                        .xsmall()
                        .ghost()
                        .tooltip("Restart")
                        .on_click(cx.listener(|panel, _, _, cx| {
                            panel.desk.update(cx, |desk, cx| {
                                desk.terminal
                                    .update(cx, |terminal, cx| terminal.restart(cx));
                            });
                        })),
                )
                .child(
                    icon_button("term-close")
                        .icon(IconName::Close)
                        .xsmall()
                        .ghost()
                        .tooltip("Close")
                        .on_click(cx.listener(|panel, _, _, cx| {
                            panel.desk.update(cx, |desk, cx| {
                                desk.terminal
                                    .update(cx, |terminal, cx| terminal.close_session(cx));
                            });
                        })),
                ),
        )
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }

    fn zoom_control(&self, _: &App) -> Option<PanelControl> {
        None
    }
}

impl Render for TerminalPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (has_folder, terminal) = {
            let desk = self.desk.read(cx);
            (desk.terminal_folder().is_some(), desk.terminal.clone())
        };
        if !has_folder {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("Terminal requires a host folder.")
                .into_any_element();
        }
        div().size_full().child(terminal).into_any_element()
    }
}

impl Panel for GitPanel {
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some("Git".into())
    }

    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        "Source Control"
    }

    fn title_suffix(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        Some(
            icon_button("git-pane-close")
                .icon(IconName::Close)
                .xsmall()
                .ghost()
                .tooltip("Close")
                .on_click(cx.listener(|panel, _, _, cx| {
                    panel.desk.update(cx, |desk, cx| desk.close_git(cx));
                })),
        )
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }

    fn zoom_control(&self, _: &App) -> Option<PanelControl> {
        None
    }
}

impl Render for GitPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.desk
            .update(cx, |desk, cx| desk.render_git_panel(window, cx))
    }
}
