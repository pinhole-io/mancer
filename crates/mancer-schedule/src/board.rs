//! Live job rows. Pause and the last run stay here, not in the Lua file.

use serde::{Deserialize, Serialize};

use crate::error::ScheduleError;
use crate::gate::{self, Admit, CatchUp, Overlap, Owner, Spec, When};
use crate::when::{self, Schedule};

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

impl Board {
    pub fn reconcile(&mut self, specs: Vec<Spec>, saved: &[Saved]) {
        let previous = std::mem::take(&mut self.slots);
        for spec in specs {
            let old = previous.iter().find(|slot| slot.spec.name == spec.name);
            let disk = saved.iter().find(|row| row.name == spec.name);
            self.slots.push(Slot {
                paused: old
                    .map(|slot| slot.paused)
                    .or_else(|| disk.map(|row| row.paused))
                    .unwrap_or(false),
                last_unix: old
                    .map(|slot| slot.last_unix)
                    .or_else(|| disk.map(|row| row.last_unix))
                    .unwrap_or(0),
                fired_unix: old
                    .map(|slot| slot.fired_unix)
                    .or_else(|| disk.map(|row| row.fired_unix))
                    .unwrap_or(0),
                due_unix: old.map(|slot| slot.due_unix).unwrap_or(0),
                running: old.map(|slot| slot.running).unwrap_or(0),
                queued: old.map(|slot| slot.queued).unwrap_or(0),
                last_result: old.map(|slot| slot.last_result.clone()).unwrap_or_default(),
                spec,
            });
        }
    }

    pub fn saved(&self) -> Vec<Saved> {
        self.slots
            .iter()
            .map(|slot| Saved {
                name: slot.spec.name.clone(),
                last_unix: slot.last_unix,
                fired_unix: slot.fired_unix,
                paused: slot.paused,
            })
            .collect()
    }

    /// Schedule jobs that should start at `now`.
    ///
    /// A job with no recorded instant is anchored and does not fire.
    pub fn tick(&mut self, now: u64) -> Vec<String> {
        let mut due = Vec::new();
        for slot in &mut self.slots {
            let When::Schedule(schedule) = &slot.spec.when else {
                continue;
            };
            let schedule = schedule.clone();
            if slot.queued > 0 && slot.running == 0 && !slot.paused {
                let ready = gate::rate_ready(slot.fired_unix, now, slot.spec.rate_secs);
                if ready {
                    due.push(slot.spec.name.clone());
                }
                continue;
            }
            if slot.paused || slot.last_unix == 0 {
                if slot.last_unix == 0 {
                    slot.last_unix = now;
                }
                continue;
            }
            let (count, anchor) = gate::missed(&schedule, slot.last_unix, now, slot.spec.catch_up);
            if anchor == slot.last_unix && count == 0 {
                continue;
            }
            if count == 0 {
                slot.last_unix = anchor;
                continue;
            }
            let ready = gate::rate_ready(slot.fired_unix, now, slot.spec.rate_secs);
            let decision = gate::admit(slot.running, slot.queued, slot.spec.overlap, ready);
            match decision {
                Admit::Fire => {
                    slot.due_unix = anchor;
                    due.push(slot.spec.name.clone());
                }
                Admit::Queue => {
                    slot.queued = 1;
                    slot.last_unix = now;
                }
                Admit::Skip => {
                    slot.last_result = "skipped".to_string();
                    slot.last_unix = now;
                }
            }
        }
        due
    }

    pub fn begin(&mut self, name: &str, now: u64, force: bool) -> Result<(), ScheduleError> {
        let slot = self
            .slot_mut(name)
            .ok_or_else(|| ScheduleError::message("job not found"))?;
        if !force && slot.paused {
            return Err(ScheduleError::message("job is paused"));
        }
        let ready = force || gate::rate_ready(slot.fired_unix, now, slot.spec.rate_secs);
        match gate::admit(slot.running, slot.queued, slot.spec.overlap, ready) {
            Admit::Fire => {
                slot.running = slot.running.saturating_add(1);
                if slot.queued > 0 {
                    slot.queued -= 1;
                }
                Ok(())
            }
            Admit::Queue => {
                slot.queued = 1;
                Err(ScheduleError::message("job is queued"))
            }
            Admit::Skip => Err(ScheduleError::message("job was skipped")),
        }
    }

