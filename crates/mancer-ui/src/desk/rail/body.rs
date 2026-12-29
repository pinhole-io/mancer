use super::*;

pub(in super::super) fn review_pane_body(
    cx: &mut Context<Desk>,
    reviews: ReviewView<'_>,
) -> impl IntoElement {
    let ReviewView {
        rows,
        open,
        diff,
        error,
    } = reviews;
    let mut pane = div()
        .id("reviews")
        .size_full()
        .min_h(px(0.))
        .bg(cx.theme().sidebar)
        .text_color(cx.theme().foreground)
        .overflow_y_scroll()
        .p_2()
        .flex()
        .flex_col()
        .gap_2();
    if rows.is_empty() && error.is_empty() {
        return pane.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("No reviews."),
        );
    }
    if rows.is_empty() && !error.is_empty() {
        return pane.child(Alert::error("reviews-error", error.to_string()));
    }
    for review in rows {
        let id = review.id.clone();
        let title: SharedString = review.branch.clone().into();
        let row_id: SharedString = format!("review-{id}").into();
        let is_open = open == Some(review.id.as_str());
        let mut item = div().w_full().flex().flex_col().gap_1().child(
            ListItem::new(row_id)
                .cursor_pointer()
                .selected(is_open)
                .on_click(cx.listener(move |desk, _, _, cx| {
                    desk.show_review(id.clone(), cx);
                    cx.notify();
                }))
                .child(
                    div()
                        .w_full()
                        .min_w(px(0.))
                        .text_xs()
                        .truncate()
                        .child(title),
                ),
        );
        if is_open {
            let accept_id = review.id.clone();
            let toss_id = review.id.clone();
            let attach_branch = review.branch.clone();
            let pr_url = review.pr_url.clone();
            let _ = diff;
            if !error.is_empty() {
                item = item.child(Alert::error(
                    SharedString::from(format!("review-err-{}", review.id)),
                    error.to_string(),
                ));
            }
            item = item.child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        button(SharedString::from(format!("accept-{}", review.id)))
                            .label("Open pull request")
                            .xsmall()
                            .success()
                            .on_click(cx.listener(move |desk, _, _, cx| {
                                desk.accept_review(accept_id.clone());
                                cx.notify();
                            })),
                    )
                    .child(
                        button(SharedString::from(format!("toss-{}", review.id)))
                            .label("Toss")
                            .xsmall()
                            .danger()
                            .on_click(cx.listener(move |desk, _, _, cx| {
                                desk.toss_review(toss_id.clone());
                                cx.notify();
                            })),
                    )
                    .child(
                        button(SharedString::from(format!("attach-{}", review.id)))
                            .label("New thread")
                            .xsmall()
                            .ghost()
                            .on_click(cx.listener(move |desk, _, _, cx| {
                                desk.attach_review_thread(attach_branch.clone());
                                cx.notify();
                            })),
                    ),
            );
            if !pr_url.is_empty() {
                item = item.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(pr_url),
                );
            }
        }
        pane = pane.child(item);
    }
    pane
}

pub(in super::super) fn review_diff_body(id: &str, text: &str, cx: &gpui::App) -> AnyElement {
    let mut body = div()
        .id(SharedString::from(format!("review-diff-{id}")))
        .size_full()
        .min_h(px(0.))
        .overflow_y_scroll()
        .px_3()
        .py_2()
        .rounded(cx.theme().radius)
        .bg(cx.theme().secondary)
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .flex()
        .flex_col();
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

pub(in super::super) fn job_pane_body(
    cx: &mut Context<Desk>,
    jobs: JobView<'_>,
) -> impl IntoElement {
    let JobView { rows } = jobs;
    let mut pane = div()
        .id("jobs")
        .size_full()
        .min_h(px(0.))
        .bg(cx.theme().sidebar)
        .text_color(cx.theme().foreground)
        .overflow_y_scroll()
        .p_2()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_xs()
                        .font_semibold()
                        .text_color(cx.theme().muted_foreground)
                        .child("Jobs"),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(button("job-runs").label("Runs").xsmall().ghost().on_click(
                            cx.listener(|desk, _, window, cx| {
                                desk.open_runs(window, cx);
                                cx.notify();
                            }),
                        ))
                        .child(
                            icon_button("job-new")
                                .icon(IconName::Plus)
                                .xsmall()
                                .ghost()
                                .on_click(cx.listener(|desk, _, window, cx| {
                                    desk.open_job_form(None, window, cx);
                                    cx.notify();
                                })),
                        ),
                ),
        );
    if rows.is_empty() {
        return pane.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("No jobs."),
        );
    }
    for job in rows {
        let id = job.id.clone();
        let run_id = id.clone();
        let pause_id = id.clone();
        let session = job.session.clone();
        let job_agent = job.agent.clone();
        let title: SharedString = job.name.clone().into();
        let when: SharedString = format!("{} · {}", job.when, job.next).into();
        let pause_icon = if job.paused {
            IconName::Play
        } else {
            IconName::Pause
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
            .child(
                icon_button(SharedString::from(format!("job-run-{id}")))
                    .icon(IconName::Play)
                    .xsmall()
                    .ghost()
                    .on_click(cx.listener(move |desk, _, _, cx| {
                        desk.run_job(run_id.clone());
                        cx.notify();
                    })),
            )
            .child(
                icon_button(SharedString::from(format!("job-pause-{id}")))
                    .icon(pause_icon)
                    .xsmall()
                    .ghost()
                    .on_click(cx.listener(move |desk, _, _, cx| {
                        if paused {
                            desk.resume_job(pause_id.clone());
                        } else {
                            desk.pause_job(pause_id.clone());
                        }
                        cx.notify();
                    })),
            );
        if managed {
            marks = marks
                .child(
                    icon_button(SharedString::from(format!("job-edit-{id}")))
                        .icon(Icon::from(gpui_kit::assets::IconName::Pencil))
                        .xsmall()
                        .ghost()
                        .on_click(cx.listener(move |desk, _, window, cx| {
                            desk.open_job_form(Some(&edit_job), window, cx);
                            cx.notify();
                        })),
                )
                .child(
                    icon_button(SharedString::from(format!("job-remove-{id}")))
                        .icon(IconName::Close)
                        .xsmall()
                        .danger()
                        .ghost()
                        .on_click(cx.listener(move |desk, _, _, cx| {
                            desk.remove_job(remove_id.clone());
                            cx.notify();
                        })),
                );
        }
        let mut item = div().w_full().flex().flex_col().child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .min_w(px(0.))
                .py(px(1.))
                .text_xs()
                .child(div().flex_1().min_w(px(0.)).truncate().child(title))
                .child(
                    div()
                        .flex_none()
                        .max_w(px(88.))
                        .truncate()
                        .text_color(cx.theme().muted_foreground)
                        .child(when),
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
            item = item.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(tags.join(" · ")),
            );
        }
        if job.owner == "agent" {
            let label: SharedString = if job.created_by.is_empty() {
                "agent".into()
            } else {
                job.created_by.clone().into()
            };
            item = item.child(
                div().pt(px(2.)).flex().child(
                    div()
                        .id(SharedString::from(format!("job-badge-{id}")))
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |desk, _, _, cx| {
                                if !session.is_empty() {
                                    desk.open_job_session(&job_agent, &session);
                                }
                                cx.notify();
                            }),
                        )
                        .child(Tag::secondary().small().child(label)),
                ),
            );
        }
        if !job.last_result.is_empty() {
            let result: SharedString = job.last_result.clone().into();
            item = item.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(result),
            );
        }
        pane = pane.child(item);
    }
    pane
}
