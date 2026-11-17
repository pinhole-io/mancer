//! `@` token in the composer.
//!
//! A path replaces the open token. The inserted text is `@` plus the path.

#[derive(Clone)]
pub struct Mention {
    pub start: usize,
    pub end: usize,
    pub query: String,
}

pub fn active_mention(text: &str, cursor: usize) -> Option<Mention> {
    let cursor = text.floor_char_boundary(cursor.min(text.len()));
    let mut index = cursor;
    while index > 0 {
        let prev = text[..index].chars().next_back()?;
        if prev.is_whitespace() {
            break;
        }
        index -= prev.len_utf8();
    }
    if !text[index..].starts_with('@') {
        return None;
    }
    if index > 0 {
        let prev = text[..index].chars().next_back()?;
        if !prev.is_whitespace() {
            return None;
        }
    }
    let mut end = index + 1;
    while end < text.len() {
        let next = text[end..].chars().next()?;
        if next.is_whitespace() {
            break;
        }
        end += next.len_utf8();
    }
    if cursor < index + 1 || cursor > end {
        return None;
    }
    Some(Mention {
        start: index,
        end,
        query: text[index + 1..cursor].to_string(),
    })
}

pub fn insert_mention(text: &str, mention: &Mention, path: &str) -> (String, usize) {
    let rest = &text[mention.end.min(text.len())..];
    let spacer = if rest.starts_with(' ') || rest.starts_with('\n') {
        ""
    } else {
        " "
    };
    let token = format!("@{path}{spacer}");
    let cursor = mention.start + token.len();
    let mut next = String::new();
    next.push_str(&text[..mention.start.min(text.len())]);
    next.push_str(&token);
    next.push_str(rest);
    (next, cursor)
}

pub fn short_age(stamp: &str) -> String {
    let Some(then) = unix_secs(stamp) else {
        return String::new();
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    let delta = now.saturating_sub(then);
    if delta < 60 {
        return "now".to_string();
    }
    if delta < 3_600 {
        return format!("{}m", delta / 60);
    }
    if delta < 86_400 {
        return format!("{}h", delta / 3_600);
    }
    format!("{}d", delta / 86_400)
}

fn unix_secs(stamp: &str) -> Option<u64> {
    let (date, time) = stamp.split_once('T')?;
    let mut dates = date.split('-');
    let year: i32 = dates.next()?.parse().ok()?;
    let month: u32 = dates.next()?.parse().ok()?;
    let day: u32 = dates.next()?.parse().ok()?;
    let time = time.trim_end_matches('Z');
    let (clock, _) = time.split_once('.').unwrap_or((time, ""));
    let mut parts = clock.split(':');
    let hour: u32 = parts.next()?.parse().ok()?;
    let minute: u32 = parts.next()?.parse().ok()?;
    let second: u32 = parts.next()?.parse().ok()?;
    if !(1..=12).contains(&month) || day == 0 || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let days = days_from_civil(year, month, day);
    if days < 0 {
        return None;
    }
    Some(
        (days as u64)
            .saturating_mul(86_400)
            .saturating_add(u64::from(hour) * 3_600)
            .saturating_add(u64::from(minute) * 60)
            .saturating_add(u64::from(second)),
    )
}

fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = (year - era * 400) as u64;
    let month_prime = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * month_prime + 2) / 5 + day - 1;
    let day_of_era =
        year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + u64::from(day_of_year);
    i64::from(era) * 146_097 + day_of_era as i64 - 719_468
}

#[cfg(test)]
mod tests {
    use super::{active_mention, insert_mention, short_age};

    #[test]
    fn an_at_sign_keeps_the_path() -> Result<(), String> {
        let mention = active_mention("see @ma please", "see @ma".len()).ok_or("missing @")?;
        let (text, cursor) = insert_mention("see @ma please", &mention, "src/main.rs");
        if text != "see @src/main.rs please" {
            return Err(text);
        }
        if cursor != "see @src/main.rs".len() {
            return Err(format!("cursor {cursor}"));
        }
        Ok(())
    }

    #[test]
    fn a_stamp_becomes_a_short_age() -> Result<(), String> {
        let age = short_age("2000-01-01T00:00:00.000Z");
        if age.ends_with('d') { Ok(()) } else { Err(age) }
    }
}
