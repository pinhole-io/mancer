//! Chief row, Bots rail, bot header bar, and multi-approval / takeover banners.

use crate::control::{button, icon_button};
use std::collections::{BTreeMap, HashMap, HashSet};

use gpui::{AnyElement, Context, Div, Entity, MouseButton, SharedString, div, prelude::*, px};
use gpui_kit::assets::IconName as AssetIcon;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::badge::Badge;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use mancer_protocol::{
    BotId, BotPresence, BotSummary, BotVmMode, Decision, LiveViewOpened, OpenTarget,
    PermissionRequest, QuestionRequest, RequestId, RequestSource, TurnSource,
};

use crate::session::safe_browser_url;

use super::settings::Pane;
use super::transcript::describe;
use super::{ActiveRun, ApprovalKey, Desk, TakeoverState};

/// Compact badge label for a bot's VM mode.
pub(super) fn vm_mode_badge(mode: BotVmMode) -> &'static str {
    match mode {
        BotVmMode::Coding => "code",
        BotVmMode::Browser => "browser",
        BotVmMode::Hybrid => "hybrid",
    }
}

/// Short single-word status for dense rail rows.
pub(super) fn presence_short(presence: &BotPresence) -> &'static str {
    match presence {
        BotPresence::Idle => "idle",
        BotPresence::BootingVm => "booting",
        BotPresence::Working => "working",
        BotPresence::WaitingApproval => "approval",
        BotPresence::HumanTakeover { .. } => "takeover",
        BotPresence::Sleeping { .. } => "sleeping",
        BotPresence::Failed { .. } => "failed",
    }
}

/// Detailed status string for the bot header bar.
pub(super) fn presence_detail(presence: &BotPresence) -> String {
    match presence {
        BotPresence::Idle => "Idle".to_string(),
        BotPresence::BootingVm => "Booting VM".to_string(),
        BotPresence::Working => "Working".to_string(),
        BotPresence::WaitingApproval => "Waiting for approval".to_string(),
        BotPresence::HumanTakeover { reason, .. } => {
            if reason.trim().is_empty() {
                "Human takeover".to_string()
            } else {
                format!("Human takeover: {}", reason.trim())
            }
        }
        BotPresence::Sleeping { note, .. } => {
            if note.trim().is_empty() {
                "Sleeping".to_string()
            } else {
                format!("Sleeping ({})", note.trim())
            }
        }
        BotPresence::Failed { error } => {
            if error.trim().is_empty() {
                "Failed".to_string()
            } else {
                format!("Failed: {}", error.trim())
            }
        }
    }
}

pub(super) fn bot_is_running_presence(presence: &BotPresence) -> bool {
    matches!(presence, BotPresence::Working | BotPresence::BootingVm)
}

pub(super) fn bot_in_takeover(
    bot_id: &BotId,
    bot: Option<&BotSummary>,
    takeovers: &BTreeMap<BotId, TakeoverState>,
) -> bool {
    takeovers.contains_key(bot_id)
        || bot.is_some_and(|summary| matches!(summary.presence, BotPresence::HumanTakeover { .. }))
}

pub(super) fn active_bot_view_url(
    bot_id: &BotId,
    bot: Option<&BotSummary>,
    takeovers: &BTreeMap<BotId, TakeoverState>,
    live_views: &BTreeMap<BotId, LiveViewOpened>,
) -> Option<String> {
    if let Some(takeover) = takeovers.get(bot_id)
        && !takeover.view_url.is_empty()
    {
        return Some(takeover.view_url.clone());
    }
    if let Some(BotSummary {
        presence: BotPresence::HumanTakeover { view_url, .. },
        ..
    }) = bot
        && !view_url.is_empty()
    {
        return Some(view_url.clone());
    }
    live_views
        .get(bot_id)
        .filter(|opened| !opened.view_url.is_empty())
        .map(|opened| opened.view_url.clone())
}

