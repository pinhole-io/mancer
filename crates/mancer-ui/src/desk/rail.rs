//! Left rail. Chief coordinator, Bots, Threads, Reviews, Jobs, and Services.

use std::collections::{BTreeMap, HashMap};

use gpui::{AnyElement, Context, Entity, MouseButton, SharedString, div, prelude::*, px};
use mancer_protocol::{
    BotId, BotSummary, JobStatus, OpenTarget, PermissionRequest, ReviewRow, ServiceStatus,
    ThreadRow, TurnSource,
};

use crate::composer::Composer;
use crate::mention::short_age;
use crate::style;

use super::bots::{bots_rail_pane, chief_needs_attention, chief_rail_row};
use super::services::service_pane;
use super::*;

pub(super) struct ServiceView<'a> {
    pub(super) rows: &'a [ServiceStatus],
    pub(super) open: Option<&'a str>,
    pub(super) logs: &'a str,
    pub(super) trace: bool,
}

pub(super) struct JobView<'a> {
    pub(super) rows: &'a [JobStatus],
}

pub(super) struct RailSide<'a> {
    pub(super) services: ServiceView<'a>,
    pub(super) reviews: ReviewView<'a>,
    pub(super) jobs: JobView<'a>,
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

pub(super) fn rail(
    cx: &mut Context<Desk>,
    list: RailList<'_>,
    search: Entity<Composer>,
    width: f32,
    side: RailSide<'_>,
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
    } = list;
    let RailSide {
        services,
        reviews,
        jobs,
    } = side;

    let chief_attention = chief_needs_attention(approvals);
    let chief_row = chief_rail_row(cx, chief_selected, chief_working, chief_attention);
    let bots_section = bots_rail_pane(cx, bots, active_bot, approvals, takeovers, runs, phase);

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
        let work = running.then_some(phase);
        thread_list = thread_list.child(style::thread_row(
            &element_id,
            title,
            age,
            selected,
            work,
            cx.listener(move |desk, _, _, cx| {
                desk.open_target(open_target.clone(), open_folder.clone());
                cx.notify();
            }),
            cx.listener(move |desk, _, _, cx| {
                desk.delete_thread(delete_target.clone());
                cx.notify();
            }),
        ));
    }

    let threads = div()
        .flex_1()
        .min_h(px(0.))
        .flex()
        .flex_col()
        .child(
            div()
                .h(style::bar())
                .min_h(style::bar())
                .max_h(style::bar())
                .w_full()
                .flex_shrink_0()
                .flex()
                .items_center()
                .px_3()
                .gap_2()
                .border_b_1()
                .border_color(style::border())
                .child(style::search_mark())
                .child(div().flex_1().min_w(px(0.)).h_full().child(search)),
        )
        .child(thread_list);

    style::pane()
        .w(px(width))
        .flex_shrink_0()
        .h_full()
        .flex()
        .flex_col()
        .child(chief_row)
        .child(bots_section)
        .child(threads)
        .child(review_pane(cx, reviews))
        .child(job_pane(cx, jobs))
        .child(service_pane(cx, services))
}

pub(super) struct ReviewView<'a> {
    pub(super) rows: &'a [ReviewRow],
    pub(super) open: Option<&'a str>,
    pub(super) diff: &'a str,
    pub(super) error: &'a str,
}

pub(super) fn review_pane(cx: &mut Context<Desk>, reviews: ReviewView<'_>) -> impl IntoElement {
    let ReviewView {
        rows,
        open,
        diff,
        error,
    } = reviews;
    let mut pane = style::side_block("reviews")
        .max_h(px(200.))
        .child(style::meta("Review"));
    if rows.is_empty() && error.is_empty() {
        return pane.child(style::meta("No reviews."));
    }
    if rows.is_empty() && !error.is_empty() {
        return pane.child(style::alarm(error.to_string()));
    }
    for review in rows {
        let id = review.id.clone();
        let title: SharedString = review.branch.clone().into();
        let row_id: SharedString = format!("review-{id}").into();
        let mut item = div().w_full().flex().flex_col().gap_1().child(
            style::hover_row(row_id)
                .w_full()
                .min_w(px(0.))
                .text_xs()
                .child(style::line_ink(title).truncate())
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |desk, _, _, cx| {
                        desk.show_review(id.clone());
                        cx.notify();
                    }),
                ),
        );
        if open == Some(review.id.as_str()) {
            let accept_id = review.id.clone();
            let toss_id = review.id.clone();
            item = item.child(review_diff_body(&review.id, diff));
            if !error.is_empty() {
                item = item.child(style::alarm(error.to_string()));
            }
            item = item.child(
                div()
                    .flex()
                    .gap_2()
                    .child(style::text_line(
                        SharedString::from(format!("accept-{}", review.id)),
                        "Accept".into(),
                        cx.listener(move |desk, _, _, cx| {
                            desk.accept_review(accept_id.clone());
                            cx.notify();
                        }),
                    ))
                    .child(style::text_line(
                        SharedString::from(format!("toss-{}", review.id)),
                        "Toss".into(),
                        cx.listener(move |desk, _, _, cx| {
                            desk.toss_review(toss_id.clone());
                            cx.notify();
                        }),
                    )),
            );
        }
        pane = pane.child(item);
    }
    pane
}

