use super::panel::{browser_panel_entity, find_panel_by_name};
use super::*;

pub(super) fn open_or_focus_plan(
    area: &mut DockArea,
    desk: &Entity<Desk>,
    window: &mut Window,
    cx: &mut Context<DockArea>,
) {
    if let Some(id) = find_panel_by_name(area, PlanPanel::NAME, cx) {
        area.select_panel(id, window, cx);
        return;
    }
    let panel = cx.new(|cx| PlanPanel::new(desk.clone(), cx));
    area.add_panel_view(panel_handle(panel), DockPlacement::Center, None, window, cx);
}

pub(super) fn open_or_focus_browser(
    area: &mut DockArea,
    desk: &Entity<Desk>,
    window: &mut Window,
    cx: &mut Context<DockArea>,
) {
    if let Some(id) = find_panel_by_name(area, BrowserPanel::NAME, cx) {
        area.select_panel(id, window, cx);
        return;
    }
    let panel = cx.new(|cx| BrowserPanel::new(desk.clone(), window, cx));
    area.add_panel_view(panel_handle(panel), DockPlacement::Center, None, window, cx);
}

pub(super) fn open_browser_at(
    area: &mut DockArea,
    desk: &Entity<Desk>,
    url: &str,
    window: &mut Window,
    cx: &mut Context<DockArea>,
) {
    open_or_focus_browser(area, desk, window, cx);
    let Some(panel) = browser_panel_entity(area, cx) else {
        return;
    };
    panel.update(cx, |panel, cx| panel.navigate(url, window, cx));
}

pub(super) fn plan_text_view(
    desk: &mut Desk,
    target: Option<&mancer_protocol::TurnSource>,
    body: &str,
    cx: &mut Context<Desk>,
) -> Option<Entity<TextViewState>> {
    let target = target?;
    if body.is_empty() {
        return None;
    }
    let refresh = desk
        .plan_view
        .as_ref()
        .is_none_or(|(source, cached, _)| source != target || cached != body);
    if refresh {
        let rendered = super::super::transcript::prepare_markdown_links(body);
        let entity = cx.new(|cx| TextViewState::markdown(&rendered, cx));
        desk.plan_view = Some((target.clone(), body.to_string(), entity.clone()));
        return Some(entity);
    }
    desk.plan_view.as_ref().map(|(_, _, entity)| entity.clone())
}

pub(super) fn plan_pane(
    cx: &mut Context<Desk>,
    plan: &ThreadPlan,
    document: Option<Entity<TextViewState>>,
    combo: Entity<gpui_kit::component::combobox::ComboboxState<SearchableVec<ChoiceItem>>>,
    model_label: String,
    busy: bool,
    has_thread: bool,
) -> AnyElement {
    let can_build = has_thread && !busy && (!plan.body.is_empty() || !plan.steps.is_empty());
    let body = if let Some(document) = document {
        let desk = cx.entity();
        div()
            .id("plan-doc")
            .size_full()
            .bg(cx.theme().background)
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .p_4()
            .gap_4()
            .child(
                div().w_full().min_w(px(0.)).child(
                    TextView::new(&document)
                        .selectable(true)
                        .link(|link, _| super::super::transcript::safe_text_view_link(link))
                        .on_link_click(move |url, event, _, cx| {
                            if let Some(target) =
                                super::super::transcript::lightbox_target(url.as_ref())
                            {
                                desk.update(cx, |desk, cx| {
                                    desk.open_image_lightbox(target, cx);
                                });
                            } else if let Some(clean) =
                                crate::session::safe_browser_url(url.as_ref())
                            {
                                let position = event.position();
                                desk.update(cx, |desk, cx| {
                                    desk.offer_link_choice(clean, position, cx);
                                });
                            }
                        }),
                ),
            )
            .child(plan_rows(&plan.steps, cx, false))
            .into_any_element()
    } else {
        plan_rows(&plan.steps, cx, true)
    };
    div()
        .size_full()
        .flex()
        .flex_col()
        .bg(cx.theme().background)
        .child(plan_footer(cx, combo, model_label, can_build))
        .child(
            div().flex_1().min_h(px(0.)).overflow_hidden().child(
                center_row(
                    thread_column()
                        .h_full()
                        .debug_selector(|| "plan-column".to_string())
                        .child(body),
                )
                .h_full(),
            ),
        )
        .into_any_element()
}