    /// Ends one Lua fire. `done` is false while an agent still owes a reply.
    pub fn finish(
        &mut self,
        name: &str,
        result: &str,
        message: &str,
        done: bool,
        now: u64,
    ) -> Stopped {
        let (agent, project, worktree) = self
            .slots
            .iter()
            .find(|slot| slot.spec.name == name)
            .map(|slot| {
                (
                    slot.spec.agent.clone(),
                    slot.spec.project.clone(),
                    slot.spec.worktree,
                )
            })
            .unwrap_or_default();
        self.finish_run(Finish {
            name,
            result,
            message,
            agent: &agent,
            project: &project,
            worktree,
            done,
            now,
        })
    }

    /// Ends one Lua fire and records the target `agent`, `project`, and `worktree` on the run.
    pub fn finish_run(&mut self, finish: Finish<'_>) -> Stopped {
        let again = {
            let Some(slot) = self.slot_mut(finish.name) else {
                return Stopped {
                    again: false,
                    run: None,
                };
            };
            slot.running = slot.running.saturating_sub(1);
            let previous = slot.fired_unix;
            if slot.spec.catch_up == CatchUp::All && slot.due_unix != 0 {
                slot.last_unix = slot.due_unix;
            } else {
                slot.last_unix = finish.now;
            }
            slot.due_unix = 0;
            slot.fired_unix = finish.now;
            slot.last_result = finish.result.chars().take(180).collect();
            !(slot.paused || slot.queued == 0 || slot.running > 0)
                && gate::rate_ready(previous, finish.now, slot.spec.rate_secs)
        };
        let run = self.keep_run(&finish);
        Stopped {
            again,
            run: Some(run),
        }
    }

    pub fn set_worktree(&mut self, id: u64, worktree: bool) {
        if let Some(run) = self.runs.iter_mut().find(|run| run.id == id) {
            run.worktree = worktree;
        }
    }

    pub fn set_target(&mut self, id: u64, agent: &str, project: &str) {
        if let Some(run) = self.runs.iter_mut().find(|run| run.id == id) {
            run.agent = agent.chars().take(AGENT_TEXT).collect();
            run.project = project.chars().take(PROJECT_TEXT).collect();
        }
    }

    pub fn bind_thread(&mut self, id: u64, thread: &str) -> bool {
        let Some(run) = self.runs.iter_mut().find(|run| run.id == id) else {
            return false;
        };
        run.thread = thread.chars().take(128).collect();
        true
    }

    pub fn answer(&mut self, id: u64, response: &str) -> bool {
        let Some(run) = self.runs.iter_mut().find(|run| run.id == id) else {
            return false;
        };
        run.response = response.chars().take(REPLY_TEXT).collect();
        run.done = true;
        true
    }

    pub fn runs(&self) -> &[Run] {
        &self.runs
    }

    pub fn set_runs(&mut self, runs: Vec<Run>) {
        self.runs = runs
            .into_iter()
            .take(RUN_CAP)
            .map(|mut run| {
                run.message = run.message.chars().take(RUN_TEXT).collect();
                run.response = run.response.chars().take(REPLY_TEXT).collect();
                run.thread = run.thread.chars().take(128).collect();
                run.agent = run.agent.chars().take(AGENT_TEXT).collect();
                run.project = run.project.chars().take(PROJECT_TEXT).collect();
                run
            })
            .collect();
        self.next_run = self.runs.iter().map(|run| run.id).max().unwrap_or(0);
    }

    fn keep_run(&mut self, finish: &Finish<'_>) -> u64 {
        self.next_run = self.next_run.saturating_add(1);
        let id = self.next_run;
        self.runs.insert(
            0,
            Run {
                id,
                name: finish.name.to_string(),
                unix: finish.now,
                message: finish.message.chars().take(RUN_TEXT).collect(),
                response: String::new(),
                thread: String::new(),
                done: finish.done,
                worktree: finish.worktree,
                agent: finish.agent.chars().take(AGENT_TEXT).collect(),
                project: finish.project.chars().take(PROJECT_TEXT).collect(),
            },
        );
        self.runs.truncate(RUN_CAP);
        id
    }

    pub fn hold_fresh(&mut self, creators: &[String], known: &[String]) {
        for slot in &mut self.slots {
            if slot.spec.owner != Owner::Agent {
                continue;
            }
            if !creators.iter().any(|name| name == &slot.spec.created_by) {
                continue;
            }
            if known.iter().any(|name| name == &slot.spec.name) {
                continue;
            }
            slot.paused = true;
        }
    }

