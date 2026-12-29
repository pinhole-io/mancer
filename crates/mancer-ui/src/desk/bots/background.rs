use super::*;

/// Clickable banners for waiting approvals, questions, or human takeovers on background targets.
pub(in super::super) fn background_attention_banners(
    cx: &mut Context<Desk>,
    approvals: &[PermissionRequest],
    questions: &[QuestionRequest],
    takeovers: &[TakeoverState],
    bots: &[BotSummary],
) -> Div {
    let mut stack = v_flex().w_full().gap_2();
    for takeover in takeovers {
        let bot_id = takeover.bot_id.clone();
        let open_bot_id = bot_id.clone();
        let handback_bot_id = bot_id.clone();
        let bot_name = bots
            .iter()
            .find(|bot| bot.config.id == bot_id)
            .map(|bot| {
                if bot.config.name.is_empty() {
                    format!("bot:{bot_id}")
                } else {
                    bot.config.name.clone()
                }
            })
            .unwrap_or_else(|| format!("bot:{bot_id}"));
        let summary: SharedString = if takeover.reason.trim().is_empty() {
            format!("{bot_name} needs human takeover").into()
        } else {
            format!("{bot_name} takeover: {}", takeover.reason.trim()).into()
        };

        let mut actions = h_flex().items_center().justify_end().gap_1p5();
        if let Some(clean_url) = safe_browser_url(&takeover.view_url) {
            actions = actions.child(
                button(SharedString::from(format!("banner-view-{bot_id}")))
                    .label("Open View")
                    .xsmall()
                    .ghost()
                    .on_click(move |_, _, cx| {
                        cx.open_url(&clean_url);
                    }),
            );
        }
        actions = actions
            .child(
                button(SharedString::from(format!("banner-open-bot-{bot_id}")))
                    .label("Open Bot")
                    .xsmall()
                    .ghost()
                    .on_click(cx.listener(move |desk, _, _, cx| {
                        desk.open_bot(open_bot_id.clone());
                        cx.notify();
                    })),
            )
            .child(
                button(SharedString::from(format!("banner-handback-{bot_id}")))
                    .label("Hand Back")
                    .xsmall()
                    .success()
                    .on_click(cx.listener(move |desk, _, _, cx| {
                        desk.release_bot_takeover(handback_bot_id.clone());
                        cx.notify();
                    })),
            );

        let card = v_flex()
            .w_full()
            .gap_1p5()
            .p_2()
            .rounded(cx.theme().radius_lg)
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary)
            .child(
                Alert::error(
                    SharedString::from(format!("takeover-alert-{bot_id}")),
                    summary,
                )
                .banner()
                .small(),
            )
            .when(!takeover.view_url.is_empty(), |card| {
                let url_text: SharedString = takeover.view_url.clone().into();
                card.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .truncate()
                        .child(url_text),
                )
            })
            .child(actions);

        stack = stack.child(card);
    }

    if let Some(first) = approvals.first()
        && let Some(turn_source) = first.source.as_turn_source()
    {
        let count = approvals.len();
        let who = source_label(&first.source, bots);
        let text: SharedString = if count == 1 {
            format!("Approval waiting on {who}: {}", describe(first)).into()
        } else {
            format!(
                "{count} approvals waiting — next on {who}: {}",
                describe(first)
            )
            .into()
        };
        let open_target = OpenTarget::from(turn_source);
        let review_target = open_target.clone();
        stack = stack.child(
            h_flex()
                .id("background-approval-banner")
                .w_full()
                .items_center()
                .gap_2()
                .p_2()
                .rounded(cx.theme().radius_lg)
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().secondary)
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |desk, _, _, cx| {
                        desk.open_target(open_target.clone(), None);
                        cx.notify();
                    }),
                )
                .child(
                    div().flex_1().min_w(px(0.)).child(
                        Alert::warning("background-approval-alert", text)
                            .banner()
                            .small(),
                    ),
                )
                .child(
                    button("background-approval-review")
                        .label("Review")
                        .xsmall()
                        .ghost()
                        .on_click(cx.listener(move |desk, _, _, cx| {
                            desk.open_target(review_target.clone(), None);
                            cx.notify();
                        })),
                ),
        );
    }

    if let Some(first) = questions.first()
        && let Some(turn_source) = first.source.as_turn_source()
    {
        let count = questions.len();
        let who = source_label(&first.source, bots);
        let text: SharedString = if count == 1 {
            format!("Question waiting on {who}").into()
        } else {
            format!("{count} questions waiting — next on {who}").into()
        };
        let open_target = OpenTarget::from(turn_source);
        let review_target = open_target.clone();
        stack = stack.child(
            h_flex()
                .id("background-question-banner")
                .w_full()
                .items_center()
                .gap_2()
                .p_2()
                .rounded(cx.theme().radius_lg)
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().secondary)
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |desk, _, _, cx| {
                        desk.open_target(open_target.clone(), None);
                        cx.notify();
                    }),
                )
                .child(
                    div().flex_1().min_w(px(0.)).child(
                        Alert::warning("background-question-alert", text)
                            .banner()
                            .small(),
                    ),
                )
                .child(
                    button("background-question-review")
                        .label("Answer")
                        .xsmall()
                        .ghost()
                        .on_click(cx.listener(move |desk, _, _, cx| {
                            desk.open_target(review_target.clone(), None);
                            cx.notify();
                        })),
                ),
        );
    }
    stack
}

