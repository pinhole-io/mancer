//! Overlap, catch-up, rate limit, and chain depth.
//!
//! A job that has never been seen does not replay history. Catch-up starts
//! from the last recorded instant.

use crate::error::ScheduleError;
use crate::when::{self, Schedule};

pub const CHAIN_CAP: u32 = 4;
pub const CATCH_UP_CAP: usize = 8;
const PARALLEL_CAP: u32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CatchUp {
    Skip,
    Once,
    All,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overlap {
    Skip,
    Queue,
    Parallel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    User,
    Agent,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum When {
    Schedule(Schedule),
    Event(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spec {
    pub name: String,
    pub when: When,
    pub catch_up: CatchUp,
    pub overlap: Overlap,
    pub rate_secs: u64,
    pub owner: Owner,
    pub created_by: String,
    pub session: String,
    pub reason: String,
    pub prompt: String,
    pub project: String,
    pub agent: String,
    pub worktree: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Admit {
    Fire,
    Queue,
    Skip,
}

impl CatchUp {
    pub fn as_str(self) -> &'static str {
        match self {
            CatchUp::Skip => "skip",
            CatchUp::Once => "once",
            CatchUp::All => "all",
        }
    }
}

impl Overlap {
    pub fn as_str(self) -> &'static str {
        match self {
            Overlap::Skip => "skip",
            Overlap::Queue => "queue",
            Overlap::Parallel => "parallel",
        }
    }
}

pub fn parse_catch_up(text: &str) -> Result<CatchUp, ScheduleError> {
    match text {
        "" | "skip" => Ok(CatchUp::Skip),
        "once" => Ok(CatchUp::Once),
        "all" => Ok(CatchUp::All),
        _ => Err(ScheduleError::message("catch_up is skip, once, or all")),
    }
}

pub fn parse_overlap(text: &str) -> Result<Overlap, ScheduleError> {
    match text {
        "" | "skip" => Ok(Overlap::Skip),
        "queue" => Ok(Overlap::Queue),
        "parallel" => Ok(Overlap::Parallel),
        _ => Err(ScheduleError::message(
            "overlap is skip, queue, or parallel",
        )),
    }
}

pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
}

pub fn valid_event(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    name.len() <= 64
        && first.is_ascii_lowercase()
        && chars.all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '.' || ch == '_')
}

pub fn admit(running: u32, queued: u32, overlap: Overlap, rate_ready: bool) -> Admit {
    if !rate_ready {
        return Admit::Skip;
    }
    match overlap {
        Overlap::Skip if running > 0 || queued > 0 => Admit::Skip,
        Overlap::Queue if running > 0 && queued == 0 => Admit::Queue,
        Overlap::Queue if running > 0 => Admit::Skip,
        Overlap::Parallel if running >= PARALLEL_CAP => Admit::Skip,
        Overlap::Skip | Overlap::Queue | Overlap::Parallel => Admit::Fire,
    }
}

pub fn rate_ready(last_unix: u64, now: u64, rate_secs: u64) -> bool {
    last_unix == 0 || now.saturating_sub(last_unix) >= rate_secs
}

/// How many schedule instants to consider, and the last instant those cover.
pub fn missed(schedule: &Schedule, last: u64, now: u64, catch_up: CatchUp) -> (usize, u64) {
    if last == 0 || now <= last {
        return (0, last);
    }
    let Some(first) = when::next_after(schedule, last) else {
        return (0, last);
    };
    if first > now {
        return (0, last);
    }
    match catch_up {
        CatchUp::Skip => (0, now),
        CatchUp::Once => (1, now),
        CatchUp::All => {
            let mut count = 1;
            let mut cursor = first;
            while count < CATCH_UP_CAP {
                let Some(next) = when::next_after(schedule, cursor) else {
                    break;
                };
                if next > now {
                    break;
                }
                count += 1;
                cursor = next;
            }
            let _ = cursor;
            (count, first)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::when::parse;

    #[test]
    fn catch_up_skip_once_and_all() -> Result<(), crate::error::ScheduleError> {
        let schedule = parse("every 60s")?;
        assert_eq!(missed(&schedule, 0, 10_000, CatchUp::All), (0, 0));
        assert_eq!(missed(&schedule, 1_000, 1_050, CatchUp::Once), (0, 1_000));
        assert_eq!(missed(&schedule, 1_000, 1_060, CatchUp::Skip), (0, 1_060));
        assert_eq!(missed(&schedule, 1_000, 1_200, CatchUp::Once), (1, 1_200));
        let (count, first) = missed(&schedule, 1_000, 1_000 + 60 * 20, CatchUp::All);
        assert_eq!(count, CATCH_UP_CAP);
        assert_eq!(first, 1_060);
        Ok(())
    }

    #[test]
    fn overlap_and_rate_decide_the_start() {
        assert_eq!(admit(1, 0, Overlap::Skip, true), Admit::Skip);
        assert_eq!(admit(1, 0, Overlap::Queue, true), Admit::Queue);
        assert_eq!(admit(1, 1, Overlap::Queue, true), Admit::Skip);
        assert_eq!(admit(1, 0, Overlap::Parallel, true), Admit::Fire);
        assert_eq!(admit(2, 0, Overlap::Parallel, true), Admit::Skip);
        assert_eq!(admit(0, 0, Overlap::Skip, false), Admit::Skip);
        assert!(rate_ready(0, 50, 60));
        assert!(!rate_ready(100, 150, 60));
        assert!(rate_ready(100, 160, 60));
    }
}
