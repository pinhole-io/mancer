use super::*;

/// Compact bot header bar rendered under the main thread bar when viewing a Bot.
pub(in super::super) fn bot_header_bar(
    cx: &mut Context<Desk>,
    bot_id: &BotId,
    bot: Option<&BotSummary>,
    takeovers: &BTreeMap<BotId, TakeoverState>,
    live_views: &BTreeMap<BotId, LiveViewOpened>,
    running_turn: bool,
) -> Div {
    let name = bot
        .map(|summary| {
            if summary.config.name.is_empty() {
                bot_id.as_str().to_string()
            } else {
                format!("{} ({bot_id})", summary.config.name)
            }
        })
        .unwrap_or_else(|| format!("bot:{bot_id}"));
    let mode_text: SharedString = bot
        .map(|summary| vm_mode_badge(summary.config.vm_mode))
        .unwrap_or("vm")
        .into();
    let presence = bot.map(|summary| &summary.presence);
    let status_text: SharedString = match (takeovers.get(bot_id), presence) {
        (Some(takeover), _) if !takeover.reason.trim().is_empty() => {
            format!("Human takeover: {}", takeover.reason.trim()).into()
        }
        (Some(_), _) => "Human takeover".into(),
        (None, Some(state)) => presence_detail(state).into(),
        (None, None) => "Idle".into(),
    };
    let in_takeover = bot_in_takeover(bot_id, bot, takeovers);
    let is_active = running_turn || presence.is_some_and(bot_is_running_presence);
    let view_url = active_bot_view_url(bot_id, bot, takeovers, live_views);

    let icon = match presence {
        Some(state) => presence_icon(state, running_turn, cx),
        None => presence_icon(&BotPresence::Idle, running_turn, cx),
    };

    let mut left = h_flex()
        .flex_1()
        .min_w(px(0.))
        .items_center()
        .gap_2()
        .child(icon)
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().foreground)
                .flex_shrink_0()
                .child(SharedString::from(name)),
        )
        .child(Tag::secondary().xsmall().child(mode_text))
        .child(
            div()
                .text_xs()
                .text_color(if in_takeover {
                    cx.theme().danger_foreground
                } else {
                    cx.theme().muted_foreground
                })
                .min_w(px(0.))
                .truncate()
                .child(status_text),
        );

    if let Some(url) = view_url {
        let label: SharedString = url.clone().into();
        if let Some(clean_url) = safe_browser_url(&url) {
            left = left.child(
                div()
                    .id("bot-live-url")
                    .cursor_pointer()
                    .text_xs()
                    .text_color(cx.theme().link)
                    .underline()
                    .min_w(px(0.))
                    .truncate()
                    .hover(|mark| mark.text_color(cx.theme().foreground))
                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                        cx.open_url(&clean_url);
                    })
                    .child(label),
            );
        } else {
            left = left.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .truncate()
                    .child(label),
            );
        }
    }

    let wake_id = bot_id.clone();
    let watch_id = bot_id.clone();
    let take_id = bot_id.clone();
    let release_id = bot_id.clone();

    let mut right = h_flex().flex_none().items_center().gap_1();
    if is_active {
        right = right.child(
            button("bot-bar-pause")
                .label("Pause")
                .xsmall()
                .ghost()
                .on_click(cx.listener(move |desk, _, _, cx| {
                    desk.pause_bot(wake_id.clone());
                    cx.notify();
                })),
        );
    } else {
        right = right.child(
            button("bot-bar-wake")
                .label("Wake")
                .xsmall()
                .ghost()
                .on_click(cx.listener(move |desk, _, _, cx| {
                    desk.wake_bot(wake_id.clone(), None);
                    cx.notify();
                })),
        );
    }
    right = right
        .child(
            button("bot-bar-watch")
                .label("Watch VM")
                .xsmall()
                .ghost()
                .on_click(cx.listener(move |desk, _, _, cx| {
                    desk.watch_bot(watch_id.clone());
                    cx.notify();
                })),
        )
        .child(
            button("bot-bar-takeover")
                .label("Take Over")
                .xsmall()
                .ghost()
                .on_click(cx.listener(move |desk, _, _, cx| {
                    desk.take_over_bot(take_id.clone());
                    cx.notify();
                })),
        );
    if in_takeover {
        right = right.child(
            button("bot-bar-handback")
                .label("Hand Back to Bot")
                .xsmall()
                .success()
                .on_click(cx.listener(move |desk, _, _, cx| {
                    desk.release_bot_takeover(release_id.clone());
                    cx.notify();
                })),
        );
    }

    h_flex()
        .w_full()
        .flex_shrink_0()
        .px_3()
        .py_1()
        .border_b_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().secondary)
        .items_center()
        .justify_between()
        .gap_2()
        .child(left)
        .child(right)
}

pub(in super::super) fn resolve_bot_open_target(
    bot_id: &BotId,
    runs: &HashMap<TurnSource, ActiveRun>,
) -> OpenTarget {
    if let Some(TurnSource::Bot { thread_id, .. }) = runs
        .keys()
        .find(|target| matches!(target, TurnSource::Bot { bot_id: id, .. } if id == bot_id))
    {
        return OpenTarget::Bot {
            bot_id: bot_id.clone(),
            thread_id: Some(thread_id.clone()),
        };
    }
    OpenTarget::Bot {
        bot_id: bot_id.clone(),
        thread_id: Some(MAIN_THREAD_ID.to_string()),
    }
}
