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

mod background;
mod bot;
mod card;
mod rail;

pub(super) use background::background_attention_banners;
pub(super) use bot::{bot_header_bar, resolve_bot_open_target};
pub(super) use card::{MAIN_THREAD_ID, focused_approval_cards, focused_question_cards};
pub(super) use rail::{bots_rail_pane, chief_rail_row};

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

#[cfg(test)]
mod tests;
