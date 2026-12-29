use super::types::MancerDragPreview;
use super::*;

pub(super) struct MancerTabGroupRenderer {
    pub(super) inner: Rc<dyn TabGroupRenderer>,
    pub(super) dock_skin: Rc<DockSkin>,
    pub(super) scroll_handle: ScrollHandle,
    pub(super) last_active_ix: Rc<Cell<Option<usize>>>,
}

impl MancerTabGroupRenderer {
    pub(super) fn panel_title(
        panel: &Arc<dyn BasePanelView>,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        match PanelHandle::of(panel) {
            Some(handle) => handle.title(window, cx),
            None => panel.panel_name(cx).into_any_element(),
        }
    }

    pub(super) fn render_title(
        &self,
        group: &TabGroupContext,
        ix: usize,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let panel = &group.panels()[ix];
        let handle = PanelHandle::of(panel);
        let title_style = handle.and_then(|handle| handle.title_style(cx));
        let drag = group
            .is_droppable()
            .then(|| group.drag_panel(ix, cx))
            .flatten();

        h_flex()
            .flex_row_dir(cx)
            .justify_between()
            .items_center()
            .h(px(36.))
            .min_h(px(36.))
            .max_h(px(36.))
            .px_3()
            .border_b_1()
            .border_color(cx.theme().border)
            .when_some(title_style, |this, style| {
                this.bg(style.background).text_color(style.foreground)
            })
            .child(
                div()
                    .id("tab")
                    .flex_1()
                    .min_w_16()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .child(Self::panel_title(panel, window, cx))
                    .when_some(drag, |this, drag| {
                        this.on_drag(drag, {
                            let panel = panel.clone();
                            move |drag, offset, _, cx| {
                                cx.stop_propagation();
                                drag.set_drag_offset(offset);
                                drag.set_preview_size(size(px(96.), px(30.)));
                                cx.new(|_| MancerDragPreview {
                                    panel: panel.clone(),
                                })
                            }
                        })
                    }),
            )
            .children(handle.and_then(|handle| handle.title_suffix(window, cx)))
            .when(group.is_panel_closable(panel.panel_id(cx), cx), |this| {
                let panel_id = panel.panel_id(cx);
                let group = group.clone();
                this.child(
                    icon_button(("close-title", ix))
                        .icon(IconName::Close)
                        .xsmall()
                        .ghost()
                        .tab_stop(false)
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            group.close(panel_id, window, cx);
                        }),
                )
            })
            .into_any_element()
    }

    pub(super) fn render_tabs(
        &self,
        group: &TabGroupContext,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let collapsed = group.is_collapsed();
        let droppable = group.is_droppable();
        let tabs_count = group.panels().len();
        let active_ix = group.active_ix();
        let displayed = group.active_panel().map(|panel| panel.panel_id(cx));
        let visible: Vec<usize> = group
            .panels()
            .iter()
            .enumerate()
            .filter(|(_, panel)| panel.visible(cx))
            .map(|(ix, _)| ix)
            .collect();
        let displayed_ix = displayed.and_then(|displayed| {
            group
                .panels()
                .iter()
                .position(|panel| panel.panel_id(cx) == displayed)
        });

        if self.last_active_ix.replace(Some(active_ix)) != Some(active_ix)
            && let Some(visible_ix) = visible.iter().position(|ix| *ix == active_ix)
        {
            self.scroll_handle.scroll_to_item(visible_ix);
        }

        let suffix = (!collapsed)
            .then(|| {
                group
                    .active_panel()
                    .and_then(PanelHandle::of)
                    .and_then(|handle| handle.title_suffix(window, cx))
            })
            .flatten();

        let header = cx.theme().tab_bar_segmented;
        let editor = cx.theme().background;
        let border = cx.theme().border;
        let active_fg = cx.theme().tab_active_foreground;
        let inactive_fg = cx.theme().tab_foreground;
        let hover_bg = cx.theme().list_hover;
        let scroll = self.scroll_handle.clone();

        let strip = h_flex()
            .id("editor-tab-bar")
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .items_stretch()
            .overflow_x_scroll()
            .track_scroll(&scroll)
            .children(visible.into_iter().map(|ix| {
                let panel = &group.panels()[ix];
                let handle = PanelHandle::of(panel);
                let drag = group
                    .is_droppable()
                    .then(|| group.drag_panel(ix, cx))
                    .flatten();
                let selected = !collapsed && Some(ix) == displayed_ix;
                let closable = !collapsed && group.is_panel_closable(panel.panel_id(cx), cx);
                let label = match handle.and_then(|handle| handle.tab_name(cx)) {
                    Some(tab_name) => tab_name.into_any_element(),
                    None => Self::panel_title(panel, window, cx),
                };
                let fg = if selected { active_fg } else { inactive_fg };

                h_flex()
                    .id(("editor-tab", ix))
                    .h(px(BAR_HEIGHT))
                    .flex_shrink_0()
                    .px_3()
                    .gap_1()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_sm()
                    .text_color(fg)
                    .border_r_1()
                    .border_color(border)
                    .when(selected, |this| this.bg(editor))
                    .when(!selected, |this| this.hover(|style| style.bg(hover_bg)))
                    .child(label)
                    .when(closable, |this| {
                        let group = group.clone();
                        let panel_id = panel.panel_id(cx);
                        this.child(
                            icon_button(("close-tab", ix))
                                .icon(IconName::Close)
                                .xsmall()
                                .ghost()
                                .tab_stop(false)
                                .on_click(move |_, window, cx| {
                                    cx.stop_propagation();
                                    group.close(panel_id, window, cx);
                                }),
                        )
                    })
                    .on_click({
                        let group = group.clone();
                        let last_active_ix = self.last_active_ix.clone();
                        move |_, window, cx| {
                            last_active_ix.set(Some(ix));
                            group.select_tab(ix, window, cx);
                        }
                    })
                    .when(!collapsed, |this| {
                        this.when_some(drag, |this, drag| {
                            this.on_drag(drag, {
                                let panel = panel.clone();
                                move |drag, offset, _, cx| {
                                    cx.stop_propagation();
                                    drag.set_drag_offset(offset);
                                    drag.set_preview_size(size(px(96.), px(30.)));
                                    cx.new(|_| MancerDragPreview {
                                        panel: panel.clone(),
                                    })
                                }
                            })
                        })
                        .when(droppable, |this| {
                            this.drag_over::<DragPanel>(|this, _, _, cx| {
                                this.rounded_s(px(0.), cx)
                                    .border_s(px(2.), cx)
                                    .border_e(px(0.), cx)
                                    .border_color(cx.theme().drag_border)
                            })
                            .on_drop({
                                let group = group.clone();
                                move |drag: &DragPanel, window, cx| {
                                    group.drop_panel(drag.clone(), Some(ix), true, window, cx);
                                }
                            })
                            .drag_over::<AnyDrag>(|this, _, _, cx| {
                                this.rounded_s(px(0.), cx)
                                    .border_s(px(2.), cx)
                                    .border_e(px(0.), cx)
                                    .border_color(cx.theme().drag_border)
                            })
                            .on_drop({
                                let group = group.clone();
                                move |item: &AnyDrag, window, cx| {
                                    group.drop_item(item.clone(), None, window, cx);
                                }
                            })
                        })
                    })
            }))
            .child(
                div()
                    .id("tab-bar-empty-space")
                    .h_full()
                    .flex_grow_1()
                    .min_w_16()
                    .when(droppable, |this| {
                        this.drag_over::<DragPanel>(|this, _, _, cx| {
                            this.bg(cx.theme().drop_target)
                        })
                        .on_drop({
                            let group = group.clone();
                            move |drag: &DragPanel, window, cx| {
                                let ix = (drag.source() == group.node()).then(|| tabs_count - 1);
                                group.drop_panel(drag.clone(), ix, false, window, cx);
                            }
                        })
                        .drag_over::<AnyDrag>(|this, _, _, cx| this.bg(cx.theme().drop_target))
                        .on_drop({
                            let group = group.clone();
                            move |item: &AnyDrag, window, cx| {
                                group.drop_item(item.clone(), None, window, cx);
                            }
                        })
                    }),
            );

        let show_end = suffix.is_some();

        h_flex()
            .relative()
            .w_full()
            .h(px(BAR_HEIGHT))
            .min_h(px(BAR_HEIGHT))
            .flex_shrink_0()
            .items_stretch()
            .bg(header)
            .child(strip)
            .when(show_end, |this| {
                this.child(
                    h_flex()
                        .items_center()
                        .h_full()
                        .flex_shrink_0()
                        .px_2()
                        .gap_1()
                        .children(suffix),
                )
            })
            .child(
                div()
                    .id("editor-tab-border")
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .w_full()
                    .h(px(1.))
                    .bg(border),
            )
            .into_any_element()
    }
}

