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
            desk.clone(),
        ))
        .children(language_switches(cx, &prefs, &desk));
    scroll_page(
        cx,
        "Editor",
        differs_from_defaults(&prefs),
        move |_, cx| {
            prefs::update(reset_editor);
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

fn language_switches(
    cx: &mut Context<Desk>,
    prefs: &prefs::WindowPrefs,
    desk: &Entity<Desk>,
) -> Vec<AnyElement> {
    type Write = fn(&mut prefs::WindowPrefs, bool);
    let rows: [(&str, &str, &str, bool, Write); 5] = [
        (
            "Language servers",
            "Run installed language servers in every folder. A language server can run project code.",
            "settings-language-servers",
            prefs.language_servers,
            |prefs, on| prefs.language_servers = on,
        ),
        (
            "Autocomplete",
            "Suggest code as you type. Needs language servers.",
            "settings-completion",
            prefs.completion,
            |prefs, on| prefs.completion = on,
        ),
        (
            "Suggested fixes",
            "Offer fixes on Ctrl-. when a language server runs.",
            "settings-code-actions",
            prefs.code_actions,
            |prefs, on| prefs.code_actions = on,
        ),
        (
            "Hover documentation",
            "Show documentation under the pointer. Needs language servers.",
            "settings-hover",
            prefs.hover,
            |prefs, on| prefs.hover = on,
        ),
        (
            "Go to definition",
            "Jump to a definition on Ctrl-click or F12. Needs language servers.",
            "settings-go-to-definition",
            prefs.go_to_definition,
            |prefs, on| prefs.go_to_definition = on,
        ),
    ];
    rows.into_iter()
        .map(|(title, sentence, id, on, write)| {
            editor_switch(cx, title, sentence, id, on, write, desk.clone()).into_any_element()
        })
        .collect()
}

fn reset_editor(prefs: &mut prefs::WindowPrefs) {
    let defaults = prefs::WindowPrefs::default();
    prefs.line_numbers = defaults.line_numbers;
    prefs.soft_wrap = defaults.soft_wrap;
    prefs.folding = defaults.folding;
    prefs.auto_close = defaults.auto_close;
    prefs.smart_indent = defaults.smart_indent;
    prefs.tab_size = defaults.tab_size;
    prefs.language_servers = defaults.language_servers;
    prefs.completion = defaults.completion;
    prefs.code_actions = defaults.code_actions;
    prefs.hover = defaults.hover;
    prefs.go_to_definition = defaults.go_to_definition;
}

fn differs_from_defaults(prefs: &prefs::WindowPrefs) -> bool {
    let mut reset = prefs.clone();
    reset_editor(&mut reset);
    reset != *prefs
}

pub(super) fn apply_window(app: &mut gpui::App, desk: &Entity<Desk>) {
    crate::theme::apply_mancer_theme(app);
    desk.update(app, |desk, cx| {
        desk.editor.update(cx, |_, cx| cx.notify());
        cx.notify();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_reset_restores_the_language_switches() {
        let mut prefs = prefs::WindowPrefs::default();
        assert!(!differs_from_defaults(&prefs));
        prefs.language_servers = true;
        prefs.completion = false;
        prefs.code_actions = false;
        prefs.hover = false;
        prefs.go_to_definition = false;
        assert!(differs_from_defaults(&prefs));
        reset_editor(&mut prefs);
        assert_eq!(prefs, prefs::WindowPrefs::default());
    }
}
