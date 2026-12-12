//! Job form (with target and worktree controls) and the run list.

use crate::control::{button, menu_rows, string_rows};
use gpui::{Div, Entity, MouseButton, SharedString, Window, div, prelude::*, px};
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::{DialogClose, DialogFooter};
use gpui_kit::component::form::{Field, v_form};
use gpui_kit::component::input::{Input, Textarea};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::time_field::TimeField;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, StyledExt as _};
use mancer_protocol::{AgentConfig, BotSummary, JobRun, valid_job_target};

use super::Desk;
use super::*;

fn form_menu<W>(
    id: &'static str,
    rows: Vec<(String, String)>,
    current: &str,
    scrollable: bool,
    desk: Entity<Desk>,
    write: W,
) -> impl IntoElement
where
    W: Fn(&mut JobForm, String) + 'static,
{
    let options = string_rows(rows);
    let label = options
        .iter()
        .find(|(value, _)| value.as_ref() == current)
        .map(|(_, label)| label.clone())
        .unwrap_or_else(|| SharedString::from(current));
    let current = SharedString::from(current);
    let write = std::rc::Rc::new(write);
    button(id)
        .label(label)
        .dropdown_caret(true)
        .outline()
        .small()
        .w_full()
        .justify_start()
        .dropdown_menu(move |menu, _, _| {
            let desk = desk.clone();
            let write = write.clone();
            menu_rows(
                menu,
                &options,
                current.as_ref(),
                scrollable,
                move |value, _, cx| {
                    let write = write.clone();
                    let value = value.to_string();
                    desk.update(cx, move |desk, cx| {
                        if let Some(form) = desk.schedule.job_form.as_mut() {
                            write(form, value);
                        }
                        cx.notify();
                    });
                },
            )
        })
}

