//! Readable schedule text. Cron and the next run stay in `mancer-schedule`.

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScheduleLabel {
    Daily { hour: u8, minute: u8 },
    Weekdays { hour: u8, minute: u8 },
    Hourly,
    Every { every: String },
    Other,
}

pub fn daily_label(hour: u8, minute: u8) -> String {
    format!("daily {hour:02}:{minute:02}")
}

pub fn weekdays_label(hour: u8, minute: u8) -> String {
    format!("weekdays {hour:02}:{minute:02}")
}

pub fn hourly_label() -> &'static str {
    "hourly"
}

pub fn every_label(every: &str) -> String {
    format!("every {every}")
}

pub fn rate_label(secs: u64) -> String {
    if secs > 0 && secs.is_multiple_of(3_600) {
        format!("{}h", secs / 3_600)
    } else if secs > 0 && secs.is_multiple_of(60) {
        format!("{}m", secs / 60)
    } else {
        format!("{secs}s")
    }
}

/// Read a label written by [`daily_label`], [`weekdays_label`], [`hourly_label`], or [`every_label`].
pub fn read_schedule_label(when: &str) -> ScheduleLabel {
    let when = when.trim();
    if let Some(clock) = when.strip_prefix("daily ") {
        let (hour, minute) = split_clock(clock);
        return ScheduleLabel::Daily { hour, minute };
    }
    if let Some(clock) = when.strip_prefix("weekdays ") {
        let (hour, minute) = split_clock(clock);
        return ScheduleLabel::Weekdays { hour, minute };
    }
    if when == hourly_label() {
        return ScheduleLabel::Hourly;
    }
    if let Some(rest) = when.strip_prefix("every ") {
        return ScheduleLabel::Every {
            every: rest.to_string(),
        };
    }
    ScheduleLabel::Other
}

fn split_clock(text: &str) -> (u8, u8) {
    let Some((hour, minute)) = text.split_once(':') else {
        return (8, 0);
    };
    let hour = hour.parse::<u8>().unwrap_or(8).min(23);
    let minute = minute.parse::<u8>().unwrap_or(0).min(59);
    (hour, minute)
}
