use super::appearance_voice::{rule_mode_button, rule_mode_label};
use super::page_model::scroll_page;
use super::row::{switch_row, tab_size_row};
use super::setting_field::field_slot;
use super::*;

pub(super) fn editor(cx: &mut Context<Desk>) -> impl gpui::IntoElement {
    let desk = cx.entity();
    let reset_desk = desk.clone();
    let prefs = prefs::current();
    let size = prefs.tab_size;
    let body = div()
        .flex()
        .flex_col()
        .child(editor_switch(
            cx,
            "Line numbers",
            "Show a number on each line.",
            "settings-line-numbers",
            prefs.line_numbers,
            |prefs, on| prefs.line_numbers = on,
            desk.clone(),
        ))
        .child(editor_switch(
            cx,
            "Soft wrap",
            "Wrap a long line onto the next row.",
            "settings-soft-wrap",
            prefs.soft_wrap,
            |prefs, on| prefs.soft_wrap = on,
            desk.clone(),
        ))
        .child(editor_switch(
            cx,
            "Folding",
            "Show a control that folds a block.",
            "settings-folding",
            prefs.folding,
            |prefs, on| prefs.folding = on,
            desk.clone(),
        ))
        .child(tab_size_row(cx, size, desk.clone()))
        .child(editor_switch(
            cx,
            "Auto close",
            "Close a bracket or a quote as you type it.",
            "settings-auto-close",
            prefs.auto_close,
            |prefs, on| prefs.auto_close = on,
            desk.clone(),
        ))
        .child(editor_switch(
            cx,
            "Smart indent",
            "Indent a new line from the line above.",
            "settings-smart-indent",
            prefs.smart_indent,
            |prefs, on| prefs.smart_indent = on,
            desk,
        ));
    scroll_page(
        cx,
        "Editor",
        editor_dirty(),
        move |_, cx| {
            prefs::update(|prefs| {
                prefs.line_numbers = true;
                prefs.soft_wrap = true;
                prefs.folding = true;
                prefs.auto_close = true;
                prefs.smart_indent = true;
                prefs.tab_size = 2;
            });
            apply_window(cx, &reset_desk);
        },
        body,
    )
}

pub(super) fn rule_editor(desk: &Desk, cx: &mut Context<Desk>) -> impl gpui::IntoElement {
    let pane = &desk.rule_pane;
    let mut column = div()
        .id("settings-rule-editor")
        .debug_selector(|| "settings-rule-editor".to_string())
        .w_full()
        .flex()
        .flex_col()
        .gap_2()
        .pt_1();
    if pane.editable {
        let id_state = pane.id.clone();
        let body_state = pane.body.clone();
        let mut top = div()
            .w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(
                field_slot(id_state.clone())
                    .id("settings-rule-name")
                    .debug_selector(|| "settings-rule-name".to_string())
                    .w(px(180.))
                    .flex_none(),
            )
            .child(rule_mode_button(cx, pane.mode));
        if pane.mode == RuleApply::Choice || pane.mode == RuleApply::Paths {
            let extra_state = pane.extra.clone();
            top = top.child(
                crate::clipboard::primary_input(
                    extra_state.clone(),
                    Input::new(&extra_state).small(),
                )
                .id("settings-rule-extra")
                .debug_selector(|| "settings-rule-extra".to_string())
                .flex_1()
                .min_w(px(160.)),
            );
        }
        column = column.child(top).child(
            crate::clipboard::primary_input(body_state.clone(), Textarea::new(&body_state).small())
                .w_full(),
        );
        let mut actions = div().flex().items_center().gap_2().child(
            button("settings-save-rule")
                .label("Save")
                .small()
                .primary()
                .on_click(cx.listener(|desk, _, _, cx| {
                    desk.save_rule(cx);
                    cx.notify();
                })),
        );
        if !pane.origin.is_empty() {
            actions = actions.child(
                button("settings-remove-rule")
                    .label("Remove")
                    .small()
                    .outline()
                    .on_click(cx.listener(|desk, _, _, cx| {
                        desk.remove_rule();
                        cx.notify();
                    })),
            );
        }
        column = column.child(actions);
    } else if let Some(rule) = pane
        .rules
        .iter()
        .find(|rule| rule.id == pane.origin && !rule.editable)
    {
        column = column
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("A project rule stays in the project folder."),
            )
            .child(
                div()
                    .text_sm()
                    .child(format!("{}  {}", rule.id, rule_mode_label(rule.mode))),
            );
        if rule.mode == RuleApply::Choice && !rule.description.is_empty() {
            column = column.child(div().text_sm().child(rule.description.clone()));
        }
        if rule.mode == RuleApply::Paths && !rule.paths.is_empty() {
            column = column.child(div().text_sm().child(rule.paths.join(", ")));
        }
        column = column.child(div().text_sm().child(rule.body.clone()));
    }
    column
}

pub(super) fn editor_switch(
    cx: &mut Context<Desk>,
    title: &'static str,
    sentence: &'static str,
    id: &'static str,
    on: bool,
    write: fn(&mut prefs::WindowPrefs, bool),
    desk: Entity<Desk>,
) -> impl gpui::IntoElement + use<> {
    switch_row(cx, title, sentence, id, on, move |on, _, cx| {
        prefs::update(|prefs| write(prefs, on));
        apply_window(cx, &desk);
    })
}

pub(super) fn editor_dirty() -> bool {
    let prefs = prefs::current();
    !(prefs.line_numbers
        && prefs.soft_wrap
        && prefs.folding
        && prefs.auto_close
        && prefs.smart_indent
        && prefs.tab_size == 2)
}

pub(super) fn apply_window(app: &mut gpui::App, desk: &Entity<Desk>) {
    crate::theme::apply_mancer_theme(app);
    desk.update(app, |desk, cx| {
        desk.editor.update(cx, |_, cx| cx.notify());
        cx.notify();
    });
}
