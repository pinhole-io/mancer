//! Live job rows. Pause and the last run stay here, not in the Lua file.

use serde::{Deserialize, Serialize};

use crate::error::ScheduleError;
use crate::gate::{self, Admit, CatchUp, Overlap, Owner, Spec, When};
use crate::when::{self, Schedule};

mod finish;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Saved {
    pub name: String,
    pub last_unix: u64,
    #[serde(default)]
    pub fired_unix: u64,
    pub paused: bool,
}

fn run_done() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    #[serde(default)]
    pub id: u64,
    pub name: String,
    pub unix: u64,
    pub message: String,
    #[serde(default)]
    pub response: String,
    #[serde(default)]
    pub thread: String,
    #[serde(default = "run_done")]
    pub done: bool,
    #[serde(default)]
    pub worktree: bool,
    #[serde(default)]
    pub agent: String,
    #[serde(default)]
    pub project: String,
}

pub struct Stopped {
    pub again: bool,
    pub run: Option<u64>,
}

#[derive(Clone, Copy, Debug)]
pub struct Finish<'a> {
    pub name: &'a str,
    pub result: &'a str,
    pub message: &'a str,
    pub agent: &'a str,
    pub project: &'a str,
    pub worktree: bool,
    pub done: bool,
    pub now: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub name: String,
    pub when: String,
    pub next: String,
    pub last_result: String,
    pub paused: bool,
    pub owner: String,
    pub created_by: String,
    pub session: String,
    pub schedule: bool,
    pub catch_up: String,
    pub overlap: String,
    pub rate: String,
    pub prompt: String,
    pub project: String,
    pub agent: String,
    pub worktree: bool,
}

#[derive(Clone, Debug)]
struct Slot {
    spec: Spec,
    paused: bool,
    last_unix: u64,
    fired_unix: u64,
    due_unix: u64,
    running: u32,
    queued: u32,
    last_result: String,
}

const RUN_CAP: usize = 32;
const RUN_TEXT: usize = 500;
const REPLY_TEXT: usize = 4_000;
const AGENT_TEXT: usize = 128;
const PROJECT_TEXT: usize = 4_096;

#[derive(Clone, Debug, Default)]
pub struct Board {
    slots: Vec<Slot>,
    runs: Vec<Run>,
    next_run: u64,
}

fn when_label(when: &When) -> String {
    match when {
        When::Schedule(schedule) => when::label(schedule),
        When::Event(name) => name.clone(),
    }
}

fn next_label(slot: &Slot, now: u64) -> String {
    if slot.paused {
        return "paused".to_string();
    }
    match &slot.spec.when {
        When::Event(name) => format!("event {name}"),
        When::Schedule(schedule) => when::next_after(schedule, now)
            .map(stamp)
            .unwrap_or_else(|| "no next run".to_string()),
    }
}

pub fn format_unix(unix: u64) -> String {
    stamp(unix)
}

fn stamp(unix: u64) -> String {
    let Ok(unix) = i64::try_from(unix) else {
        return "no next run".to_string();
    };
    let day = unix.div_euclid(86_400);
    let tod = unix.rem_euclid(86_400);
    let hour = tod / 3_600;
    let minute = (tod % 3_600) / 60;
    let (year, month, day_of_month) = civil(day);
    format!("{year:04}-{month:02}-{day_of_month:02} {hour:02}:{minute:02} UTC")
}

fn civil(day_index: i64) -> (i32, u32, u32) {
    let z = day_index + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y as i32, m as u32, d as u32)
}

#[derive(Clone, Debug)]
pub struct Policy {
    pub catch_up: CatchUp,
    pub overlap: Overlap,
    pub rate_secs: u64,
}

#[derive(Clone, Debug)]
pub struct Origin {
    pub owner: Owner,
    pub created_by: String,
    pub session: String,
    pub reason: String,
}

pub fn schedule_spec(
    name: String,
    schedule: Schedule,
    policy: Policy,
    origin: Origin,
) -> Result<Spec, ScheduleError> {
    spec(name, When::Schedule(schedule), policy, origin)
}

pub fn event_spec(
    name: String,
    event: String,
    policy: Policy,
    origin: Origin,
) -> Result<Spec, ScheduleError> {
    if !gate::valid_event(&event) {
        return Err(ScheduleError::message("invalid event name"));
    }
    spec(name, When::Event(event), policy, origin)
}

fn spec(name: String, when: When, policy: Policy, origin: Origin) -> Result<Spec, ScheduleError> {
    if !gate::valid_name(&name) {
        return Err(ScheduleError::message("invalid job name"));
    }
    if !(1..=86_400).contains(&policy.rate_secs) {
        return Err(ScheduleError::message("rate is between 1s and 24h"));
    }
    Ok(Spec {
        name,
        when,
        catch_up: policy.catch_up,
        overlap: policy.overlap,
        rate_secs: policy.rate_secs,
        owner: origin.owner,
        created_by: origin.created_by,
        session: origin.session,
        reason: origin.reason,
        prompt: String::new(),
        project: String::new(),
        agent: String::new(),
        worktree: false,
    })
}

#[cfg(test)]
mod tests;
