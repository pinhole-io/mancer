//! When a schedule job is due.
//!
//! Readable forms cover the design example. A five-field cron value is
//! `minute hour day month weekday`, and each field is `*` or one number.

use crate::error::ScheduleError;

const DAY: i64 = 86_400;
const HOUR: i64 = 3_600;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Schedule {
    Daily { hour: u8, minute: u8 },
    Weekdays { hour: u8, minute: u8 },
    Hourly,
    Every { secs: u64 },
    Cron { fields: [Field; 5] },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Any,
    Exact(u8),
}

pub fn parse(text: &str) -> Result<Schedule, ScheduleError> {
    let text = text.trim();
    if let Some(clock) = text.strip_prefix("weekdays ") {
        let (hour, minute) = clock_hm(clock)?;
        return Ok(Schedule::Weekdays { hour, minute });
    }
    if let Some(clock) = text.strip_prefix("daily ") {
        let (hour, minute) = clock_hm(clock)?;
        return Ok(Schedule::Daily { hour, minute });
    }
    if text == "hourly" {
        return Ok(Schedule::Hourly);
    }
    if let Some(rest) = text.strip_prefix("every ") {
        return Ok(Schedule::Every {
            secs: every_secs(rest)?,
        });
    }
    parse_cron(text)
}

/// First instant strictly after `after`.
pub fn next_after(schedule: &Schedule, after: u64) -> Option<u64> {
    let after = i64::try_from(after).ok()?;
    let next = match schedule {
        Schedule::Every { secs } => {
            let step = i64::try_from(*secs).ok()?;
            if step < 60 {
                return None;
            }
            after.checked_add(step)
        }
        Schedule::Daily { hour, minute } => next_daily(after, *hour, *minute, false),
        Schedule::Weekdays { hour, minute } => next_daily(after, *hour, *minute, true),
        Schedule::Hourly => next_hourly(after),
        Schedule::Cron { fields } => next_cron(after, fields),
    }?;
    u64::try_from(next).ok()
}

pub fn parse_rate(text: &str) -> Result<u64, ScheduleError> {
    let text = text.trim();
    if let Ok(secs) = text.parse::<u64>() {
        return bound_rate(secs);
    }
    let (number, unit) = text
        .strip_suffix('s')
        .map(|value| (value, 1))
        .or_else(|| text.strip_suffix('m').map(|value| (value, 60)))
        .or_else(|| text.strip_suffix('h').map(|value| (value, 3_600)))
        .ok_or_else(|| ScheduleError::message("rate uses seconds, 15m, or 1h"))?;
    let count: u64 = number
        .parse()
        .map_err(|_| ScheduleError::message("rate is not a number"))?;
    let secs = count
        .checked_mul(unit)
        .ok_or_else(|| ScheduleError::message("rate is too long"))?;
    bound_rate(secs)
}

