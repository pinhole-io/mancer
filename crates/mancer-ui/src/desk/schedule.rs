//! Job form (with target and worktree controls) and the run list.

use gpui::{Context, MouseButton, ScrollHandle, SharedString, deferred, div, prelude::*, px};
use mancer_protocol::{AgentConfig, BotSummary, JobRun, valid_job_target};

use crate::style;

use super::Desk;
use super::*;

pub(super) fn runs_modal(cx: &mut Context<Desk>, runs: &[JobRun]) -> impl IntoElement {
    let mut list = div().flex().flex_col().gap_3();
    if runs.is_empty() {
        list = list.child(style::meta("No runs."));
    }
    for (index, run) in runs.iter().enumerate() {
        let name: SharedString = run.name.clone().into();
        let at: SharedString = if run.agent.is_empty() || run.agent == "mine" {
            run.at.clone().into()
        } else {
            format!("{} · {}", run.agent, run.at).into()
        };
        let agent_spec = run.agent.clone();
        let thread = run.thread.clone();
        let prompt = run.message.clone();
        let response = run.response.clone();
        let done = run.done;
        let title = run.name.clone();
        list = list.child(
            div()
                .id(SharedString::from(format!("run-open-{index}")))
                .flex()
                .flex_col()
                .gap_1()
                .cursor_pointer()
                .p_2()
                .rounded(px(8.))
                .hover(|row| row.bg(style::row_hover()))
                .active(|row| row.bg(style::row_pressed()))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |desk, _, _, cx| {
                        desk.show_run(
                            agent_spec.clone(),
                            thread.clone(),
                            title.clone(),
                            prompt.clone(),
                            response.clone(),
                            done,
                        );
                        cx.stop_propagation();
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_xs()
                        .child(style::line_ink(name))
                        .child(style::line_ink(at).text_color(style::muted())),
                )
                .child(style::meta("Prompt"))
                .child(run_message(index, "prompt", &run.message))
                .child(run_reply(index, run)),
        );
    }
    style::scrim("job-runs-modal")
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|desk, _, _, cx| {
                desk.close_runs();
                cx.notify();
            }),
        )
        .child(
            style::dialog("job-runs-card")
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                .child(style::title("Runs"))
                .child(list),
        )
}

pub(super) fn run_reply(index: usize, run: &JobRun) -> impl IntoElement {
    if !run.done {
        return style::meta("Running.").into_any_element();
    }
    let text = if run.response.is_empty() {
        "No response."
    } else {
        run.response.as_str()
    };
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(style::meta("Response"))
        .child(run_message(index, "reply", text))
        .into_any_element()
}

pub(super) fn run_message(index: usize, kind: &'static str, text: &str) -> impl IntoElement {
    let lines: Vec<&str> = if text.is_empty() {
        vec!["ok"]
    } else {
        text.lines().collect()
    };
    let mut body = style::code_well().text_xs();
    for (line_index, line) in lines.into_iter().enumerate() {
        let shown = if line.is_empty() {
            " ".to_string()
        } else {
            line.to_string()
        };
        body = body.child(
            div()
                .id(SharedString::from(format!(
                    "run-{kind}-{index}-{line_index}"
                )))
                .child(shown),
        );
    }
    body
}

pub(super) fn job_modal(
    cx: &mut Context<Desk>,
    form: &JobForm,
    fields: &JobFields,
    roster: &[AgentConfig],
    bots: &[BotSummary],
) -> impl IntoElement {
    let title: SharedString = if form.previous.is_empty() {
        "New job".into()
    } else {
        "Edit job".into()
    };
    let targets = with_current(job_target_choices(roster, bots), &form.agent);
    style::scrim("job-modal")
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|desk, _, _, cx| {
                desk.close_job_form();
                cx.notify();
            }),
        )
        .child(
            style::dialog("job-modal-card")
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(style::title(title))
                .child(job_form(cx, form, fields, targets)),
        )
}

