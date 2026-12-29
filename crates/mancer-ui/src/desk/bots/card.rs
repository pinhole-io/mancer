use super::*;

/// Inline approval cards for the focused target (and any direct MCP requests).
pub(in super::super) fn focused_approval_cards(
    cx: &mut Context<Desk>,
    requests: &[PermissionRequest],
    deciding: &HashSet<RequestId>,
    bots: &[BotSummary],
) -> Div {
    let mut stack = v_flex().w_full().gap_2();
    for request in requests {
        let req_id = request.id.clone();
        let busy = deciding.contains(&req_id);
        let prefix = match &request.source {
            RequestSource::Mcp { .. } => format!("{}: ", source_label(&request.source, bots)),
            _ => String::new(),
        };
        let label: SharedString = format!("{prefix}{}", describe(request)).into();
        let allow_id = req_id.clone();
        let always_id = req_id.clone();
        let deny_id = req_id.clone();
        let key = req_id.as_str();

        let mut actions = h_flex().items_center().justify_end().gap_2();
        if busy {
            actions = actions.child(
                h_flex()
                    .items_center()
                    .gap_1p5()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(Spinner::new().xsmall())
                    .child("Sending..."),
            );
        } else {
            actions = actions.child(
                button(SharedString::from(format!("allow-{key}")))
                    .label("Allow")
                    .xsmall()
                    .success()
                    .on_click(cx.listener(move |desk, _, _, cx| {
                        desk.choose_approval(allow_id.clone(), Decision::Allow);
                        cx.notify();
                    })),
            );
            if approval_allows_always(request) {
                actions = actions.child(
                    button(SharedString::from(format!("allow-always-{key}")))
                        .label("Allow Always")
                        .xsmall()
                        .primary()
                        .on_click(cx.listener(move |desk, _, _, cx| {
                            desk.choose_approval(always_id.clone(), Decision::AllowAlways);
                            cx.notify();
                        })),
                );
            }
            actions = actions.child(
                button(SharedString::from(format!("deny-{key}")))
                    .label("Deny")
                    .xsmall()
                    .danger()
                    .on_click(cx.listener(move |desk, _, _, cx| {
                        desk.choose_approval(deny_id.clone(), Decision::Deny);
                        cx.notify();
                    })),
            );
        }

        let card = v_flex()
            .w_full()
            .gap_2()
            .p_2()
            .rounded(cx.theme().radius_lg)
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary)
            .child(
                Alert::warning(SharedString::from(format!("approval-alert-{key}")), label)
                    .banner()
                    .small(),
            )
            .child(actions);

        stack = stack.child(card);
    }
    stack
}

/// Inline question cards for the focused target.
pub(in super::super) fn focused_question_cards(
    cx: &mut Context<Desk>,
    requests: &[QuestionRequest],
    answering: &HashSet<RequestId>,
    question_input: &Entity<InputState>,
    question_input_id: Option<&RequestId>,
) -> Div {
    let mut stack = v_flex().w_full().gap_2();
    for request in requests {
        let req_id = request.id.clone();
        let busy = answering.contains(&req_id);
        let key = req_id.as_str();
        let prompt: SharedString = request.prompt.clone().into();
        let submit_id = req_id.clone();
        let cancel_id = req_id.clone();
        let show_input = request.choices.is_empty() && question_input_id == Some(&req_id);
        let choices = request.choices.clone();

        let mut actions = h_flex().items_center().justify_end().gap_2();
        if busy {
            actions = actions.child(
                h_flex()
                    .items_center()
                    .gap_1p5()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(Spinner::new().xsmall())
                    .child("Sending..."),
            );
        } else {
            actions = actions.child(
                button(SharedString::from(format!("question-cancel-{key}")))
                    .label("Cancel")
                    .xsmall()
                    .ghost()
                    .on_click(cx.listener(move |desk, _, _, cx| {
                        desk.cancel_question(cancel_id.clone());
                        cx.notify();
                    })),
            );
            if choices.is_empty() {
                actions = actions.child(
                    button(SharedString::from(format!("question-submit-{key}")))
                        .label("Submit")
                        .xsmall()
                        .primary()
                        .on_click(cx.listener(move |desk, _, _, cx| {
                            desk.submit_question(submit_id.clone(), cx);
                            cx.notify();
                        })),
                );
            }
        }

        let mut card = v_flex()
            .w_full()
            .gap_2()
            .p_2()
            .rounded(cx.theme().radius_lg)
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary)
            .child(
                Alert::warning(SharedString::from(format!("question-alert-{key}")), prompt)
                    .banner()
                    .small(),
            );
        if show_input && !busy {
            card = card.child(Input::new(question_input).small().w_full());
        }
        if !choices.is_empty() && !busy {
            let mut rows = v_flex().w_full().gap_1();
            let hover = cx.theme().list_hover;
            for (index, choice) in choices.iter().enumerate() {
                let choice_id = req_id.clone();
                let value = choice.value.clone();
                let label: SharedString = choice.label.clone().into();
                rows = rows.child(
                    div()
                        .id(SharedString::from(format!("question-choice-{key}-{index}")))
                        .w_full()
                        .px_2()
                        .py_1p5()
                        .rounded(cx.theme().radius)
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().background)
                        .cursor_pointer()
                        .hover(move |row| row.bg(hover))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |desk, _, _, cx| {
                                desk.choose_question(choice_id.clone(), value.clone());
                                cx.notify();
                            }),
                        )
                        .child(div().w_full().text_sm().child(label)),
                );
            }
            card = card.child(rows);
        }
        card = card.child(actions);
        stack = stack.child(card);
    }
    stack
}

pub(in super::super) const MAIN_THREAD_ID: &str = "main";