pub(super) fn presence_icon(
    presence: &BotPresence,
    running_turn: bool,
    cx: &gpui::App,
) -> AnyElement {
    let inner: AnyElement =
        if running_turn || matches!(presence, BotPresence::Working | BotPresence::BootingVm) {
            Spinner::new()
                .xsmall()
                .color(cx.theme().ring)
                .into_any_element()
        } else {
            match presence {
                BotPresence::Idle => Icon::new(IconName::Square)
                    .xsmall()
                    .text_color(cx.theme().muted_foreground)
                    .into_any_element(),
                BotPresence::WaitingApproval => Icon::new(IconName::TriangleAlert)
                    .xsmall()
                    .text_color(cx.theme().warning)
                    .into_any_element(),
                BotPresence::HumanTakeover { .. } => Icon::new(IconName::User)
                    .xsmall()
                    .text_color(cx.theme().danger_foreground)
                    .into_any_element(),
                BotPresence::Sleeping { .. } => Icon::new(IconName::Moon)
                    .xsmall()
                    .text_color(cx.theme().muted_foreground)
                    .into_any_element(),
                BotPresence::Failed { .. } => Icon::new(IconName::CircleX)
                    .xsmall()
                    .text_color(cx.theme().danger_foreground)
                    .into_any_element(),
                BotPresence::BootingVm | BotPresence::Working => Spinner::new()
                    .xsmall()
                    .color(cx.theme().ring)
                    .into_any_element(),
            }
        };

    div()
        .flex_none()
        .w(px(14.))
        .h(px(14.))
        .flex()
        .items_center()
        .justify_center()
        .child(inner)
        .into_any_element()
}

pub(super) fn bot_needs_attention(
    bot: &BotSummary,
    approvals: &BTreeMap<ApprovalKey, PermissionRequest>,
    takeovers: &BTreeMap<BotId, TakeoverState>,
) -> bool {
    matches!(
        bot.presence,
        BotPresence::WaitingApproval | BotPresence::HumanTakeover { .. }
    ) || takeovers.contains_key(&bot.config.id)
        || approvals.values().any(
            |req| matches!(&req.source, RequestSource::Bot { bot_id, .. } if bot_id == &bot.config.id),
        )
}

pub(super) fn chief_needs_attention(approvals: &BTreeMap<ApprovalKey, PermissionRequest>) -> bool {
    approvals
        .values()
        .any(|req| matches!(req.source, RequestSource::Chief { .. }))
}

/// Whether `Allow Always` may be offered for this request.
pub(super) fn approval_allows_always(request: &PermissionRequest) -> bool {
    !request.requires_human
}

/// Whether a permission request should render inline on the currently focused chat view.
pub(super) fn approval_is_focused(
    request: &PermissionRequest,
    target: Option<&TurnSource>,
    pending: Option<&OpenTarget>,
) -> bool {
    match &request.source {
        RequestSource::Mcp { .. } => true,
        RequestSource::Agent { .. } | RequestSource::Chief { .. } => {
            request.source.as_turn_source().as_ref() == target
                || matches!(
                    (&request.source, pending),
                    (RequestSource::Chief { .. }, Some(OpenTarget::Chief { .. }))
                )
        }
        RequestSource::Bot { bot_id, thread_id } => {
            if let Some(TurnSource::Bot {
                bot_id: active_bot,
                thread_id: active_thread,
            }) = target
            {
                return active_bot == bot_id
                    && (active_thread == thread_id || active_thread.is_empty());
            }
            matches!(
                pending,
                Some(OpenTarget::Bot {
                    bot_id: pending_bot,
                    ..
                }) if pending_bot == bot_id
            )
        }
    }
}

/// Whether a text question should render inline on the currently focused chat view.
pub(super) fn question_is_focused(
    request: &QuestionRequest,
    target: Option<&TurnSource>,
    pending: Option<&OpenTarget>,
) -> bool {
    match &request.source {
        RequestSource::Mcp { .. } => true,
        RequestSource::Agent { .. } | RequestSource::Chief { .. } => {
            request.source.as_turn_source().as_ref() == target
                || matches!(
                    (&request.source, pending),
                    (RequestSource::Chief { .. }, Some(OpenTarget::Chief { .. }))
                )
        }
        RequestSource::Bot { bot_id, thread_id } => {
            if let Some(TurnSource::Bot {
                bot_id: active_bot,
                thread_id: active_thread,
            }) = target
            {
                return active_bot == bot_id
                    && (active_thread == thread_id || active_thread.is_empty());
            }
            matches!(
                pending,
                Some(OpenTarget::Bot {
                    bot_id: pending_bot,
                    ..
                }) if pending_bot == bot_id
            )
        }
    }
}

