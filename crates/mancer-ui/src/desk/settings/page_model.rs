use super::appearance_voice::{ASK_CHOICES, ChoiceSpec, rule_mode_label};
use super::editor_rule::rule_editor;
use super::row::choice_row;
use super::*;

pub(super) fn permissions_page(desk: &Desk, cx: &mut Context<Desk>) -> impl gpui::IntoElement {
    let entity = cx.entity();
    let current = SharedString::from(desk.ask_mode.as_str());
    let options = ASK_CHOICES
        .iter()
        .map(|(value, label)| (SharedString::from(*value), SharedString::from(*label)))
        .collect();
    let body = div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child("Choose when a tool opens a permission card. A shell command asks only for Everything. A human lock still asks. A deny rule still blocks the tool."),
        )
        .child(choice_row(
            cx,
            ChoiceSpec {
                title: "When to ask",
                sentence: "File changes cover write, patch, and delete. Network covers fetch.",
                id: "settings-ask-mode",
                options,
                current,
                scrollable: false,
            },
            move |value, _, cx| {
                let Some(mode) = AskMode::parse(value.as_ref()) else {
                    return;
                };
                entity.update(cx, |desk, cx| {
                    desk.ask_mode = mode;
                    desk.link.permissions_set(mode);
                    cx.notify();
                });
            },
        ));
    scroll_page(cx, "Permissions", false, |_, _| {}, body)
}

pub(super) fn rules_page(desk: &Desk, cx: &mut Context<Desk>) -> impl gpui::IntoElement {
    let entity = cx.entity();
    let pane = &desk.rule_pane;
    let mut body = div().flex().flex_col().gap_1().child(
        div()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child("A rule joins the prompt for every Harn agent."),
    );
    if !pane.error.is_empty() {
        body = body.child(Alert::error("settings-rules-error", pane.error.clone()));
    }
    if !pane.loaded {
        body = body.child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child("The rule list is loading."),
        );
    } else if pane.rules.is_empty() && !pane.open {
        body = body.child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child("No rules yet."),
        );
    }
    for (index, rule) in pane.rules.iter().enumerate() {
        let selected = pane.open && pane.origin == rule.id && pane.editable == rule.editable;
        let label = format!("{}  {}", rule.id, rule_mode_label(rule.mode));
        let shown = if rule.editable {
            label
        } else {
            format!("{label}  project")
        };
        let picked = rule.clone();
        let row_desk = entity.clone();
        body = body.child(
            div()
                .id(SharedString::from(format!("settings-rule-{index}")))
                .w_full()
                .px_2()
                .py_0p5()
                .rounded(cx.theme().radius)
                .text_sm()
                .cursor_pointer()
                .when(selected, |row| row.bg(cx.theme().list_active))
                .when(!selected, |row| {
                    row.hover(|row| row.bg(cx.theme().list_hover))
                })
                .on_click(move |_, window, cx| {
                    let picked = picked.clone();
                    row_desk.update(cx, |desk, cx| {
                        desk.open_rule(&picked, window, cx);
                        cx.notify();
                    });
                })
                .child(shown),
        );
    }
    body = body.child(
        div().child(
            button("settings-add-rule")
                .label("Add rule")
                .icon(IconName::Plus)
                .small()
                .ghost()
                .on_click(cx.listener(|desk, _, window, cx| {
                    desk.add_rule(window, cx);
                    cx.notify();
                })),
        ),
    );
    if pane.open {
        body = body.child(rule_editor(desk, cx));
    }
    scroll_page(cx, "Rules", false, |_, _| {}, body)
}

