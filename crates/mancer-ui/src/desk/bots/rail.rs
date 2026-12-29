use super::*;

/// Top section in the left rail giving one-click access to the Chief coordinator.
pub(in super::super) fn chief_rail_row(
    cx: &mut Context<Desk>,
    selected: bool,
    working: Option<u8>,
    attention: bool,
) -> impl IntoElement + use<> {
    let rest = if selected {
        cx.theme().list_active
    } else {
        cx.theme().background
    };
    let hover = if selected {
        cx.theme().list_active
    } else {
        cx.theme().list_hover
    };
    let edge = if selected {
        cx.theme().ring
    } else {
        cx.theme().border
    };

    let mut card = h_flex()
        .id("rail-chief")
        .w_full()
        .items_center()
        .gap_2()
        .px_2p5()
        .py_1p5()
        .rounded(cx.theme().radius)
        .border_1()
        .border_color(edge)
        .bg(rest)
        .cursor_pointer()
        .hover(move |item| item.bg(hover))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|desk, _, _, cx| {
                desk.open_chief();
                cx.notify();
            }),
        );

    if working.is_some() {
        card = card.child(Spinner::new().xsmall().color(cx.theme().ring));
    }

    card = card.child(
        v_flex()
            .flex_1()
            .min_w(px(0.))
            .gap_0p5()
            .child(
                div()
                    .text_sm()
                    .font_semibold()
                    .text_color(cx.theme().foreground)
                    .truncate()
                    .child("Chief"),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .truncate()
                    .child("Manage bots, jobs, and tasks"),
            ),
    );

    if attention {
        card = card.child(Tag::danger().xsmall().child("approval"));
    } else if working.is_some() {
        card = card.child(Tag::secondary().xsmall().child("working"));
    }

    v_flex()
        .w_full()
        .flex_shrink_0()
        .gap_1()
        .px_2()
        .py_2()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .px_1()
                .text_xs()
                .font_medium()
                .text_color(cx.theme().muted_foreground)
                .child("Coordinator"),
        )
        .child(card)
}