pub(super) fn source_label(source: &RequestSource, bots: &[BotSummary]) -> String {
    match source {
        RequestSource::Chief { .. } => "Chief".to_string(),
        RequestSource::Agent { agent, .. } => agent.clone(),
        RequestSource::Bot { bot_id, .. } => bots
            .iter()
            .find(|bot| &bot.config.id == bot_id)
            .map(|bot| {
                if bot.config.name.is_empty() {
                    format!("bot:{bot_id}")
                } else {
                    bot.config.name.clone()
                }
            })
            .unwrap_or_else(|| format!("bot:{bot_id}")),
        RequestSource::Mcp { caller } => format!("mcp:{caller}"),
    }
}

/// Top section in the left rail giving one-click access to the Chief coordinator.
pub(super) fn chief_rail_row(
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
pub(super) fn bots_rail_pane(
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

/// Compact bot header bar rendered under the main thread bar when viewing a Bot.
pub(super) fn bot_header_bar(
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

/// Inline approval cards for the focused target (and any direct MCP requests).
pub(super) fn focused_approval_cards(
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
pub(super) fn focused_question_cards(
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

/// Clickable banners for waiting approvals, questions, or human takeovers on background targets.
pub(super) fn background_attention_banners(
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

pub(super) const MAIN_THREAD_ID: &str = "main";

pub(super) fn resolve_bot_open_target(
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

impl Desk {
    pub(super) fn open_chief(&mut self) {
        self.pane = Pane::Chat;
        self.open_target(
            OpenTarget::Chief {
                thread_id: Some(MAIN_THREAD_ID.to_string()),
            },
            None,
        );
    }

    pub(super) fn open_bot(&mut self, bot_id: BotId) {
        self.pane = Pane::Chat;
        let folder = self.bot_project(&bot_id);
        let target = resolve_bot_open_target(&bot_id, &self.runs);
        self.open_target(target, folder);
    }

    pub(super) fn bot_project(&self, bot_id: &BotId) -> Option<String> {
        self.bots
            .iter()
            .find(|bot| &bot.config.id == bot_id)
            .and_then(|bot| bot.config.project.clone())
            .filter(|path| !path.trim().is_empty())
    }

    pub(super) fn active_bot_id(&self) -> Option<BotId> {
        if let Some(TurnSource::Bot { bot_id, .. }) = &self.thread.target {
            return Some(bot_id.clone());
        }
        if let Some(OpenTarget::Bot { bot_id, .. }) = &self.thread.pending_target {
            return Some(bot_id.clone());
        }
        None
    }

    pub(super) fn is_viewing_chief(&self) -> bool {
        self.pane == Pane::Chat
            && (matches!(self.thread.target, Some(TurnSource::Chief { .. }))
                || (self.thread.target.is_none()
                    && matches!(self.thread.pending_target, Some(OpenTarget::Chief { .. }))))
    }

    pub(super) fn wake_bot(&mut self, bot_id: BotId, prompt: Option<String>) {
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

    pub(super) fn pause_bot(&mut self, bot_id: BotId) {
        self.link.bot_pause(bot_id);
    }

    pub(super) fn watch_bot(&mut self, bot_id: BotId) {
        self.link.bot_live_view(bot_id, false);
    }

    pub(super) fn take_over_bot(&mut self, bot_id: BotId) {
        self.link.bot_live_view(bot_id, true);
    }

    pub(super) fn release_bot_takeover(&mut self, bot_id: BotId) {
        self.takeovers.remove(&bot_id);
        self.live_views.remove(&bot_id);
        self.link.bot_release_takeover(bot_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mancer_protocol::{BotConfig, ToolKind};

    fn sample_bot(id: &str, mode: BotVmMode, presence: BotPresence) -> Result<BotSummary, String> {
        let bot_id = BotId::new(id).map_err(|err| err.to_string())?;
        Ok(BotSummary {
            config: BotConfig {
                id: bot_id,
                name: "QA".to_string(),
                role_prompt: "Test".to_string(),
                vm_mode: mode,
                model: String::new(),
                thinking: String::new(),
                profile_id: None,
                credential_aliases: Vec::new(),
                project: None,
            },
            presence,
        })
    }

    #[test]
    fn vm_mode_badges_and_presence_labels_cover_every_variant() -> Result<(), String> {
        assert_eq!(vm_mode_badge(BotVmMode::Coding), "code");
        assert_eq!(vm_mode_badge(BotVmMode::Browser), "browser");
        assert_eq!(vm_mode_badge(BotVmMode::Hybrid), "hybrid");

        let states = [
            (BotPresence::Idle, "idle"),
            (BotPresence::BootingVm, "booting"),
            (BotPresence::Working, "working"),
            (BotPresence::WaitingApproval, "approval"),
            (
                BotPresence::HumanTakeover {
                    view_url: "http://127.0.0.1:9000".to_string(),
                    reason: "captcha".to_string(),
                },
                "takeover",
            ),
            (
                BotPresence::Sleeping {
                    wake_unix: 100,
                    note: "cooldown".to_string(),
                },
                "sleeping",
            ),
            (
                BotPresence::Failed {
                    error: "boom".to_string(),
                },
                "failed",
            ),
        ];
        for (presence, expected) in states {
            assert_eq!(presence_short(&presence), expected);
            assert!(!presence_detail(&presence).is_empty());
        }
        Ok(())
    }

    #[test]
    fn allow_always_is_hidden_when_requires_human_is_set() -> Result<(), String> {
        let id = RequestId::new("req-human").map_err(|err| err.to_string())?;
        let mut req = PermissionRequest {
            id,
            source: RequestSource::Chief {
                thread_id: "main".to_string(),
            },
            kind: ToolKind::Execute,
            title: "Publish release".to_string(),
            command: None,
            path: None,
            project: None,
            resource: None,
            input: String::new(),
            expires_unix: None,
            requires_human: true,
        };
        assert!(!approval_allows_always(&req));
        req.requires_human = false;
        assert!(approval_allows_always(&req));
        Ok(())
    }

    #[test]
    fn bot_attention_tracks_approvals_and_takeovers() -> Result<(), String> {
        let bot = sample_bot("qa-bot", BotVmMode::Browser, BotPresence::Idle)?;
        let mut approvals = BTreeMap::new();
        let mut takeovers = BTreeMap::new();
        assert!(!bot_needs_attention(&bot, &approvals, &takeovers));

        let req_id = RequestId::new("r-1").map_err(|err| err.to_string())?;
        approvals.insert(
            ApprovalKey(req_id.clone()),
            PermissionRequest {
                id: req_id,
                source: RequestSource::Bot {
                    bot_id: bot.config.id.clone(),
                    thread_id: "t-1".to_string(),
                },
                kind: ToolKind::Fetch,
                title: "Fetch staging".to_string(),
                command: None,
                path: None,
                project: None,
                resource: None,
                input: String::new(),
                expires_unix: None,
                requires_human: false,
            },
        );
        assert!(bot_needs_attention(&bot, &approvals, &takeovers));
        approvals.clear();

        takeovers.insert(
            bot.config.id.clone(),
            TakeoverState {
                bot_id: bot.config.id.clone(),
                thread_id: Some("t-1".to_string()),
                reason: "2FA".to_string(),
                view_url: "http://127.0.0.1:42000/view".to_string(),
                ws_url: None,
            },
        );
        assert!(bot_needs_attention(&bot, &approvals, &takeovers));
        assert_eq!(
            active_bot_view_url(&bot.config.id, Some(&bot), &takeovers, &BTreeMap::new())
                .as_deref(),
            Some("http://127.0.0.1:42000/view")
        );
        Ok(())
    }

    #[test]
    fn rail_open_target_resumes_running_or_main_chat() -> Result<(), String> {
        let bot_id = BotId::new("hello-world").map_err(|err| err.to_string())?;
        let mut runs = HashMap::new();
        assert_eq!(
            resolve_bot_open_target(&bot_id, &runs),
            OpenTarget::Bot {
                bot_id: bot_id.clone(),
                thread_id: Some("main".to_string())
            }
        );

        runs.insert(
            TurnSource::Bot {
                bot_id: bot_id.clone(),
                thread_id: "job-7".to_string(),
            },
            ActiveRun {
                title: "Running".to_string(),
                lines: Vec::new(),
                tools: super::super::transcript::ToolFace::new(),
                held: String::new(),
                tool_open: None,
                open_tool: None,
                agent_open: None,
                parked: false,
                seeded_from_history: true,
                received_chunk: false,
            },
        );
        assert_eq!(
            resolve_bot_open_target(&bot_id, &runs),
            OpenTarget::Bot {
                bot_id,
                thread_id: Some("job-7".to_string())
            }
        );
        Ok(())
    }
}
