use gpui::SharedString;
use mancer_protocol::{PromptRule, RuleApply};

use super::voice_device_choices;

#[test]
fn voice_device_choices_include_system_default_and_missing_saved_device() {
    let devices = vec!["Built-in Mic".to_string(), "Headset Mic".to_string()];
    assert_eq!(
        voice_device_choices(&devices, ""),
        vec![
            (SharedString::from(""), SharedString::from("System default")),
            (
                SharedString::from("Built-in Mic"),
                SharedString::from("Built-in Mic"),
            ),
            (
                SharedString::from("Headset Mic"),
                SharedString::from("Headset Mic"),
            ),
        ]
    );
    assert_eq!(
        voice_device_choices(&devices, "USB Mic"),
        vec![
            (SharedString::from(""), SharedString::from("System default")),
            (
                SharedString::from("Built-in Mic"),
                SharedString::from("Built-in Mic"),
            ),
            (
                SharedString::from("Headset Mic"),
                SharedString::from("Headset Mic"),
            ),
            (
                SharedString::from("USB Mic"),
                SharedString::from("USB Mic (unavailable)"),
            ),
        ]
    );
}

#[gpui::test]
fn agents_page_keeps_name_program_and_arguments_on_one_row(cx: &mut gpui::TestAppContext) {
    use crate::session::Link;
    use gpui::{Context, Entity, Render, Window, div, prelude::*, px};

    struct AgentsProbe {
        desk: Entity<crate::desk::Desk>,
    }

    impl Render for AgentsProbe {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let page = self.desk.update(cx, |desk, cx| {
                let names = desk
                    .drafts
                    .iter()
                    .map(|draft| draft.name.read(cx).value().trim().to_string())
                    .collect::<Vec<_>>();
                super::agents(cx, &desk.drafts, &names, false, "", true).into_any_element()
            });
            div().w(px(900.)).h(px(640.)).child(page)
        }
    }

    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::theme::apply_mancer_theme(cx);
    });

    let (view, cx) = cx.add_window_view(|window, cx| {
        let desk = cx.new(|cx| crate::desk::Desk::build_for_window(Link::pair().0, window, cx));
        desk.update(cx, |desk, cx| {
            desk.drafts = vec![
                desk.make_draft("harn", "harn", ["acp"], "running", "", window, cx),
                desk.make_draft(
                    "claude-code",
                    "claude-agent-acp",
                    std::iter::empty(),
                    "running",
                    "",
                    window,
                    cx,
                ),
                desk.make_draft(
                    "codex",
                    "codex-acp",
                    std::iter::empty(),
                    "running",
                    "",
                    window,
                    cx,
                ),
                desk.make_draft("cursor", "agent", ["acp"], "running", "", window, cx),
            ];
        });
        AgentsProbe { desk }
    });
    let _ = view;
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });

    let rows = [
        (
            "settings-agent-row-0",
            "settings-agent-name-0",
            "settings-agent-program-0",
            "settings-agent-args-0",
        ),
        (
            "settings-agent-row-1",
            "settings-agent-name-1",
            "settings-agent-program-1",
            "settings-agent-args-1",
        ),
        (
            "settings-agent-row-2",
            "settings-agent-name-2",
            "settings-agent-program-2",
            "settings-agent-args-2",
        ),
        (
            "settings-agent-row-3",
            "settings-agent-name-3",
            "settings-agent-program-3",
            "settings-agent-args-3",
        ),
    ];
    for (index, (row_id, name_id, program_id, args_id)) in rows.into_iter().enumerate() {
        let row = cx
            .debug_bounds(row_id)
            .unwrap_or_else(|| panic!("agent row {index} missing"));
        let name = cx
            .debug_bounds(name_id)
            .unwrap_or_else(|| panic!("agent name {index} missing"));
        let program = cx
            .debug_bounds(program_id)
            .unwrap_or_else(|| panic!("agent program {index} missing"));
        let args = cx
            .debug_bounds(args_id)
            .unwrap_or_else(|| panic!("agent arguments {index} missing"));
        assert!(
            row.size.height <= px(48.),
            "agent row {index} is too tall: {row:?}"
        );
        assert!(
            (name.origin.y - program.origin.y).abs() <= px(2.),
            "name and program left one row: name={name:?} program={program:?}"
        );
        assert!(
            (name.origin.y - args.origin.y).abs() <= px(2.),
            "name and arguments left one row: name={name:?} args={args:?}"
        );
    }
}

#[gpui::test]
fn rules_editor_keeps_name_and_mode_on_one_row(cx: &mut gpui::TestAppContext) {
    use crate::session::Link;
    use gpui::{Context, Entity, Render, Window, div, prelude::*, px};

    struct RulesProbe {
        desk: Entity<crate::desk::Desk>,
    }

    impl Render for RulesProbe {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let page = self.desk.update(cx, |desk, cx| {
                super::rules_page(desk, cx).into_any_element()
            });
            div().w(px(900.)).h(px(640.)).child(page)
        }
    }

    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::theme::apply_mancer_theme(cx);
    });

    let rule = PromptRule {
        id: "style".into(),
        mode: RuleApply::Always,
        description: String::new(),
        paths: Vec::new(),
        body: "Keep the reply short.".into(),
        editable: true,
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        let desk = cx.new(|cx| crate::desk::Desk::build_for_window(Link::pair().0, window, cx));
        desk.update(cx, |desk, cx| {
            desk.rule_pane.loaded = true;
            desk.rule_pane.rules = vec![rule.clone()];
            desk.open_rule(&rule, window, cx);
        });
        RulesProbe { desk }
    });
    let _ = view;
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });

    let Some(name) = cx.debug_bounds("settings-rule-name") else {
        panic!("rule name missing");
    };
    let Some(mode) = cx.debug_bounds("settings-rule-mode") else {
        panic!("rule mode missing");
    };
    let Some(editor) = cx.debug_bounds("settings-rule-editor") else {
        panic!("rule editor missing");
    };
    assert!(
        editor.size.height <= px(160.),
        "rule editor is too tall: {editor:?}"
    );
    assert!(
        (name.origin.y - mode.origin.y).abs() <= px(4.),
        "name and mode left one row: name={name:?} mode={mode:?}"
    );
}