impl Desk {
    pub(in super::super) fn open_chief(&mut self) {
        self.pane = Pane::Chat;
        self.open_target(
            OpenTarget::Chief {
                thread_id: Some(MAIN_THREAD_ID.to_string()),
            },
            None,
        );
    }

    pub(in super::super) fn open_bot(&mut self, bot_id: BotId) {
        self.pane = Pane::Chat;
        let folder = self.bot_project(&bot_id);
        let target = resolve_bot_open_target(&bot_id, &self.runs);
        self.open_target(target, folder);
    }

    pub(in super::super) fn bot_project(&self, bot_id: &BotId) -> Option<String> {
        self.bots
            .iter()
            .find(|bot| &bot.config.id == bot_id)
            .and_then(|bot| bot.config.project.clone())
            .filter(|path| !path.trim().is_empty())
    }

    pub(in super::super) fn active_bot_id(&self) -> Option<BotId> {
        if let Some(TurnSource::Bot { bot_id, .. }) = &self.thread.target {
            return Some(bot_id.clone());
        }
        if let Some(OpenTarget::Bot { bot_id, .. }) = &self.thread.pending_target {
            return Some(bot_id.clone());
        }
        None
    }

    pub(in super::super) fn is_viewing_chief(&self) -> bool {
        self.pane == Pane::Chat
            && (matches!(self.thread.target, Some(TurnSource::Chief { .. }))
                || (self.thread.target.is_none()
                    && matches!(self.thread.pending_target, Some(OpenTarget::Chief { .. }))))
    }

    pub(in super::super) fn wake_bot(&mut self, bot_id: BotId, prompt: Option<String>) {
        if self.active_bot_id().as_ref() == Some(&bot_id)
            && !matches!(
                self.thread.target,
                Some(TurnSource::Bot { ref thread_id, .. }) if thread_id == "main"
            )
        {
            let folder = self.bot_project(&bot_id);
            self.open_target(
                OpenTarget::Bot {
                    bot_id: bot_id.clone(),
                    thread_id: Some("main".to_string()),
                },
                folder,
            );
        }
        self.link.bot_wake(bot_id, prompt);
    }

    pub(in super::super) fn pause_bot(&mut self, bot_id: BotId) {
        self.link.bot_pause(bot_id);
    }

    pub(in super::super) fn watch_bot(&mut self, bot_id: BotId) {
        self.link.bot_live_view(bot_id, false);
    }

    pub(in super::super) fn take_over_bot(&mut self, bot_id: BotId) {
        self.link.bot_live_view(bot_id, true);
    }

    pub(in super::super) fn release_bot_takeover(&mut self, bot_id: BotId) {
        self.takeovers.remove(&bot_id);
        self.live_views.remove(&bot_id);
        self.link.bot_release_takeover(bot_id);
    }
}