pub(super) fn job_form(
    cx: &mut Context<Desk>,
    form: &JobForm,
    fields: &JobFields,
    targets: Vec<(String, String)>,
) -> impl IntoElement {
    let target_label = choice_label(&targets, &form.agent);
    let mut body = div()
        .flex()
        .flex_col()
        .gap_2()
        .child(style::meta("Name"))
        .child(fields.name.clone())
        .child(style::meta("Target"))
        .child(job_select(
            cx,
            "job-target",
            JobMenu::Target,
            form.menu == JobMenu::Target,
            target_label,
            targets,
        ))
        .child(style::meta("When"))
        .child(job_select(
            cx,
            "job-kind",
            JobMenu::Kind,
            form.menu == JobMenu::Kind,
            kind_label(form.kind).to_string(),
            kind_choices(),
        ));
    body = match form.kind {
        JobKind::Daily | JobKind::Weekdays => body
            .child(style::meta("Time"))
            .child(time_picker(cx, form, fields)),
        JobKind::Every => body.child(style::meta("Interval")).child(job_select(
            cx,
            "job-every",
            JobMenu::Every,
            form.menu == JobMenu::Every,
            choice_label(&every_choices(), &form.every),
            with_current(every_choices(), &form.every),
        )),
        JobKind::Hourly => body.child(style::meta("Runs each hour.")),
    };
    body.child(style::meta("Rate"))
        .child(job_select(
            cx,
            "job-rate",
            JobMenu::Rate,
            form.menu == JobMenu::Rate,
            choice_label(&rate_choices(), &form.rate),
            with_current(rate_choices(), &form.rate),
        ))
        .child(
            div()
                .flex()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(style::meta("Catch-up"))
                        .child(job_select(
                            cx,
                            "job-catch-up",
                            JobMenu::CatchUp,
                            form.menu == JobMenu::CatchUp,
                            choice_label(&catch_choices(), &form.catch_up),
                            catch_choices(),
                        )),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(style::meta("Overlap"))
                        .child(job_select(
                            cx,
                            "job-overlap",
                            JobMenu::Overlap,
                            form.menu == JobMenu::Overlap,
                            choice_label(&overlap_choices(), &form.overlap),
                            overlap_choices(),
                        )),
                ),
        )
        .child(style::meta("Project"))
        .child(fields.project.clone())
        .child(worktree_checkbox(cx, form.worktree))
        .child(style::meta("Prompt"))
        .child(fields.prompt.clone())
        .child(
            div()
                .flex()
                .gap_2()
                .child(style::button(
                    "job-save",
                    "Save",
                    style::Tone::Primary,
                    cx.listener(|desk, _, _, cx| {
                        desk.save_job(cx);
                        cx.notify();
                    }),
                ))
                .child(style::button(
                    "job-close",
                    "Close",
                    style::Tone::Ghost,
                    cx.listener(|desk, _, _, cx| {
                        desk.close_job_form();
                        cx.notify();
                    }),
                )),
        )
}

fn worktree_checkbox(cx: &mut Context<Desk>, checked: bool) -> impl IntoElement {
    let box_edge = if checked {
        style::focus_border()
    } else {
        style::border()
    };
    let box_bg = if checked {
        style::selected()
    } else {
        style::raised()
    };
    let mark: SharedString = if checked { "✓".into() } else { " ".into() };
    style::hover_row("job-worktree")
        .flex()
        .items_center()
        .gap_2()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|desk, _, _, cx| {
                desk.toggle_job_worktree();
                cx.notify();
            }),
        )
        .child(
            div()
                .w(px(16.))
                .h(px(16.))
                .rounded(px(4.))
                .border_1()
                .border_color(box_edge)
                .bg(box_bg)
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .text_color(style::text())
                .child(mark),
        )
        .child(
            style::line_ink("Run in isolated git worktree")
                .text_xs()
                .text_color(style::text()),
        )
}

pub(super) fn job_target_choices(
    roster: &[AgentConfig],
    bots: &[BotSummary],
) -> Vec<(String, String)> {
    let mut choices = vec![
        ("mine".to_string(), "Mine (default)".to_string()),
        ("chief".to_string(), "Chief".to_string()),
    ];
    for agent in roster {
        if valid_job_target(&agent.name) && !choices.iter().any(|(value, _)| value == &agent.name) {
            choices.push((agent.name.clone(), format!("Agent: {}", agent.name)));
        }
    }
    for bot in bots {
        let value = format!("bot:{}", bot.config.id);
        let label = if bot.config.name.is_empty() {
            format!("Bot: {}", bot.config.id)
        } else {
            format!("Bot: {} ({})", bot.config.name, bot.config.id)
        };
        if valid_job_target(&value) {
            choices.push((value, label));
        }
    }
    choices
}