fn meta_label(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

pub(super) fn open_runs_dialog(desk: Entity<Desk>, window: &mut Window, cx: &mut App) {
    window.open_dialog(cx, move |dialog, _, cx| {
        let runs = desk.read(cx).schedule.runs.clone();
        let desk_for_pick = desk.clone();
        let mut list = div()
            .id("job-runs-list")
            .max_h(px(440.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_3();

        if runs.is_empty() {
            list = list.child(meta_label("No runs.", cx));
        }
        for (index, run) in runs.iter().enumerate() {
            let name: SharedString = run.name.clone().into();
            let at: SharedString = if run.agent.is_empty() || run.agent == "mine" {
                run.at.clone().into()
            } else {
                format!("{} · {}", run.agent, run.at).into()
            };
            let run_open = run.clone();
            let desk_click = desk_for_pick.clone();
            list = list.child(
                div()
                    .id(SharedString::from(format!("run-open-{index}")))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .cursor_pointer()
                    .p_2()
                    .rounded(cx.theme().radius)
                    .hover(|row| row.bg(cx.theme().list_hover))
                    .active(|row| row.bg(cx.theme().list_active))
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        desk_click.update(cx, |desk, cx| {
                            desk.show_run(run_open.clone(), cx);
                            cx.notify();
                        });
                        window.close_dialog(cx);
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_xs()
                            .child(div().text_color(cx.theme().foreground).child(name))
                            .child(div().text_color(cx.theme().muted_foreground).child(at)),
                    )
                    .child(meta_label("Prompt", cx))
                    .child(run_message(index, "prompt", &run.message, cx))
                    .child(run_reply(index, run, cx)),
            );
        }

        dialog.title("Runs").w(px(560.)).child(list).footer(
            DialogFooter::new()
                .child(DialogClose::new().trigger(|button| button.label("Close").ghost())),
        )
    });
}

pub(super) fn open_job_dialog(desk: Entity<Desk>, window: &mut Window, cx: &mut App) {
    window.open_dialog(cx, move |dialog, _, _| {
        let desk_for_body = desk.clone();
        let desk_for_save = desk.clone();
        let desk_for_close = desk.clone();
        dialog
            .w(px(560.))
            .on_close(move |_, _, cx| {
                desk_for_close.update(cx, |desk, cx| {
                    desk.schedule.job_form = None;
                    cx.notify();
                });
            })
            .title("Schedule Job")
            .content(move |content, _, cx| {
                let (title, body) = desk_for_body.update(cx, |desk, cx| {
                    let Some(form) = desk.schedule.job_form.as_ref() else {
                        return (
                            SharedString::from("Job"),
                            div().child("No job selected.").into_any_element(),
                        );
                    };
                    let heading: SharedString = if form.previous.is_empty() {
                        "New job".into()
                    } else {
                        "Edit job".into()
                    };
                    let fields = &desk.schedule.job_fields;
                    let kind = form.kind;
                    let worktree = form.worktree;
                    let agent = form.agent.clone();
                    let every = form.every.clone();
                    let rate = form.rate.clone();
                    let catch_up = form.catch_up.clone();
                    let overlap = form.overlap.clone();
                    let desk_handle = cx.entity();
                    let job_bots = if desk.features.bots {
                        desk.bots.clone()
                    } else {
                        Vec::new()
                    };
                    let targets = with_current(job_target_choices(&desk.roster, &job_bots), &agent);
                    let kinds = kind_choices();
                    let intervals = with_current(every_choices(), &every);
                    let rates = with_current(rate_choices(), &rate);
                    let catches = catch_choices();
                    let overlaps = overlap_choices();

                    let mut vform = v_form()
                        .columns(2)
                        .small()
                        .child(Field::new().col_span(2).label("Name").child(
                            crate::clipboard::primary_input(
                                fields.name.clone(),
                                Input::new(&fields.name).small(),
                            ),
                        ))
                        .child(Field::new().col_span(2).label("Target").child(form_menu(
                            "job-target",
                            targets,
                            &agent,
                            true,
                            desk_handle.clone(),
                            |form, value| form.agent = value,
                        )))
                        .child(Field::new().label("When").child(form_menu(
                            "job-kind",
                            kinds,
                            kind_value(kind),
                            false,
                            desk_handle.clone(),
                            |form, value| form.kind = kind_from(&value),
                        )));

                    vform = match kind {
                        JobKind::Daily | JobKind::Weekdays => vform.child(
                            Field::new()
                                .label("Time")
                                .child(TimeField::new(&fields.time).small()),
                        ),
                        JobKind::Every => {
                            vform.child(Field::new().label("Interval").child(form_menu(
                                "job-every",
                                intervals,
                                &every,
                                false,
                                desk_handle.clone(),
                                |form, value| form.every = value,
                            )))
                        }
                        JobKind::Hourly => vform.child(
                            Field::new()
                                .label("Schedule")
                                .child(meta_label("Runs each hour.", cx)),
                        ),
                    };

                    let desk_for_check = desk_handle.clone();
                    let body = vform
                        .child(Field::new().col_span(2).label("Rate").child(form_menu(
                            "job-rate",
                            rates,
                            &rate,
                            false,
                            desk_handle.clone(),
                            |form, value| form.rate = value,
                        )))
                        .child(Field::new().label("Catch-up").child(form_menu(
                            "job-catch-up",
                            catches,
                            &catch_up,
                            false,
                            desk_handle.clone(),
                            |form, value| form.catch_up = value,
                        )))
                        .child(Field::new().label("Overlap").child(form_menu(
                            "job-overlap",
                            overlaps,
                            &overlap,
                            false,
                            desk_handle.clone(),
                            |form, value| form.overlap = value,
                        )))
                        .child(Field::new().col_span(2).label("Project").child(
                            crate::clipboard::primary_input(
                                fields.project.clone(),
                                Input::new(&fields.project).small(),
                            ),
                        ))
                        .child(
                            Field::new().col_span(2).child(
                                Checkbox::new("job-worktree")
                                    .checked(worktree)
                                    .label("Run in isolated git worktree")
                                    .cursor_pointer()
                                    .on_click(move |_, _, cx| {
                                        desk_for_check.update(cx, |desk, cx| {
                                            desk.toggle_job_worktree();
                                            cx.notify();
                                        });
                                    }),
                            ),
                        )
                        .child(Field::new().col_span(2).label("Prompt").child(
                            crate::clipboard::primary_input(
                                fields.prompt.clone(),
                                Textarea::new(&fields.prompt).small(),
                            ),
                        ));

                    (
                        heading,
                        div()
                            .id("job-form-scroll")
                            .max_h(px(480.))
                            .overflow_y_scroll()
                            .pr_1()
                            .child(body)
                            .into_any_element(),
                    )
                });
                content
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .pb_2()
                            .text_color(cx.theme().foreground)
                            .child(title),
                    )
                    .child(body)
            })
            .footer(
                DialogFooter::new()
                    .child(DialogClose::new().trigger(|button| button.label("Close").ghost()))
                    .child(
                        button("job-save")
                            .label("Save")
                            .primary()
                            .on_click(move |_, _, cx| {
                                desk_for_save.update(cx, |desk, cx| {
                                    desk.save_job(cx);
                                    cx.notify();
                                });
                            }),
                    ),
            )
    });
}

pub(super) fn run_reply(index: usize, run: &JobRun, cx: &App) -> impl IntoElement {
    if !run.done {
        return meta_label("Running.", cx).into_any_element();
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
        .child(meta_label("Response", cx))
        .child(run_message(index, "reply", text, cx))
        .into_any_element()
}

pub(super) fn run_message(
    index: usize,
    kind: &'static str,
    text: &str,
    cx: &App,
) -> impl IntoElement {
    let lines: Vec<&str> = if text.is_empty() {
        vec!["ok"]
    } else {
        text.lines().collect()
    };
    let mut body = div()
        .w_full()
        .min_w(px(0.))
        .p_2()
        .rounded(cx.theme().radius)
        .bg(cx.theme().secondary)
        .border_1()
        .border_color(cx.theme().border)
        .text_xs()
        .text_color(cx.theme().foreground)
        .flex()
        .flex_col();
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

pub(super) fn kind_value(kind: JobKind) -> &'static str {
    match kind {
        JobKind::Daily => "daily",
        JobKind::Weekdays => "weekdays",
        JobKind::Hourly => "hourly",
        JobKind::Every => "every",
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