pub(super) fn models_page(desk: &Desk, cx: &mut Context<Desk>) -> impl gpui::IntoElement {
    let entity = cx.entity();
    let reset_desk = entity.clone();
    let query = desk.model_query.read(cx).value().to_string();
    let allow = prefs::current().picker_models;
    let rows = super::super::pane::model_settings_rows(&desk.bot_builder.models, &[], &allow);
    let shown = super::super::pane::menu_hits(&rows, &query);
    let query_state = desk.model_query.clone();
    let mut body = div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child("Checked models stay in the Mancer picker. An agent keeps its own list. An empty list shows every Mancer model."),
        )
        .child(crate::clipboard::primary_input(
            query_state.clone(),
            Input::new(&query_state).small(),
        ));
    if rows.is_empty() {
        body = body.child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child("The model catalog is loading."),
        );
    } else if shown.is_empty() {
        body = body.child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child("No models match the search."),
        );
    } else {
        for id in shown {
            let checked = allow.iter().any(|model| model == &id);
            let toggle_id = id.clone();
            let desk_for_check = entity.clone();
            body = body.child(
                Checkbox::new(SharedString::from(format!("settings-model-{id}")))
                    .checked(checked)
                    .label(SharedString::from(id))
                    .cursor_pointer()
                    .on_click(move |_, _, cx| {
                        desk_for_check.update(cx, |desk, cx| {
                            toggle_picker_model(desk, &toggle_id);
                            cx.notify();
                        });
                    }),
            );
        }
    }
    let show_reset = !allow.is_empty();
    scroll_page(
        cx,
        "Models",
        show_reset,
        move |_, cx| {
            reset_desk.update(cx, |desk, cx| {
                prefs::update(|prefs| prefs.picker_models.clear());
                desk.pickers_dirty = true;
                desk.bot_builder.pickers_dirty = true;
                cx.notify();
            });
        },
        body,
    )
}

pub(super) fn toggle_picker_model(desk: &mut Desk, id: &str) {
    prefs::update(|prefs| {
        if let Some(index) = prefs.picker_models.iter().position(|model| model == id) {
            prefs.picker_models.remove(index);
        } else {
            prefs.picker_models.push(id.to_string());
        }
    });
    desk.pickers_dirty = true;
    desk.bot_builder.pickers_dirty = true;
}

pub(super) fn scroll_page<R, E>(
    cx: &mut Context<Desk>,
    title: &'static str,
    show_reset: bool,
    reset: R,
    body: E,
) -> impl gpui::IntoElement
where
    R: Fn(&gpui::ClickEvent, &mut gpui::App) + 'static,
    E: gpui::IntoElement,
{
    div()
        .id(SharedString::from(format!("settings-page-{title}")))
        .flex_1()
        .min_w(px(0.))
        .min_h(px(0.))
        .h_full()
        .overflow_y_scroll()
        .p_4()
        .flex()
        .flex_col()
        .gap_1()
        .child(page_head(cx, title, show_reset, reset))
        .child(body)
}

pub(super) fn page_head<R>(
    cx: &mut Context<Desk>,
    title: &'static str,
    show_reset: bool,
    reset: R,
) -> impl gpui::IntoElement + use<R>
where
    R: Fn(&gpui::ClickEvent, &mut gpui::App) + 'static,
{
    div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .pb_2()
        .child(
            div()
                .text_sm()
                .font_semibold()
                .text_color(cx.theme().foreground)
                .child(title),
        )
        .when(show_reset, |row| {
            row.child(
                icon_button(SharedString::from(format!("settings-reset-{title}")))
                    .icon(IconName::Undo2)
                    .xsmall()
                    .ghost()
                    .tooltip("Reset")
                    .on_click(cx.listener(move |_, event, _, cx| reset(event, cx))),
            )
        })
}

pub(super) fn style_page(
    cx: &mut Context<Desk>,
    guide: Option<&crate::guide::GuideShowcase>,
) -> impl gpui::IntoElement + use<> {
    let content = match guide {
        Some(showcase) => crate::guide::view(cx, showcase).into_any_element(),
        None => div().into_any_element(),
    };
    div()
        .flex_1()
        .min_w(px(0.))
        .min_h(px(0.))
        .h_full()
        .flex()
        .flex_col()
        .child(content)
}