pub(super) fn job_select(
    cx: &mut Context<Desk>,
    id: &'static str,
    menu: JobMenu,
    open: bool,
    shown: String,
    choices: Vec<(String, String)>,
) -> impl IntoElement {
    let shown: SharedString = shown.into();
    let mut field = div().relative().child(style::select_face(
        id,
        shown,
        open,
        cx.listener(move |desk, _, _, cx| {
            desk.toggle_job_menu(menu);
            cx.notify();
        }),
    ));
    if open {
        let mut list = div()
            .id(SharedString::from(format!("{id}-list")))
            .max_h(px(160.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .p_1()
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation());
        for (value, label) in choices {
            let picked = value.clone();
            list = list.child(div().flex_shrink_0().child(style::menu_row(
                SharedString::from(format!("{id}-{value}")),
                label.into(),
                cx.listener(move |desk, _, _, cx| {
                    desk.pick_menu(menu, picked.clone());
                    cx.notify();
                }),
            )));
        }
        field = field.child(float_under(list));
    }
    field
}

pub(super) fn time_picker(
    cx: &mut Context<Desk>,
    form: &JobForm,
    fields: &JobFields,
) -> impl IntoElement {
    let shown: SharedString = format!("{:02}:{:02}", form.hour, form.minute).into();
    let open = form.menu == JobMenu::Time;
    let mut field = div().relative().child(style::select_face(
        "job-time",
        shown,
        open,
        cx.listener(|desk, _, _, cx| {
            desk.toggle_job_menu(JobMenu::Time);
            cx.notify();
        }),
    ));
    if open {
        field = field.child(float_under(
            div()
                .flex()
                .child(clock_column(
                    cx,
                    "job-hour",
                    "Hour",
                    form.hour,
                    24,
                    true,
                    &fields.hour_scroll,
                ))
                .child(clock_column(
                    cx,
                    "job-minute",
                    "Minute",
                    form.minute,
                    60,
                    false,
                    &fields.minute_scroll,
                )),
        ));
    }
    field
}

pub(super) fn float_under(child: impl IntoElement) -> impl IntoElement {
    deferred(
        style::popover()
            .occlude()
            .absolute()
            .top(px(40.))
            .left(px(0.))
            .right(px(0.))
            .child(child),
    )
}

pub(super) fn clock_column(
    cx: &mut Context<Desk>,
    id: &'static str,
    title: &'static str,
    selected: u8,
    count: u8,
    hour: bool,
    scroll: &ScrollHandle,
) -> impl IntoElement {
    let mut list = div()
        .id(id)
        .h(px(140.))
        .min_h(px(140.))
        .max_h(px(140.))
        .flex_shrink_0()
        .overflow_y_scroll()
        .track_scroll(scroll)
        .flex()
        .flex_col()
        .p_1()
        .on_scroll_wheel(|_, _, cx| cx.stop_propagation());
    for value in 0..count {
        let label: SharedString = format!("{value:02}").into();
        let row_id: SharedString = format!("{id}-{value}").into();
        list = list.child(style::option_row(
            row_id,
            label,
            value == selected,
            cx.listener(move |desk, _, _, cx| {
                desk.set_clock(hour, value);
                cx.notify();
            }),
        ));
    }
    let mut column = div()
        .flex_1()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .child(style::meta(title))
        .child(list);
    if !hour {
        column = column.border_l_1().border_color(style::border());
    }
    column
}

pub(super) struct ClockPick {
    pub(super) kind: JobKind,
    pub(super) hour: u8,
    pub(super) minute: u8,
    pub(super) every: String,
}

pub(super) fn clock_from(when: &str) -> ClockPick {
    match mancer_protocol::read_schedule_label(when) {
        mancer_protocol::ScheduleLabel::Daily { hour, minute } => ClockPick {
            kind: JobKind::Daily,
            hour,
            minute,
            every: "900s".to_string(),
        },
        mancer_protocol::ScheduleLabel::Weekdays { hour, minute } => ClockPick {
            kind: JobKind::Weekdays,
            hour,
            minute,
            every: "900s".to_string(),
        },
        mancer_protocol::ScheduleLabel::Hourly => ClockPick {
            kind: JobKind::Hourly,
            hour: 8,
            minute: 0,
            every: "900s".to_string(),
        },
        mancer_protocol::ScheduleLabel::Every { every } => ClockPick {
            kind: JobKind::Every,
            hour: 8,
            minute: 0,
            every,
        },
        mancer_protocol::ScheduleLabel::Other => ClockPick {
            kind: JobKind::Daily,
            hour: 8,
            minute: 0,
            every: "900s".to_string(),
        },
    }
}

pub(super) fn when_text(form: &JobForm) -> String {
    match form.kind {
        JobKind::Daily => mancer_protocol::daily_label(form.hour, form.minute),
        JobKind::Weekdays => mancer_protocol::weekdays_label(form.hour, form.minute),
        JobKind::Hourly => mancer_protocol::hourly_label().to_string(),
        JobKind::Every => mancer_protocol::every_label(&form.every),
    }
}

pub(super) fn kind_label(kind: JobKind) -> &'static str {
    match kind {
        JobKind::Daily => "Daily",
        JobKind::Weekdays => "Weekdays",
        JobKind::Hourly => "Hourly",
        JobKind::Every => "Every",
    }
}

pub(super) fn kind_from(value: &str) -> JobKind {
    match value {
        "weekdays" => JobKind::Weekdays,
        "hourly" => JobKind::Hourly,
        "every" => JobKind::Every,
        _ => JobKind::Daily,
    }
}

