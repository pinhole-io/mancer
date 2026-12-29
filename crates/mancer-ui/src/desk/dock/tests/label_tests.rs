use super::*;

#[gpui_kit::test]
fn a_todo_checkbox_sits_inline_with_its_label(cx: &mut TestAppContext) {
    let (desk, _, cx) = init_test_workspace(cx);
    let source = mancer_protocol::TurnSource::Agent {
        agent: "claude-code".to_string(),
        thread_id: "t1".to_string(),
    };
    cx.update(|_, cx| {
        desk.update(cx, |desk, cx| {
            desk.thread.target = Some(source.clone());
            desk.apply(
                vec![crate::session::Note::Notice(
                    mancer_protocol::ServerNotice::Plan {
                        source,
                        entries: vec![mancer_protocol::PlanStep {
                            content: "Commit the test plan to the registry".to_string(),
                            priority: "medium".to_string(),
                            status: "pending".to_string(),
                        }],
                        title: "Test plan".to_string(),
                        body: "# Test plan\n\n## Goal\n\nShip it.\n".to_string(),
                        replace_body: true,
                        replace_steps: true,
                    },
                )],
                cx,
            );
        });
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    let check = cx
        .debug_bounds("plan-todo-check-0")
        .unwrap_or_else(|| panic!("todo checkbox is on screen"));
    let label = cx
        .debug_bounds("plan-todo-label-0")
        .unwrap_or_else(|| panic!("todo label is on screen"));
    let check_mid = check.origin.y + check.size.height / 2.;
    let label_mid = label.origin.y + label.size.height / 2.;
    let delta = if check_mid > label_mid {
        check_mid - label_mid
    } else {
        label_mid - check_mid
    };
    assert!(
        delta <= px(1.),
        "checkbox center {check_mid:?} is not inline with label center {label_mid:?}"
    );
}