/// Bots section in the left rail above `Threads`.
pub(in super::super) fn bots_rail_pane(
    cx: &mut Context<Desk>,
    bots: &[BotSummary],
    active_bot: Option<&BotId>,
    approvals: &BTreeMap<ApprovalKey, PermissionRequest>,
    takeovers: &BTreeMap<BotId, TakeoverState>,
    runs: &HashMap<TurnSource, ActiveRun>,
    _phase: u8,
) -> impl IntoElement + use<> {
    let header_title: SharedString = if bots.is_empty() {
        "Bots".into()
    } else {
        format!("Bots ({})", bots.len()).into()
    };

    let mut block = v_flex()
        .id("rail-bots")
        .flex_shrink_0()
        .max_h(px(220.))
        .overflow_y_scroll()
        .gap_1()
        .px_2()
        .py_2()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .px_1()
                .child(
                    div()
                        .text_xs()
                        .font_medium()
                        .text_color(cx.theme().muted_foreground)
                        .child(header_title),
                )
                .child(
                    button("bot-new")
                        .icon(IconName::Plus)
                        .label("New")
                        .xsmall()
                        .ghost()
                        .on_click(cx.listener(|desk, _, window, cx| {
                            desk.open_bot_builder_new(window, cx);
                            cx.notify();
                        })),
                ),
        );

    if bots.is_empty() {
        return block.child(
            div()
                .px_1()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .whitespace_normal()
                .child("No bots yet. Create a microVM bot for coding or browser tasks."),
        );
    }

    for bot in bots {
        let bot_id = bot.config.id.clone();
        let selected = active_bot == Some(&bot_id);
        let running_turn = runs
            .keys()
            .any(|target| matches!(target, TurnSource::Bot { bot_id: id, .. } if id == &bot_id));
        let in_takeover = bot_in_takeover(&bot_id, Some(bot), takeovers);
        let attention = bot_needs_attention(bot, approvals, takeovers);
        let is_active = running_turn || bot_is_running_presence(&bot.presence);
        let display_name: SharedString = if bot.config.name.is_empty() {
            bot_id.as_str().to_string().into()
        } else {
            bot.config.name.clone().into()
        };
        let mode_label: SharedString = vm_mode_badge(bot.config.vm_mode).into();
        let state_label: SharedString = presence_short(&bot.presence).into();

        let open_id = bot_id.clone();
        let edit_id = bot_id.clone();
        let wake_id = bot_id.clone();
        let watch_id = bot_id.clone();
        let take_id = bot_id.clone();
        let release_id = bot_id.clone();

        let top_bg = if selected {
            cx.theme().list_active
        } else {
            cx.theme().background
        };
        let top_hover = if selected {
            cx.theme().list_active
        } else {
            cx.theme().list_hover
        };

        let mut head = h_flex()
            .id(SharedString::from(format!("bot-open-{bot_id}")))
            .w_full()
            .min_w(px(0.))
            .px_2()
            .py_1()
            .rounded(cx.theme().radius)
            .bg(top_bg)
            .cursor_pointer()
            .hover(move |row| row.bg(top_hover))
            .items_center()
            .gap_1()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |desk, _, _, cx| {
                    desk.open_bot(open_id.clone());
                    cx.notify();
                }),
            )
            .child(presence_icon(&bot.presence, running_turn, cx))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .text_xs()
                    .text_color(cx.theme().foreground)
                    .truncate()
                    .child(display_name),
            )
            .child(Tag::secondary().xsmall().child(mode_label));

        if attention {
            head = head.child(
                Badge::new()
                    .dot()
                    .color(cx.theme().danger)
                    .child(Tag::danger().xsmall().child(state_label)),
            );
        } else {
            head = head.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(state_label),
            );
        }

        let mut actions = h_flex()
            .w_full()
            .pl_4()
            .pr_1()
            .flex_wrap()
            .items_center()
            .gap_1();
        if is_active {
            actions = actions.child(
                button(SharedString::from(format!("bot-pause-{bot_id}")))
                    .label("Pause")
                    .xsmall()
                    .ghost()
                    .on_click(cx.listener(move |desk, _, _, cx| {
                        desk.pause_bot(wake_id.clone());
                        cx.notify();
                    })),
            );
        } else {
            actions = actions.child(
                button(SharedString::from(format!("bot-wake-{bot_id}")))
                    .label("Wake")
                    .xsmall()
                    .ghost()
                    .on_click(cx.listener(move |desk, _, _, cx| {
                        desk.wake_bot(wake_id.clone(), None);
                        cx.notify();
                    })),
            );
        }
        actions = actions.child(
            button(SharedString::from(format!("bot-watch-{bot_id}")))
                .label("Watch")
                .xsmall()
                .ghost()
                .on_click(cx.listener(move |desk, _, _, cx| {
                    desk.watch_bot(watch_id.clone());
                    cx.notify();
                })),
        );
        if in_takeover {
            actions = actions.child(
                button(SharedString::from(format!("bot-handback-{bot_id}")))
                    .label("Hand Back")
                    .xsmall()
                    .success()
                    .on_click(cx.listener(move |desk, _, _, cx| {
                        desk.release_bot_takeover(release_id.clone());
                        cx.notify();
                    })),
            );
        } else {
            actions = actions.child(
                button(SharedString::from(format!("bot-takeover-{bot_id}")))
                    .label("Take Over")
                    .xsmall()
                    .ghost()
                    .on_click(cx.listener(move |desk, _, _, cx| {
                        desk.take_over_bot(take_id.clone());
                        cx.notify();
                    })),
            );
        }
        actions = actions.child(
            icon_button(SharedString::from(format!("bot-edit-{bot_id}")))
                .icon(Icon::from(AssetIcon::Pencil))
                .xsmall()
                .ghost()
                .on_click(cx.listener(move |desk, _, window, cx| {
                    desk.open_bot_builder_for(&edit_id, window, cx);
                    cx.notify();
                })),
        );

        block = block.child(v_flex().w_full().gap_0p5().child(head).child(actions));
    }
    block
}