impl TabGroupRenderer for MancerTabGroupRenderer {
    fn frame(
        &self,
        group: &TabGroupContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Stateful<gpui_kit::Div> {
        self.inner.frame(group, window, cx)
    }

    fn content_frame(
        &self,
        group: &TabGroupContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Stateful<gpui_kit::Div> {
        self.inner.content_frame(group, window, cx)
    }

    fn render_tab_bar(
        &self,
        group: &TabGroupContext,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let visible: Vec<usize> = group
            .panels()
            .iter()
            .enumerate()
            .filter(|(_, panel)| panel.visible(cx))
            .map(|(ix, _)| ix)
            .collect();

        match visible.as_slice() {
            [] => Empty.into_any_element(),
            [ix] if self.dock_skin.panel_style() == PanelStyle::Auto => {
                let panel = &group.panels()[*ix];
                if PanelHandle::of(panel).is_some_and(|handle| !handle.title_bar(cx)) {
                    return Empty.into_any_element();
                }
                self.render_title(group, *ix, window, cx)
            }
            _ => self.render_tabs(group, window, cx),
        }
    }

    fn render_active_panel(
        &self,
        panel: AnyView,
        group: &TabGroupContext,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        self.inner.render_active_panel(panel, group, window, cx)
    }

    fn render_drop_indicator(
        &self,
        indicator: DropIndicator,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        self.inner.render_drop_indicator(indicator, window, cx)
    }

    fn render_empty(
        &self,
        group: &TabGroupContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        self.inner.render_empty(group, window, cx)
    }
}
