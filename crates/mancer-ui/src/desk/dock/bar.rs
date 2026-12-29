use super::*;

impl MancerWorkspace {
    pub(super) fn render_header_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (center_label, has_terminal_folder, surface_open, settings_on, choices, can_clear) = {
            let desk = self.desk.read(cx);
            let folder_name = desk.active_folder().and_then(|folder| {
                Path::new(folder)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(str::to_owned)
                    .or_else(|| Some(folder.to_string()))
            });
            let label = match folder_name {
                Some(name) if !desk.preview.is_empty() && desk.preview != "New thread" => {
                    format!("{name} — {}", desk.preview)
                }
                Some(name) => name,
                None if !desk.preview.is_empty() => desk.preview.clone(),
                None => "Mancer".to_string(),
            };
            (
                label,
                desk.terminal_folder().is_some(),
                desk.surface_open,
                desk.pane == Pane::Settings,
                desk.new_chat_choices(),
                desk.thread.target.is_some() && !desk.opening && !desk.is_current_busy(),
            )
        };
        let area = self.dock_area.read(cx);
        let left_open = area.is_dock_open(DockPlacement::Left);
        let bottom_open = has_terminal_folder && area.is_dock_open(DockPlacement::Bottom);

        let area_for_left = self.dock_area.clone();
        let desk_for_menu = self.desk.clone();
        let desk_for_term = self.desk.clone();
        let desk_for_surfaces = self.desk.clone();
        let desk_for_settings = self.desk.clone();

        h_flex()
            .id("mancer-header-bar")
            .w_full()
            .h(px(BAR_HEIGHT))
            .flex_shrink_0()
            .items_center()
            .gap_2()
            .px_2()
            .bg(cx.theme().title_bar)
            .border_b_1()
            .border_color(cx.theme().title_bar_border)
            .child(
                h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_1()
                    .child(
                        icon_button("header-toggle-left")
                            .icon(if left_open {
                                IconName::PanelLeft
                            } else {
                                IconName::PanelLeftOpen
                            })
                            .xsmall()
                            .ghost()
                            .selected(left_open)
                            .tooltip(if left_open {
                                "Hide Sidebar"
                            } else {
                                "Show Sidebar"
                            })
                            .on_click(move |_, window, cx| {
                                area_for_left.update(cx, |area, cx| {
                                    area.toggle_dock(DockPlacement::Left, window, cx);
                                });
                            }),
                    )
                    .child(
                        div()
                            .px_1()
                            .text_xs()
                            .font_medium()
                            .text_color(cx.theme().foreground)
                            .child("Mancer"),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .justify_center()
                    .px_2()
                    .child(
                        div()
                            .max_w(px(420.))
                            .truncate()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(center_label),
                    ),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_1()
                    .child(thread_actions(desk_for_menu, choices, can_clear))
                    .child(
                        icon_button("header-toggle-bottom")
                            .icon(if bottom_open {
                                IconName::PanelBottom
                            } else {
                                IconName::PanelBottomOpen
                            })
                            .xsmall()
                            .ghost()
                            .selected(bottom_open)
                            .disabled(!has_terminal_folder)
                            .tooltip("Toggle Terminal")
                            .on_click(move |_, window, cx| {
                                desk_for_term.update(cx, |desk, cx| {
                                    desk.toggle_terminal(&ToggleTerminal, window, cx);
                                });
                            }),
                    )
                    .child(
                        icon_button("open-surface")
                            .icon(if surface_open {
                                IconName::PanelRight
                            } else {
                                IconName::PanelRightOpen
                            })
                            .xsmall()
                            .ghost()
                            .selected(surface_open)
                            .tooltip("Panels")
                            .on_click(move |_, _, cx| {
                                desk_for_surfaces.update(cx, |desk, cx| {
                                    desk.surface_open = !desk.surface_open;
                                    cx.notify();
                                });
                            }),
                    )
                    .child(
                        icon_button("settings")
                            .icon(IconName::Settings)
                            .xsmall()
                            .ghost()
                            .selected(settings_on)
                            .tooltip(if settings_on {
                                "Close Settings"
                            } else {
                                "Settings"
                            })
                            .on_click(move |_, window, cx| {
                                desk_for_settings.update(cx, |desk, cx| {
                                    if settings_on {
                                        desk.pane = Pane::Chat;
                                        cx.emit(DeskEvent::CloseSettings);
                                    } else {
                                        desk.open_settings(window, cx);
                                    }
                                    cx.notify();
                                });
                            }),
                    ),
            )
    }

    pub(super) fn render_status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (target_label, folder_label) = {
            let desk = self.desk.read(cx);
            let target = desk
                .thread
                .target
                .as_ref()
                .map(target_short_label)
                .unwrap_or_else(|| "new".to_string());
            let folder = desk.active_folder().map(str::to_owned);
            (target, folder)
        };
        let workspace_for_reset = cx.entity();

        let mut bar = StatusBar::new()
            .bg(cx.theme().status_bar)
            .border_color(cx.theme().border)
            .text_xs()
            .left(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(target_label),
            );

        if let Some(folder) = folder_label {
            bar = bar.left(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .max_w(px(320.))
                    .truncate()
                    .child(folder),
            );
        }

        bar.right(
            button("status-reset-layout")
                .label("Reset Layout")
                .icon(IconName::LayoutDashboard)
                .xsmall()
                .ghost()
                .on_click(move |_, window, cx| {
                    workspace_for_reset.update(cx, |workspace, cx| {
                        workspace.reset_layout(window, cx);
                    });
                }),
        )
    }
}