pub(super) fn kind_choices() -> Vec<(String, String)> {
    vec![
        ("daily".to_string(), "Daily".to_string()),
        ("weekdays".to_string(), "Weekdays".to_string()),
        ("hourly".to_string(), "Hourly".to_string()),
        ("every".to_string(), "Every".to_string()),
    ]
}

pub(super) fn every_choices() -> Vec<(String, String)> {
    vec![
        ("60s".to_string(), "1 minute".to_string()),
        ("300s".to_string(), "5 minutes".to_string()),
        ("900s".to_string(), "15 minutes".to_string()),
        ("1800s".to_string(), "30 minutes".to_string()),
        ("3600s".to_string(), "1 hour".to_string()),
        ("7200s".to_string(), "2 hours".to_string()),
        ("21600s".to_string(), "6 hours".to_string()),
        ("43200s".to_string(), "12 hours".to_string()),
        ("86400s".to_string(), "24 hours".to_string()),
    ]
}

pub(super) fn rate_choices() -> Vec<(String, String)> {
    vec![
        ("15s".to_string(), "15 seconds".to_string()),
        ("30s".to_string(), "30 seconds".to_string()),
        ("1m".to_string(), "1 minute".to_string()),
        ("5m".to_string(), "5 minutes".to_string()),
        ("15m".to_string(), "15 minutes".to_string()),
        ("1h".to_string(), "1 hour".to_string()),
    ]
}

pub(super) fn catch_choices() -> Vec<(String, String)> {
    vec![
        ("skip".to_string(), "Skip".to_string()),
        ("once".to_string(), "Once".to_string()),
        ("all".to_string(), "All".to_string()),
    ]
}

pub(super) fn overlap_choices() -> Vec<(String, String)> {
    vec![
        ("skip".to_string(), "Skip".to_string()),
        ("queue".to_string(), "Queue".to_string()),
        ("parallel".to_string(), "Parallel".to_string()),
    ]
}

pub(super) fn with_current(
    mut choices: Vec<(String, String)>,
    current: &str,
) -> Vec<(String, String)> {
    if !current.is_empty() && !choices.iter().any(|(value, _)| value == current) {
        choices.insert(0, (current.to_string(), current.to_string()));
    }
    choices
}

pub(super) fn choice_label(choices: &[(String, String)], current: &str) -> String {
    choices
        .iter()
        .find(|(value, _)| value == current)
        .map(|(_, label)| label.clone())
        .unwrap_or_else(|| current.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mancer_protocol::{BotConfig, BotId, BotPresence, BotVmMode};

    #[test]
    fn a_clock_schedule_keeps_the_picked_time() -> Result<(), String> {
        let clock = clock_from("weekdays 08:15");
        if clock.kind != JobKind::Weekdays || clock.hour != 8 || clock.minute != 15 {
            return Err("weekdays did not keep 08:15".to_string());
        }
        let form = JobForm {
            previous: String::new(),
            kind: clock.kind,
            hour: clock.hour,
            minute: clock.minute,
            every: clock.every,
            rate: "1m".to_string(),
            catch_up: "once".to_string(),
            overlap: "skip".to_string(),
            agent: "chief".to_string(),
            worktree: true,
            menu: JobMenu::Closed,
        };
        let text = when_text(&form);
        if text != "weekdays 08:15" {
            return Err(format!("when was {text}"));
        }
        let every = clock_from("every 900s");
        if every.kind != JobKind::Every || every.every != "900s" {
            return Err("every did not keep 900s".to_string());
        }
        Ok(())
    }

    #[test]
    fn job_target_choices_include_mine_chief_agents_and_bots() -> Result<(), String> {
        let agents = vec![AgentConfig {
            name: "harn".to_string(),
            argv: vec!["harn".to_string()],
            state: "running".to_string(),
            error: String::new(),
        }];
        let bots = vec![BotSummary {
            config: BotConfig {
                id: BotId::new("triage").map_err(|err| err.to_string())?,
                name: "Triage".to_string(),
                role_prompt: String::new(),
                vm_mode: BotVmMode::Coding,
                model: String::new(),
                thinking: String::new(),
                profile_id: None,
                credential_aliases: Vec::new(),
                project: None,
            },
            presence: BotPresence::Idle,
        }];
        let choices = job_target_choices(&agents, &bots);
        let values: Vec<&str> = choices.iter().map(|(value, _)| value.as_str()).collect();
        assert_eq!(values, vec!["mine", "chief", "harn", "bot:triage"]);
        for (value, _) in &choices {
            assert!(valid_job_target(value), "{value} failed valid_job_target");
        }
        Ok(())
    }
}
