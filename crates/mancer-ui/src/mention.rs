//! `@` token in the composer.
//!
//! A path replaces the open token. The inserted text is `@` plus the path.

#[derive(Clone, PartialEq, Eq)]
pub struct Mention {
    pub start: usize,
    pub end: usize,
    pub query: String,
}

pub fn active_mention(text: &str, cursor: usize) -> Option<Mention> {
    active_mark(text, cursor, '@')
}

/// A `/` token with the same boundary rules as `@`.
pub fn active_slash(text: &str, cursor: usize) -> Option<Mention> {
    active_mark(text, cursor, '/')
}

fn active_mark(text: &str, cursor: usize, mark: char) -> Option<Mention> {
    let cursor = text.floor_char_boundary(cursor.min(text.len()));
    let mut index = cursor;
    while index > 0 {
        let prev = text[..index].chars().next_back()?;
        if prev.is_whitespace() {
            break;
        }
        index -= prev.len_utf8();
    }
    let rest = text.get(index..)?;
    let first = rest.chars().next()?;
    if first != mark {
        return None;
    }
    if index > 0 {
        let prev = text[..index].chars().next_back()?;
        if !prev.is_whitespace() {
            return None;
        }
    }
    let mark_len = first.len_utf8();
    let mut end = index + mark_len;
    while end < text.len() {
        let next = text[end..].chars().next()?;
        if next.is_whitespace() {
            break;
        }
        end += next.len_utf8();
    }
    if cursor < index + mark_len || cursor > end {
        return None;
    }
    Some(Mention {
        start: index,
        end,
        query: text[index + mark_len..cursor].to_string(),
    })
}

/// The next row when `delta` is `-1` or `1`. The ends wrap.
pub(crate) fn step_index(index: usize, count: usize, delta: isize) -> usize {
    if count == 0 {
        return 0;
    }
    let len = count as isize;
    (index as isize + delta).rem_euclid(len) as usize
}

/// A command name matches the text typed after `/`.
///
/// The check is a case-insensitive prefix. An empty query matches every name.
pub(crate) fn command_matches(name: &str, query: &str) -> bool {
    let name = name.as_bytes();
    let query = query.as_bytes();
    name.len() >= query.len() && name[..query.len()].eq_ignore_ascii_case(query)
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
    use super::{active_mention, active_slash, command_matches, short_age, step_index};

    #[test]
    fn an_at_sign_keeps_the_path() -> Result<(), String> {
        let mention = active_mention("see @ma please", "see @ma".len()).ok_or("missing @")?;
        if mention.start != 4 || mention.end != 7 || mention.query != "ma" {
            return Err(format!(
                "mention {}..{} ({})",
                mention.start, mention.end, mention.query
            ));
        }
        Ok(())
    }

    #[test]
    fn a_slash_token_follows_the_mention_boundaries() -> Result<(), String> {
        let start = active_slash("/comp", 5).ok_or("missing start")?;
        if start.start != 0 || start.query != "comp" {
            return Err(format!("start {} ({})", start.start, start.query));
        }
        let after = active_slash("see /comp please", "see /comp".len()).ok_or("missing slash")?;
        if after.start != 4 || after.query != "comp" {
            return Err(format!("after {} ({})", after.start, after.query));
        }
        if active_slash("path/file", "path/file".len()).is_some() {
            return Err("a slash inside a word matched".to_string());
        }
        if active_slash("see /comp please", "see ".len()).is_some() {
            return Err("the cursor before the slash matched".to_string());
        }
        Ok(())
    }

    #[test]
    fn suggestion_rows_wrap_and_command_search_is_a_prefix() -> Result<(), String> {
        if step_index(0, 3, -1) != 2 || step_index(2, 3, 1) != 0 || step_index(1, 3, 1) != 2 {
            return Err("arrow wrap".to_string());
        }
        if step_index(4, 0, 1) != 0 {
            return Err("empty list".to_string());
        }
        if !command_matches("compact", "") || !command_matches("compact", "Com") {
            return Err("prefix search".to_string());
        }
        if command_matches("compact", "review") {
            return Err("unrelated name matched".to_string());
        }
        Ok(())
    }

    #[test]
    fn a_stamp_becomes_a_short_age() -> Result<(), String> {
        let age = short_age("2000-01-01T00:00:00.000Z");
        if age.ends_with('d') { Ok(()) } else { Err(age) }
    }
}