fn bound_rate(secs: u64) -> Result<u64, ScheduleError> {
    if (1..=86_400).contains(&secs) {
        Ok(secs)
    } else {
        Err(ScheduleError::message("rate is between 1s and 24h"))
    }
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

pub fn label(schedule: &Schedule) -> String {
    match schedule {
        Schedule::Daily { hour, minute } => format!("daily {hour:02}:{minute:02}"),
        Schedule::Weekdays { hour, minute } => format!("weekdays {hour:02}:{minute:02}"),
        Schedule::Hourly => "hourly".to_string(),
        Schedule::Every { secs } => format!("every {secs}s"),
        Schedule::Cron { fields } => fields
            .iter()
            .map(|field| match field {
                Field::Any => "*".to_string(),
                Field::Exact(value) => value.to_string(),
            })
            .collect::<Vec<_>>()
            .join(" "),
    }
}

fn clock_hm(text: &str) -> Result<(u8, u8), ScheduleError> {
    let Some((hour, minute)) = text.split_once(':') else {
        return Err(ScheduleError::message("clock time is HH:MM"));
    };
    let hour = parse_u8(hour, 23, "hour")?;
    let minute = parse_u8(minute, 59, "minute")?;
    Ok((hour, minute))
}

fn every_secs(text: &str) -> Result<u64, ScheduleError> {
    let (number, unit) = text
        .strip_suffix('s')
        .map(|value| (value, 1))
        .or_else(|| text.strip_suffix('m').map(|value| (value, 60)))
        .or_else(|| text.strip_suffix('h').map(|value| (value, 3_600)))
        .ok_or_else(|| ScheduleError::message("every uses 15m, 1h, or 60s"))?;
    let count: u64 = number
        .parse()
        .map_err(|_| ScheduleError::message("every interval is not a number"))?;
    if count == 0 {
        return Err(ScheduleError::message("every interval is empty"));
    }
    let secs = count
        .checked_mul(unit)
        .ok_or_else(|| ScheduleError::message("every interval is too long"))?;
    if !(60..=86_400).contains(&secs) {
        return Err(ScheduleError::message(
            "every interval is between 60s and 24h",
        ));
    }
    Ok(secs)
}

fn parse_cron(text: &str) -> Result<Schedule, ScheduleError> {
    let parts: Vec<&str> = text.split_whitespace().collect();
    if parts.len() != 5 {
        return Err(ScheduleError::message(
            "schedule is weekdays HH:MM, daily HH:MM, hourly, every 15m, or five cron fields",
        ));
    }
    let limits = [59, 23, 31, 12, 6];
    let mut fields = [Field::Any; 5];
    for (index, part) in parts.iter().enumerate() {
        fields[index] = if *part == "*" {
            Field::Any
        } else {
            Field::Exact(parse_u8(part, limits[index], "cron field")?)
        };
    }
    if matches!(fields[2], Field::Exact(0)) || matches!(fields[3], Field::Exact(0)) {
        return Err(ScheduleError::message("cron day and month start at 1"));
    }
    Ok(Schedule::Cron { fields })
}

fn parse_u8(text: &str, max: u8, label: &str) -> Result<u8, ScheduleError> {
    let value: u8 = text
        .parse()
        .map_err(|_| ScheduleError::message(format!("invalid {label}")))?;
    if value > max {
        return Err(ScheduleError::message(format!("invalid {label}")));
    }
    Ok(value)
}

fn next_daily(after: i64, hour: u8, minute: u8, weekdays: bool) -> Option<i64> {
    let day = after.div_euclid(DAY);
    for offset in 0..8 {
        let candidate = day
            .checked_add(offset)?
            .checked_mul(DAY)?
            .checked_add(i64::from(hour) * HOUR + i64::from(minute) * 60)?;
        if candidate <= after {
            continue;
        }
        if weekdays && !is_weekday(candidate) {
            continue;
        }
        return Some(candidate);
    }
    None
}

fn next_hourly(after: i64) -> Option<i64> {
    let hour = after.div_euclid(HOUR).checked_add(1)?;
    hour.checked_mul(HOUR)
}

fn next_cron(after: i64, fields: &[Field; 5]) -> Option<i64> {
    let start = after.div_euclid(60).checked_add(1)?;
    for step in 0..(366 * 24 * 60) {
        let minute_index = start.checked_add(step)?;
        let unix = minute_index.checked_mul(60)?;
        if cron_match(unix, fields) {
            return Some(unix);
        }
    }
    None
}

fn cron_match(unix: i64, fields: &[Field; 5]) -> bool {
    let minute = ((unix.rem_euclid(HOUR)) / 60) as u8;
    let hour = ((unix.rem_euclid(DAY)) / HOUR) as u8;
    let (month, day) = month_day(unix);
    let dow = weekday(unix);
    field_ok(fields[0], minute)
        && field_ok(fields[1], hour)
        && field_ok(fields[2], day)
        && field_ok(fields[3], month)
        && field_ok(fields[4], dow)
}

fn field_ok(field: Field, value: u8) -> bool {
    match field {
        Field::Any => true,
        Field::Exact(expected) => expected == value,
    }
}

fn is_weekday(unix: i64) -> bool {
    let dow = weekday(unix);
    (1..=5).contains(&dow)
}

/// Sunday is 0. 1970-01-01 is Thursday.
fn weekday(unix: i64) -> u8 {
    let day = unix.div_euclid(DAY);
    i64::rem_euclid(day + 4, 7) as u8
}

fn month_day(unix: i64) -> (u8, u8) {
    let z = unix.div_euclid(DAY) + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (month as u8, day as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weekdays_skip_the_weekend() {
        let schedule = parse("weekdays 08:00").expect("schedule");
        let thursday_nine = 9 * 3_600;
        assert_eq!(
            next_after(&schedule, thursday_nine),
            Some(86_400 + 8 * 3_600)
        );
        let friday_nine = 86_400 + 9 * 3_600;
        let monday = 4 * 86_400 + 8 * 3_600;
        assert_eq!(next_after(&schedule, friday_nine), Some(monday));
    }

    #[test]
    fn daily_and_every_and_cron_move_forward() {
        let daily = parse("daily 08:00").expect("daily");
        assert_eq!(next_after(&daily, 8 * 3_600), Some(86_400 + 8 * 3_600));
        let every = parse("every 15m").expect("every");
        assert_eq!(next_after(&every, 1_000), Some(1_000 + 900));
        let cron = parse("0 8 * * 1").expect("cron");
        let monday = 4 * 86_400 + 8 * 3_600;
        assert_eq!(next_after(&cron, 0), Some(monday));
        assert!(parse("every 1s").is_err());
        assert!(parse("0 8 * * 1,2").is_err());
    }
}
