//! Left rail. Chief coordinator, Bots, Threads, Reviews, Jobs, and Services.

use crate::control::{button, icon_button};
use std::collections::{BTreeMap, HashMap};

use gpui::{
    Anchor, AnyElement, Context, Entity, Focusable as _, MouseButton, SharedString, div,
    prelude::*, px,
};
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use mancer_protocol::{
    BotId, BotSummary, JobStatus, OpenTarget, PermissionRequest, ReviewRow, ServiceStatus,
    ThreadRow, TurnSource,
};

use crate::mention::short_age;

use super::bots::{bots_rail_pane, chief_needs_attention, chief_rail_row};
use super::*;

mod body;

pub(super) use body::{job_pane_body, review_diff_body, review_pane_body};

pub(super) struct ServiceView<'a> {
    pub(super) rows: &'a [ServiceStatus],
    pub(super) open: Option<&'a str>,
    pub(super) logs: &'a str,
    pub(super) trace: bool,
}

pub(super) struct JobView<'a> {
    pub(super) rows: &'a [JobStatus],
}

pub(super) struct RailList<'a> {
    pub(super) rows: &'a [ThreadRow],
    pub(super) active_target: Option<&'a TurnSource>,
    pub(super) active_bot: Option<&'a BotId>,
    pub(super) chief_selected: bool,
    pub(super) chief_working: Option<u8>,
    pub(super) bots: &'a [BotSummary],
    pub(super) runs: &'a HashMap<TurnSource, ActiveRun>,
    pub(super) approvals: &'a BTreeMap<ApprovalKey, PermissionRequest>,
    pub(super) takeovers: &'a BTreeMap<BotId, TakeoverState>,
    pub(super) phase: u8,
    pub(super) show_bots: bool,
}

pub(super) fn target_short_label(target: &TurnSource) -> String {
    match target {
        TurnSource::Agent { agent, .. } => agent.clone(),
        TurnSource::Bot { bot_id, .. } => format!("bot:{bot_id}"),
        TurnSource::Chief { .. } => "chief".to_string(),
    }
}

pub(super) fn target_element_key(target: &TurnSource) -> String {
    match target {
        TurnSource::Agent { agent, thread_id } => format!("agent:{agent}:{thread_id}"),
        TurnSource::Bot { bot_id, thread_id } => format!("bot:{bot_id}:{thread_id}"),
        TurnSource::Chief { thread_id } => format!("chief:{thread_id}"),
    }
}

