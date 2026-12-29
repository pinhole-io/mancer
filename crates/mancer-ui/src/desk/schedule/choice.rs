use super::*;

pub(in super::super) fn run_message(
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

pub(in super::super) fn job_target_choices(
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

pub(in super::super) struct ClockPick {
    pub(in super::super) kind: JobKind,
    pub(in super::super) hour: u8,
    pub(in super::super) minute: u8,
    pub(in super::super) every: String,
}

pub(in super::super) fn clock_from(when: &str) -> ClockPick {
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

pub(in super::super) fn when_text(form: &JobForm) -> String {
    match form.kind {
        JobKind::Daily => mancer_protocol::daily_label(form.hour, form.minute),
        JobKind::Weekdays => mancer_protocol::weekdays_label(form.hour, form.minute),
        JobKind::Hourly => mancer_protocol::hourly_label().to_string(),
        JobKind::Every => mancer_protocol::every_label(&form.every),
    }
}

pub(in super::super) fn kind_value(kind: JobKind) -> &'static str {
    match kind {
        JobKind::Daily => "daily",
        JobKind::Weekdays => "weekdays",
        JobKind::Hourly => "hourly",
        JobKind::Every => "every",
    }
}

pub(in super::super) fn kind_from(value: &str) -> JobKind {
    match value {
        "weekdays" => JobKind::Weekdays,
        "hourly" => JobKind::Hourly,
        "every" => JobKind::Every,
        _ => JobKind::Daily,
    }
}

pub(in super::super) fn kind_choices() -> Vec<(String, String)> {
    vec![
        ("daily".to_string(), "Daily".to_string()),
        ("weekdays".to_string(), "Weekdays".to_string()),
        ("hourly".to_string(), "Hourly".to_string()),
        ("every".to_string(), "Every".to_string()),
    ]
}

pub(in super::super) fn every_choices() -> Vec<(String, String)> {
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

pub(in super::super) fn rate_choices() -> Vec<(String, String)> {
    vec![
        ("15s".to_string(), "15 seconds".to_string()),
        ("30s".to_string(), "30 seconds".to_string()),
        ("1m".to_string(), "1 minute".to_string()),
        ("5m".to_string(), "5 minutes".to_string()),
        ("15m".to_string(), "15 minutes".to_string()),
        ("1h".to_string(), "1 hour".to_string()),
    ]
}

pub(in super::super) fn catch_choices() -> Vec<(String, String)> {
    vec![
        ("skip".to_string(), "Skip".to_string()),
        ("once".to_string(), "Once".to_string()),
        ("all".to_string(), "All".to_string()),
    ]
}

pub(in super::super) fn overlap_choices() -> Vec<(String, String)> {
    vec![
        ("skip".to_string(), "Skip".to_string()),
        ("queue".to_string(), "Queue".to_string()),
        ("parallel".to_string(), "Parallel".to_string()),
    ]
}

pub(in super::super) fn with_current(
    mut choices: Vec<(String, String)>,
    current: &str,
) -> Vec<(String, String)> {
    if !current.is_empty() && !choices.iter().any(|(value, _)| value == current) {
        choices.insert(0, (current.to_string(), current.to_string()));
    }
    choices
}