    pub fn pause(&mut self, name: &str) -> Result<(), ScheduleError> {
        let slot = self
            .slot_mut(name)
            .ok_or_else(|| ScheduleError::message("job not found"))?;
        slot.paused = true;
        Ok(())
    }

    pub fn resume(&mut self, name: &str) -> Result<(), ScheduleError> {
        let slot = self
            .slot_mut(name)
            .ok_or_else(|| ScheduleError::message("job not found"))?;
        slot.paused = false;
        Ok(())
    }

    pub fn note(&mut self, name: &str, result: &str) {
        if let Some(slot) = self.slot_mut(name) {
            slot.last_result = result.chars().take(180).collect();
        }
    }

    /// Trigger names that may start. Depth at the cap records the stop.
    pub fn triggers(&mut self, event: &str, now: u64, depth: u32) -> Vec<String> {
        let mut names = Vec::new();
        for slot in &mut self.slots {
            let When::Event(current) = &slot.spec.when else {
                continue;
            };
            if current != event {
                continue;
            }
            if depth >= gate::CHAIN_CAP {
                slot.last_result = "chain cap".to_string();
                continue;
            }
            if slot.paused {
                continue;
            }
            let ready = gate::rate_ready(slot.fired_unix, now, slot.spec.rate_secs);
            match gate::admit(slot.running, slot.queued, slot.spec.overlap, ready) {
                Admit::Fire => names.push(slot.spec.name.clone()),
                Admit::Queue => slot.queued = 1,
                Admit::Skip => slot.last_result = "skipped".to_string(),
            }
        }
        names
    }

    pub fn rows(&self, now: u64) -> Vec<Row> {
        self.slots
            .iter()
            .map(|slot| Row {
                name: slot.spec.name.clone(),
                when: when_label(&slot.spec.when),
                next: next_label(slot, now),
                last_result: slot.last_result.clone(),
                paused: slot.paused,
                owner: match slot.spec.owner {
                    Owner::User => "user".to_string(),
                    Owner::Agent => "agent".to_string(),
                },
                created_by: slot.spec.created_by.clone(),
                session: slot.spec.session.clone(),
                schedule: matches!(slot.spec.when, When::Schedule(_)),
                catch_up: slot.spec.catch_up.as_str().to_string(),
                overlap: slot.spec.overlap.as_str().to_string(),
                rate: when::rate_label(slot.spec.rate_secs),
                prompt: slot.spec.prompt.clone(),
                project: slot.spec.project.clone(),
                agent: slot.spec.agent.clone(),
                worktree: slot.spec.worktree,
            })
            .collect()
    }

    fn slot_mut(&mut self, name: &str) -> Option<&mut Slot> {
        self.slots.iter_mut().find(|slot| slot.spec.name == name)
    }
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
mod tests {
    use super::*;
    use crate::when::parse;

    fn schedule(name: &str, catch_up: CatchUp, overlap: Overlap) -> Result<Spec, ScheduleError> {
        schedule_spec(
            name.to_string(),
            parse("every 60s")?,
            Policy {
                catch_up,
                overlap,
                rate_secs: 60,
            },
            Origin {
                owner: Owner::User,
                created_by: String::new(),
                session: String::new(),
                reason: String::new(),
            },
        )
    }

    #[test]
    fn the_first_sight_anchors_and_a_later_tick_fires_once() -> Result<(), ScheduleError> {
        let mut board = Board::default();
        board.reconcile(vec![schedule("triage", CatchUp::Once, Overlap::Skip)?], &[]);
        assert!(board.tick(1_000).is_empty());
        assert!(board.tick(1_030).is_empty());
        assert_eq!(board.tick(1_070), vec!["triage".to_string()]);
        board.begin("triage", 1_070, false)?;
        assert!(board.begin("triage", 1_070, true).is_err());
        let stopped = board.finish_run(Finish {
            name: "triage",
            result: "session agent=bot:qa",
            message: "hello",
            agent: "bot:qa",
            project: "/work/acme",
            worktree: true,
            done: false,
            now: 1_070,
        });
        assert!(!stopped.again);
        assert_eq!(board.rows(1_070)[0].last_result, "session agent=bot:qa");
        assert_eq!(board.runs()[0].message, "hello");
        assert_eq!(board.runs()[0].name, "triage");
        assert_eq!(board.runs()[0].agent, "bot:qa");
        assert_eq!(board.runs()[0].project, "/work/acme");
        assert!(board.runs()[0].worktree);
        assert!(!board.runs()[0].done);
        let Some(id) = stopped.run else {
            return Err(ScheduleError::message("missing run id"));
        };
        assert!(board.answer(id, "world"));
        assert_eq!(board.runs()[0].response, "world");
        assert!(board.runs()[0].done);
        Ok(())
    }

