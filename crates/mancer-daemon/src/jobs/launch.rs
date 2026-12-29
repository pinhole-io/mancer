use super::agent::{hold_review, load_state};
use super::*;

impl JobHost {
    pub fn open(lua: &Runtime, config_dir: Option<PathBuf>) -> Result<Self, String> {
        let mut board = Board::default();
        let loaded = config_dir
            .as_deref()
            .map(load_state)
            .transpose()?
            .unwrap_or_default();
        let specs = lua.jobs().map_err(|error| error.to_string())?;
        let known: Vec<String> = loaded.jobs.iter().map(|row| row.name.clone()).collect();
        board.reconcile(specs, &loaded.jobs);
        hold_review(&mut board, lua, &known);
        board.set_runs(loaded.runs);
        let asks = requeue(&board);
        let host = Self {
            board: Mutex::new(board),
            asks: Mutex::new(asks),
            config_dir,
            paused_all: AtomicBool::new(false),
            jobs_off: AtomicBool::new(false),
        };
        host.store()?;
        Ok(host)
    }

    pub fn run(&self, lua: &Runtime, op: JobOp) -> Result<serde_json::Value, String> {
        match op {
            JobOp::List => Ok(self.list_json()),
            JobOp::Run(name) => {
                let mut budget = FIRE_BUDGET;
                self.launch(
                    lua,
                    Launch {
                        name: &name,
                        event: "",
                        payload: EventPayload::default(),
                        depth: 0,
                        force: true,
                    },
                    &mut budget,
                )?;
                self.store()?;
                Ok(self.list_json())
            }
            JobOp::Pause(name) => {
                self.board
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner())
                    .pause(&name)
                    .map_err(|error| error.to_string())?;
                self.store()?;
                Ok(self.list_json())
            }
            JobOp::Resume(name) => {
                self.board
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner())
                    .resume(&name)
                    .map_err(|error| error.to_string())?;
                self.store()?;
                Ok(self.list_json())
            }
            JobOp::Save(draft) => {
                self.save(lua, &draft)?;
                Ok(self.list_json())
            }
            JobOp::Remove(name) => {
                self.remove(lua, &name)?;
                Ok(self.list_json())
            }
        }
    }

    pub fn list_json(&self) -> serde_json::Value {
        serde_json::json!({
            "jobs": self.rows(),
            "runs": self.listed_runs(),
        })
    }

    pub fn tick(&self, lua: &Runtime) -> Result<Vec<String>, String> {
        if !self.jobs_enabled() || self.paused_all() {
            return Ok(Vec::new());
        }
        let specs = lua.jobs().map_err(|error| error.to_string())?;
        let (due, before) = {
            let mut board = self
                .board
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            let known: Vec<String> = board.saved().iter().map(|row| row.name.clone()).collect();
            board.reconcile(specs, &[]);
            hold_review(&mut board, lua, &known);
            let before = board.saved();
            let due = board.tick(now_unix());
            (due, before)
        };
        let mut changed = due.clone();
        let mut budget = FIRE_BUDGET;
        for name in due {
            if self
                .launch(
                    lua,
                    Launch {
                        name: &name,
                        event: "",
                        payload: EventPayload::default(),
                        depth: 0,
                        force: false,
                    },
                    &mut budget,
                )
                .is_err()
            {
                changed.push(name);
            }
        }
        let after = self
            .board
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .saved();
        if before != after {
            self.store()?;
        }
        changed.sort();
        changed.dedup();
        Ok(changed)
    }

    pub fn emit_crash(&self, lua: &Runtime, service: &str) -> Result<Vec<String>, String> {
        self.emit_event(
            lua,
            "service.crashed",
            &EventPayload {
                service: service.to_string(),
                ..EventPayload::default()
            },
        )
    }

    pub fn emit_event(
        &self,
        lua: &Runtime,
        event: &str,
        payload: &EventPayload,
    ) -> Result<Vec<String>, String> {
        if !self.jobs_enabled() {
            return Ok(Vec::new());
        }
        let names = self
            .board
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .triggers(event, now_unix(), 0);
        let changed = names.clone();
        let mut budget = FIRE_BUDGET;
        for name in names {
            let _ = self.launch(
                lua,
                Launch {
                    name: &name,
                    event,
                    payload: payload.clone(),
                    depth: 1,
                    force: false,
                },
                &mut budget,
            );
        }
        self.store()?;
        Ok(changed)
    }

    pub(super) fn launch(
        &self,
        lua: &Runtime,
        call: Launch<'_>,
        budget: &mut u32,
    ) -> Result<(), String> {
        if !self.jobs_enabled() {
            return Err("jobs are off".to_string());
        }
        if self.paused_all() {
            return Err("everything is paused".to_string());
        }
        let Launch {
            name,
            event,
            payload,
            depth,
            force,
        } = call;
        if depth > CHAIN_CAP || *budget == 0 {
            self.board
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .note(name, "chain cap");
            return Ok(());
        }
        *budget = budget.saturating_sub(1);
        let started = now_unix();
        if let Err(error) = self
            .board
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .begin(name, started, force)
        {
            return Err(error.to_string());
        }
        let fired = lua.fire_event(name, event, &payload);
        let job_failed = fired.is_err();
        let (result, message, prompt, agent, project, emits, worktree) = match fired {
            Ok(report) => {
                let (result, message) = if report.habits {
                    match harn::habits::review_blocking() {
                        Ok(text) => (text.clone(), text),
                        Err(error) => (error.clone(), error),
                    }
                } else {
                    (report.result, report.message)
                };
                (
                    result,
                    message,
                    report.prompt,
                    report.agent,
                    report.project,
                    report.emits,
                    report.worktree,
                )
            }
            Err(error) => {
                let text = error.to_string();
                (
                    text.clone(),
                    text,
                    String::new(),
                    String::new(),
                    None,
                    Vec::new(),
                    false,
                )
            }
        };
        let stopped = self
            .board
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .finish_run(Finish {
                name,
                result: &result,
                message: &message,
                agent: &agent,
                project: project.as_deref().unwrap_or(""),
                worktree,
                done: prompt.is_empty(),
                now: now_unix(),
            });
        if let Some(run) = stopped.run.filter(|_| !prompt.is_empty()) {
            self.enqueue(JobAsk {
                run,
                name: name.to_string(),
                prompt,
                agent,
                project,
                worktree,
            });
        }
        let again = stopped.again;
        for event in emits {
            if depth >= CHAIN_CAP {
                break;
            }
            let next = self
                .board
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .triggers(&event, now_unix(), depth.saturating_add(1));
            for name in next {
                let _ = self.launch(
                    lua,
                    Launch {
                        name: &name,
                        event: &event,
                        payload: EventPayload::default(),
                        depth: depth.saturating_add(1),
                        force: false,
                    },
                    budget,
                );
            }
        }
        if job_failed && depth < CHAIN_CAP {
            let failed = EventPayload {
                job: name.to_string(),
                error: message.clone(),
                ok: false,
                ..payload.clone()
            };
            let next = self
                .board
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .triggers("job.failed", now_unix(), depth.saturating_add(1));
            for name in next {
                let _ = self.launch(
                    lua,
                    Launch {
                        name: &name,
                        event: "job.failed",
                        payload: failed.clone(),
                        depth: depth.saturating_add(1),
                        force: false,
                    },
                    budget,
                );
            }
        }
        if again {
            let _ = self.launch(
                lua,
                Launch {
                    name,
                    event,
                    payload,
                    depth,
                    force: false,
                },
                budget,
            );
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct LoadedState {
    pub(super) jobs: Vec<Saved>,
    pub(super) runs: Vec<Run>,
}