pub(super) fn threads_panel_body(
    cx: &mut Context<Desk>,
    list: RailList<'_>,
    search: Entity<InputState>,
    choices: &[NewChatChoice],
) -> impl IntoElement {
    let RailList {
        rows,
        active_target,
        active_bot,
        chief_selected,
        chief_working,
        bots,
        runs,
        approvals,
        takeovers,
        phase,
        show_bots,
    } = list;

    let chief_attention = chief_needs_attention(approvals);
    let chief_row = chief_rail_row(cx, chief_selected, chief_working, chief_attention);

    let mut thread_list = div()
        .id("threads")
        .flex_1()
        .min_h(px(0.))
        .overflow_y_scroll()
        .flex()
        .flex_col();

    for row in rows {
        let open_target = OpenTarget::from(row.target.clone());
        let open_folder = row.folder.clone();
        let delete_target = row.target.clone();
        let selected = active_target == Some(&row.target);
        let title: SharedString = row.title.clone().into();
        let waiting_approval = approvals
            .values()
            .any(|req| req.source.as_turn_source().as_ref() == Some(&row.target));
        let running = runs.contains_key(&row.target) && !waiting_approval;
        let who = target_short_label(&row.target);
        let age_part = short_age(&row.updated_at);
        let age: SharedString = if waiting_approval {
            format!("! {who}  {age_part}").into()
        } else {
            format!("{who}  {age_part}").into()
        };
        let element_id = target_element_key(&row.target);
        let row_id: SharedString = format!("row-{element_id}").into();
        let open_id: SharedString = format!("open-{element_id}").into();
        let delete_id: SharedString = format!("delete-{element_id}").into();
        let edge = if selected {
            cx.theme().ring
        } else {
            gpui::transparent_black()
        };
        let bg = if selected {
            cx.theme().list_active
        } else {
            cx.theme().sidebar
        };
        thread_list = thread_list.child(
            div()
                .id(row_id)
                .w_full()
                .h(px(34.))
                .flex()
                .items_center()
                .gap_1()
                .pl_2()
                .pr_1()
                .border_l_2()
                .border_color(edge)
                .bg(bg)
                .hover(|row| row.bg(cx.theme().list_hover))
                .child(
                    div()
                        .id(open_id)
                        .flex_1()
                        .min_w(px(0.))
                        .h_full()
                        .flex()
                        .items_center()
                        .gap_2()
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |desk, _, _, cx| {
                                desk.open_target(open_target.clone(), open_folder.clone());
                                cx.notify();
                            }),
                        )
                        .when(running, |row| row.child(Spinner::new().xsmall()))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .text_sm()
                                .text_color(cx.theme().foreground)
                                .truncate()
                                .child(title),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(age),
                        ),
                )
                .child(
                    icon_button(delete_id)
                        .icon(IconName::Close)
                        .xsmall()
                        .ghost()
                        .on_click(cx.listener(move |desk, _, _, cx| {
                            desk.delete_thread(delete_target.clone());
                            cx.notify();
                        })),
                ),
        );
    }

    if rows.is_empty() {
        let has_query = !search.read(cx).value().trim().is_empty();
        thread_list = thread_list.child(
            div()
                .px_3()
                .py_2()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(if has_query {
                    "No matching threads."
                } else {
                    "No threads yet."
                }),
        );
    }

    let threads_title: SharedString = if rows.is_empty() {
        "Threads".into()
    } else {
        format!("Threads ({})", rows.len()).into()
    };

    let threads = div()
        .flex_1()
        .min_h(px(0.))
        .flex()
        .flex_col()
        .child(
            v_flex()
                .w_full()
                .gap_1p5()
                .px_2()
                .pt_2()
                .pb_1p5()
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
                                .child(threads_title),
                        )
                        .child(new_thread_menu(choices, cx)),
                )
                .child(crate::clipboard::primary_input(
                    search.clone(),
                    Input::new(&search)
                        .small()
                        .prefix(Icon::new(IconName::Search).small())
                        .cleanable(true),
                )),
        )
        .child(thread_list);

    div()
        .size_full()
        .bg(cx.theme().sidebar)
        .flex()
        .flex_col()
        .child(chief_row)
        .when(show_bots, |column| {
            column.child(bots_rail_pane(
                cx, bots, active_bot, approvals, takeovers, runs, phase,
            ))
        })
        .child(threads)
}

fn new_thread_menu(choices: &[NewChatChoice], cx: &mut Context<Desk>) -> impl IntoElement {
    let choices = choices.to_vec();
    let desk_handle = cx.entity();
    button("thread-new")
        .icon(IconName::Plus)
        .label("New")
        .dropdown_caret(true)
        .xsmall()
        .ghost()
        .tooltip("Start a new thread")
        .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
            if choices.is_empty() {
                menu = menu.item(PopupMenuItem::new("No targets saved").disabled(true));
            } else {
                for choice in choices.clone() {
                    let desk = desk_handle.clone();
                    let label: SharedString = choice.menu_label().into();
                    menu = menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                        desk.update(cx, |desk, cx| {
                            desk.choose_new_chat(choice.clone(), window, cx);
                            desk.composer.focus_handle(cx).focus(window, cx);
                            cx.notify();
                        });
                    }));
                }
            }
            menu
        })
}

pub(super) struct ReviewView<'a> {
    pub(super) rows: &'a [ReviewRow],
    pub(super) open: Option<&'a str>,
    pub(super) diff: &'a str,
    pub(super) error: &'a str,
}