    #[test]
    fn runs_keep_agent_and_project_across_restarts() -> Result<(), ScheduleError> {
        let mut board = Board::default();
        board.reconcile(vec![schedule("watch", CatchUp::Once, Overlap::Skip)?], &[]);
        board.begin("watch", 1_000, true)?;
        let stopped = board.finish("watch", "session agent=mine", "check", false, 1_000);
        let Some(id) = stopped.run else {
            return Err(ScheduleError::message("missing run id"));
        };
        board.set_target(id, "bot:researcher", "/home/user/acme");
        board.set_worktree(id, true);

        let restored = board.runs().to_vec();
        let mut restarted = Board::default();
        restarted.set_runs(restored);
        assert_eq!(restarted.runs().len(), 1);
        assert_eq!(restarted.runs()[0].id, id);
        assert_eq!(restarted.runs()[0].agent, "bot:researcher");
        assert_eq!(restarted.runs()[0].project, "/home/user/acme");
        assert!(restarted.runs()[0].worktree);
        assert!(!restarted.runs()[0].done);
        Ok(())
    }

    #[test]
    fn pause_blocks_the_tick_and_a_forced_run_still_starts() -> Result<(), ScheduleError> {
        let mut board = Board::default();
        board.reconcile(
            vec![schedule("triage", CatchUp::Once, Overlap::Queue)?],
            &[],
        );
        board.tick(1_000);
        board.pause("triage")?;
        assert!(board.tick(1_200).is_empty());
        board.begin("triage", 1_200, true)?;
        let event = event_spec(
            "on-crash".to_string(),
            "service.crashed".to_string(),
            Policy {
                catch_up: CatchUp::Skip,
                overlap: Overlap::Skip,
                rate_secs: 60,
            },
            Origin {
                owner: Owner::Agent,
                created_by: "harn".to_string(),
                session: "thread-1".to_string(),
                reason: "watch crashes".to_string(),
            },
        )?;
        board.reconcile(
            vec![schedule("triage", CatchUp::Once, Overlap::Queue)?, event],
            &board.saved(),
        );
        assert!(
            board
                .triggers("service.crashed", 2_000, gate::CHAIN_CAP)
                .is_empty()
        );
        assert_eq!(board.rows(2_000)[1].last_result.as_str(), "chain cap");
        assert!(board.rows(2_000)[0].paused);
        Ok(())
    }

    #[test]
    fn hold_fresh_pauses_only_a_new_job_from_a_reviewed_creator() -> Result<(), ScheduleError> {
        let mut board = Board::default();
        let kept = schedule_spec(
            "kept".to_string(),
            parse("every 60s")?,
            Policy {
                catch_up: CatchUp::Once,
                overlap: Overlap::Skip,
                rate_secs: 60,
            },
            Origin {
                owner: Owner::Agent,
                created_by: "harn".to_string(),
                session: String::new(),
                reason: String::new(),
            },
        )?;
        let fresh = schedule_spec(
            "fresh".to_string(),
            parse("every 60s")?,
            Policy {
                catch_up: CatchUp::Once,
                overlap: Overlap::Skip,
                rate_secs: 60,
            },
            Origin {
                owner: Owner::Agent,
                created_by: "harn".to_string(),
                session: String::new(),
                reason: String::new(),
            },
        )?;
        let other = schedule("user", CatchUp::Once, Overlap::Skip)?;
        board.reconcile(vec![kept, fresh, other], &[]);
        board.hold_fresh(&["harn".to_string()], &["kept".to_string()]);
        let rows = board.rows(0);
        let paused = |name: &str| {
            rows.iter()
                .find(|row| row.name == name)
                .is_some_and(|row| row.paused)
        };
        assert!(!paused("kept"));
        assert!(paused("fresh"));
        assert!(!paused("user"));
        Ok(())
    }
}
