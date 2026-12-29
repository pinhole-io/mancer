use super::*;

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

    pub(super) fn keep_run(&mut self, finish: &Finish<'_>) -> u64 {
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

    pub(super) fn slot_mut(&mut self, name: &str) -> Option<&mut Slot> {
        self.slots.iter_mut().find(|slot| slot.spec.name == name)
    }
}