pub(super) fn review_diff_body(id: &str, text: &str) -> AnyElement {
    let mut body = style::code_well()
        .id(SharedString::from(format!("review-diff-{id}")))
        .max_h(px(160.))
        .overflow_y_scroll()
        .text_xs()
        .text_color(style::muted());
    if text.is_empty() {
        body = body.child(div().child("(empty)".to_string()));
    } else {
        for (index, line) in text.lines().enumerate() {
            let shown = if line.is_empty() {
                " ".to_string()
            } else {
                line.to_string()
            };
            body = body.child(
                div()
                    .id(SharedString::from(format!("review-line-{id}-{index}")))
                    .child(shown),
            );
        }
    }
    body.into_any_element()
}

pub(super) fn job_pane(cx: &mut Context<Desk>, jobs: JobView<'_>) -> impl IntoElement {
    let JobView { rows } = jobs;
    let mut pane = style::side_block("jobs").max_h(px(200.)).child(
        div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .child(style::meta("Jobs"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(style::text_line(
                        "job-runs".into(),
                        "Runs".into(),
                        cx.listener(|desk, _, _, cx| {
                            desk.open_runs();
                            cx.notify();
                        }),
                    ))
                    .child(style::mark_button(
                        "job-new",
                        "+",
                        false,
                        cx.listener(|desk, _, window, cx| {
                            desk.open_job_form(None, window, cx);
                            cx.notify();
                        }),
                    )),
            ),
    );
    if rows.is_empty() {
        return pane.child(style::meta("No jobs."));
    }
    for job in rows {
        let id = job.id.clone();
        let run_id = id.clone();
        let pause_id = id.clone();
        let session = job.session.clone();
        let job_agent = job.agent.clone();
        let title: SharedString = job.name.clone().into();
        let when: SharedString = format!("{} · {}", job.when, job.next).into();
        let pause_glyph: SharedString = if job.paused {
            "▷".into()
        } else {
            "‖".into()
        };
        let paused = job.paused;
        let managed = job.managed && job.kind == "schedule";
        let edit_job = job.clone();
        let remove_id = id.clone();
        let mut marks = div()
            .flex_none()
            .flex()
            .items_center()
            .gap_1()
            .child(style::mark_button(
                SharedString::from(format!("job-run-{id}")),
                "▶",
                false,
                cx.listener(move |desk, _, _, cx| {
                    desk.run_job(run_id.clone());
                    cx.notify();
                }),
            ));
        marks = marks.child(style::mark_button(
            SharedString::from(format!("job-pause-{id}")),
            pause_glyph,
            false,
            cx.listener(move |desk, _, _, cx| {
                if paused {
                    desk.resume_job(pause_id.clone());
                } else {
                    desk.pause_job(pause_id.clone());
                }
                cx.notify();
            }),
        ));
        if managed {
            marks = marks
                .child(style::mark_button(
                    SharedString::from(format!("job-edit-{id}")),
                    "✎",
                    false,
                    cx.listener(move |desk, _, window, cx| {
                        desk.open_job_form(Some(&edit_job), window, cx);
                        cx.notify();
                    }),
                ))
                .child(style::mark_button(
                    SharedString::from(format!("job-remove-{id}")),
                    "×",
                    true,
                    cx.listener(move |desk, _, _, cx| {
                        desk.remove_job(remove_id.clone());
                        cx.notify();
                    }),
                ));
        }
        let mut item = div().w_full().flex().flex_col().child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .min_w(px(0.))
                .py(px(1.))
                .text_xs()
                .child(style::line_ink(title).flex_1().min_w(px(0.)).truncate())
                .child(
                    style::line_ink(when)
                        .flex_none()
                        .max_w(px(88.))
                        .truncate()
                        .text_color(style::muted()),
                )
                .child(marks),
        );
        if (!job.agent.is_empty() && job.agent != "mine") || job.worktree {
            let mut tags = Vec::new();
            if !job.agent.is_empty() && job.agent != "mine" {
                tags.push(job.agent.clone());
            }
            if job.worktree {
                tags.push("worktree".to_string());
            }
            item = item.child(style::meta(tags.join(" · ")));
        }
        if job.owner == "agent" {
            let label: SharedString = if job.created_by.is_empty() {
                "agent".into()
            } else {
                job.created_by.clone().into()
            };
            item = item.child(style::badge(
                SharedString::from(format!("job-badge-{id}")),
                label,
                cx.listener(move |desk, _, _, cx| {
                    if !session.is_empty() {
                        desk.open_job_session(&job_agent, &session);
                    }
                    cx.notify();
                }),
            ));
        }
        if !job.last_result.is_empty() {
            let result: SharedString = job.last_result.clone().into();
            item = item.child(style::meta(result));
        }
        pane = pane.child(item);
    }
    pane
}

pub(super) fn resize_handle() -> impl IntoElement {
    style::resize_bar().on_drag(RailDrag, |_: &RailDrag, _, _, cx| cx.new(|_| DragGhost))
}