pub(super) fn plan_footer(
    cx: &mut Context<Desk>,
    combo: Entity<gpui_kit::component::combobox::ComboboxState<SearchableVec<ChoiceItem>>>,
    model_label: String,
    can_build: bool,
) -> AnyElement {
    let fallback: SharedString = if model_label.is_empty() {
        "model".into()
    } else {
        model_label.into()
    };
    h_flex()
        .id("plan-build-bar")
        .w_full()
        .flex_shrink_0()
        .justify_end()
        .items_center()
        .gap_2()
        .px_3()
        .py_2()
        .border_b_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().background)
        .child(
            Combobox::new(&combo)
                .small()
                .appearance(false)
                .p_0()
                .border_0()
                .h_auto()
                .menu_width(px(MODEL_MENU_WIDTH))
                .search_placeholder("Search models...")
                .footer({
                    let desk = cx.entity();
                    move |_, cx| manage_models_link("manage-plan-models", desk.clone(), cx)
                })
                .render_trigger(move |trigger, _, cx| {
                    let label = trigger
                        .selection()
                        .first()
                        .map(|(_, item)| item.label.clone())
                        .unwrap_or_else(|| fallback.clone());
                    chip_trigger(
                        "build-model-chip",
                        label,
                        trigger.is_open(),
                        MODEL_CHIP_LABEL_MAX,
                        cx,
                    )
                }),
        )
        .child(
            button("plan-build")
                .label("Build")
                .xsmall()
                .primary()
                .disabled(!can_build)
                .on_click(cx.listener(|desk, _, _, cx| {
                    desk.build_plan(cx);
                })),
        )
        .into_any_element()
}

pub(super) fn plan_rows(steps: &[mancer_protocol::PlanStep], cx: &App, fill: bool) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    if steps.is_empty() {
        if !fill {
            return div().into_any_element();
        }
        return div()
            .size_full()
            .bg(cx.theme().background)
            .p_4()
            .text_sm()
            .text_color(muted)
            .child("No plan.")
            .into_any_element();
    }
    let foreground = cx.theme().foreground;
    let active = cx.theme().info;
    let heading = if steps.len() == 1 {
        "1 To-do".to_string()
    } else {
        format!("{} To-dos", steps.len())
    };
    let mut column = div().id("plan-todos").flex().flex_col().gap_3();
    if fill {
        column = column
            .size_full()
            .bg(cx.theme().background)
            .overflow_y_scroll()
            .p_4();
    }
    column = column.child(div().text_sm().text_color(muted).child(heading));
    for (index, step) in steps.iter().enumerate() {
        let (icon, mark, text) = match step.status.as_str() {
            "completed" => (AssetIcon::SquareCheck, muted, muted),
            "in_progress" => (AssetIcon::SquareDot, active, foreground),
            _ => (AssetIcon::Square, foreground, foreground),
        };
        column = column.child(
            h_flex()
                .w_full()
                .items_start()
                .gap_2()
                .line_height(gpui_kit::relative(1.))
                .child(
                    div()
                        .flex_none()
                        .debug_selector(move || format!("plan-todo-check-{index}"))
                        .child(Icon::from(icon).small().text_color(mark)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .text_sm()
                        .text_color(text)
                        .debug_selector(move || format!("plan-todo-label-{index}"))
                        .child(step.content.clone()),
                ),
        );
    }
    column.into_any_element()
}
