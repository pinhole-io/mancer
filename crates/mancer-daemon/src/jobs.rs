//! Socket methods for schedules and triggers.
//!
//! The callback runs on the Lua thread. A session request is recorded.
//! The daemon starts that worker later. `mancer.notify.whatsapp` is recorded
//! and is not sent.

use std::collections::VecDeque;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use mancer_lua::{EventPayload, Reload, Runtime};
use mancer_protocol::valid_job_target;
use mancer_schedule::{
    Board, CHAIN_CAP, Finish, Row, Run, Saved, format_unix, parse_catch_up, parse_overlap,
    parse_rate, parse_when, rate_label, read_header, schedule_label, valid_event_name, valid_name,
};

const FIRE_BUDGET: u32 = 16;
const ASK_CAP: usize = 8;
const AGENT_CAP: usize = 16;
const AUDIT_CAP: u64 = 65_536;

pub struct JobAsk {
    pub run: u64,
    pub name: String,
    pub prompt: String,
    pub agent: String,
    pub project: Option<String>,
    pub worktree: bool,
}

struct Launch<'a> {
    name: &'a str,
    event: &'a str,
    payload: EventPayload,
    depth: u32,
    force: bool,
}

pub struct JobHost {
    board: Mutex<Board>,
    asks: Mutex<VecDeque<JobAsk>>,
    config_dir: Option<PathBuf>,
    paused_all: AtomicBool,
    jobs_off: AtomicBool,
}

pub struct AgentDraft {
    pub name: String,
    pub kind: String,
    pub when: String,
    pub prompt: String,
    pub project: String,
    pub agent: String,
    pub target_agent: String,
    pub reason: String,
    pub worktree: bool,
}

pub struct JobDraft {
    pub name: String,
    pub when: String,
    pub catch_up: String,
    pub overlap: String,
    pub rate: String,
    pub prompt: String,
    pub project: String,
    pub agent: String,
    pub worktree: bool,
    pub previous: String,
}

pub enum JobOp {
    List,
    Run(String),
    Pause(String),
    Resume(String),
    Save(JobDraft),
    Remove(String),
}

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

    fn launch(&self, lua: &Runtime, call: Launch<'_>, budget: &mut u32) -> Result<(), String> {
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

    fn save(&self, lua: &Runtime, draft: &JobDraft) -> Result<(), String> {
        if !self.jobs_enabled() {
            return Err("jobs are off".to_string());
        }
        let Some(dir) = self.config_dir.as_deref() else {
            return Err("job files need a config directory".to_string());
        };
        let body = render_job(draft)?;
        let path = job_path(dir, &draft.name)?;
        if !draft.previous.is_empty() && draft.previous != draft.name {
            let old = job_path(dir, &draft.previous)?;
            let backup = fs::read(&old)
                .map_err(|error| format!("failed to read {}: {error}", old.display()))?;
            if !is_managed(&old)? {
                return Err("the previous job file is custom".to_string());
            }
            if path.exists() {
                return Err("a job file already uses that name".to_string());
            }
            fs::remove_file(&old)
                .map_err(|error| format!("failed to write {}: {error}", old.display()))?;
            if let Err(error) = write_job(&path, &body).and_then(|_| reload_jobs(lua)) {
                let _ = fs::remove_file(&path);
                restore_file(&old, Some(&backup))?;
                let _ = reload_jobs(lua);
                return Err(error);
            }
        } else {
            let backup = fs::read(&path).ok();
            if backup.is_some() && !is_managed(&path)? {
                return Err("this job file is custom".to_string());
            }
            write_job(&path, &body)?;
            if let Err(error) = reload_jobs(lua) {
                restore_file(&path, backup.as_deref())?;
                let _ = reload_jobs(lua);
                return Err(error);
            }
        }
        self.adopt(lua)?;
        self.store()
    }

    fn remove(&self, lua: &Runtime, name: &str) -> Result<(), String> {
        let Some(dir) = self.config_dir.as_deref() else {
            return Err("job files need a config directory".to_string());
        };
        let path = job_path(dir, name)?;
        if !path.is_file() {
            return Err("job file is missing".to_string());
        }
        if !is_managed(&path)? {
            return Err("this job file is custom".to_string());
        }
        let backup = fs::read(&path)
            .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
        fs::remove_file(&path)
            .map_err(|error| format!("failed to write {}: {error}", path.display()))?;
        if let Err(error) = reload_jobs(lua) {
            restore_file(&path, Some(&backup))?;
            let _ = reload_jobs(lua);
            return Err(error);
        }
        self.adopt(lua)?;
        self.store()
    }

    fn adopt(&self, lua: &Runtime) -> Result<(), String> {
        let specs = lua.jobs().map_err(|error| error.to_string())?;
        let mut board = self
            .board
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let saved = board.saved();
        let known: Vec<String> = saved.iter().map(|row| row.name.clone()).collect();
        board.reconcile(specs, &saved);
        hold_review(&mut board, lua, &known);
        Ok(())
    }

    pub fn take_ask(&self) -> Option<JobAsk> {
        if !self.jobs_enabled() {
            return None;
        }
        self.asks
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .pop_front()
    }

    pub fn restore_ask(&self, ask: JobAsk) {
        self.asks
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .push_front(ask);
    }

    pub fn bind_thread(&self, run: u64, thread: &str) -> Result<(), String> {
        self.board
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .bind_thread(run, thread);
        self.store()
    }

    pub fn set_target(&self, run: u64, agent: &str, project: &str) -> Result<(), String> {
        self.board
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .set_target(run, agent, project);
        self.store()
    }

    pub fn answer(&self, run: u64, response: &str) -> Result<(), String> {
        let found = self
            .board
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .answer(run, response);
        if !found {
            return Err("the run is missing".to_string());
        }
        match self.store() {
            Ok(()) => Ok(()),
            Err(error) => {
                let failed = format!("failed: {error}");
                let _ = self
                    .board
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner())
                    .answer(run, &failed);
                Err(failed)
            }
        }
    }

    fn enqueue(&self, ask: JobAsk) {
        let mut asks = self
            .asks
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if asks.len() >= ASK_CAP {
            let run = ask.run;
            drop(asks);
            let _ = self.answer(run, "the run queue is full");
            return;
        }
        asks.push_back(ask);
    }

    fn listed_runs(&self) -> Vec<serde_json::Value> {
        let board = self
            .board
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        run_rows(&board)
    }

    fn rows(&self) -> Vec<serde_json::Value> {
        let dir = self.config_dir.clone();
        self.board
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .rows(now_unix())
            .into_iter()
            .map(|row| row_json(dir.as_deref(), row))
            .collect()
    }

    pub fn pause_all(&self) {
        self.paused_all.store(true, Ordering::Relaxed);
    }

    pub fn resume_all(&self) {
        self.paused_all.store(false, Ordering::Relaxed);
    }

    pub fn paused_all(&self) -> bool {
        self.paused_all.load(Ordering::Relaxed)
    }

    pub(crate) fn set_jobs_enabled(&self, on: bool) {
        self.jobs_off.store(!on, Ordering::Relaxed);
    }

    pub(crate) fn jobs_enabled(&self) -> bool {
        !self.jobs_off.load(Ordering::Relaxed)
    }

    pub fn save_agent(&self, lua: &Runtime, draft: &AgentDraft) -> Result<(), String> {
        let result = self.write_agent(lua, draft);
        self.audit("automations.save", &draft.name, result.is_ok())?;
        result
    }

    pub fn remove_agent(&self, lua: &Runtime, name: &str, agent: &str) -> Result<(), String> {
        let result = self.delete_agent(lua, name, agent);
        self.audit("automations.remove", name, result.is_ok())?;
        result
    }

    pub fn audit(&self, tool: &str, target: &str, ok: bool) -> Result<(), String> {
        let Some(dir) = self.config_dir.as_deref() else {
            return Ok(());
        };
        append_audit(dir, tool, target, ok)
    }

    fn write_agent(&self, lua: &Runtime, draft: &AgentDraft) -> Result<(), String> {
        let Some(dir) = self.config_dir.as_deref() else {
            return Err("job files need a config directory".to_string());
        };
        let body = render_agent(draft)?;
        let path = agent_path(dir, &draft.name)?;
        if path.is_file() {
            let text = fs::read_to_string(&path)
                .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
            let owner = read_header(&text).created_by;
            if owner != draft.agent {
                return Err("another agent owns this job".to_string());
            }
        } else if agent_count(dir, &draft.agent)? >= AGENT_CAP {
            return Err("an agent can own 16 jobs".to_string());
        }
        let backup = fs::read(&path).ok();
        write_job(&path, &body)?;
        if let Err(error) = reload_jobs(lua) {
            restore_file(&path, backup.as_deref())?;
            let _ = reload_jobs(lua);
            return Err(error);
        }
        self.adopt(lua)?;
        self.store()
    }

    fn delete_agent(&self, lua: &Runtime, name: &str, agent: &str) -> Result<(), String> {
        let Some(dir) = self.config_dir.as_deref() else {
            return Err("job files need a config directory".to_string());
        };
        if !valid_name(agent) {
            return Err("invalid agent name".to_string());
        }
        let path = agent_path(dir, name)?;
        if !path.is_file() {
            return Err("job file is missing".to_string());
        }
        let text = fs::read_to_string(&path)
            .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
        if read_header(&text).created_by != agent {
            return Err("another agent owns this job".to_string());
        }
        let backup = text.into_bytes();
        fs::remove_file(&path)
            .map_err(|error| format!("failed to write {}: {error}", path.display()))?;
        if let Err(error) = reload_jobs(lua) {
            restore_file(&path, Some(&backup))?;
            let _ = reload_jobs(lua);
            return Err(error);
        }
        self.adopt(lua)?;
        self.store()
    }

    fn store(&self) -> Result<(), String> {
        let Some(dir) = self.config_dir.as_deref() else {
            return Ok(());
        };
        let board = self
            .board
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        write_state(dir, &board.saved(), board.runs())
    }
}

fn requeue(board: &Board) -> VecDeque<JobAsk> {
    let mut asks = VecDeque::new();
    for run in board.runs().iter().rev().filter(|run| !run.done) {
        if asks.len() >= ASK_CAP {
            break;
        }
        asks.push_back(JobAsk {
            run: run.id,
            name: run.name.clone(),
            prompt: run.message.clone(),
            agent: run.agent.clone(),
            project: (!run.project.is_empty()).then(|| run.project.clone()),
            worktree: run.worktree,
        });
    }
    asks
}

fn run_rows(board: &Board) -> Vec<serde_json::Value> {
    board
        .runs()
        .iter()
        .map(|run| {
            let row = mancer_protocol::JobRun {
                name: run.name.clone(),
                at: format_unix(run.unix),
                message: run.message.clone(),
                response: run.response.clone(),
                thread: run.thread.clone(),
                agent: run.agent.clone(),
                done: run.done,
            };
            serde_json::to_value(&row).unwrap_or_else(|_| serde_json::json!({}))
        })
        .collect()
}

fn row_json(_dir: Option<&Path>, row: Row) -> serde_json::Value {
    let status = mancer_protocol::JobStatus {
        id: row.name.clone(),
        name: row.name.clone(),
        when: row.when.clone(),
        next: row.next.clone(),
        last_result: row.last_result.clone(),
        paused: row.paused,
        owner: row.owner.clone(),
        created_by: row.created_by.clone(),
        session: row.session.clone(),
        kind: if row.schedule {
            "schedule".to_string()
        } else {
            "event".to_string()
        },
        catch_up: row.catch_up.clone(),
        overlap: row.overlap.clone(),
        rate: row.rate.clone(),
        prompt: row.prompt.clone(),
        project: row.project.clone(),
        agent: row.agent.clone(),
        worktree: row.worktree,
        managed: row.schedule && row.owner == "user" && !row.prompt.is_empty(),
    };
    serde_json::to_value(&status).unwrap_or_else(|_| serde_json::json!({}))
}

fn render_job(draft: &JobDraft) -> Result<String, String> {
    if !valid_name(&draft.name) {
        return Err("invalid job name".to_string());
    }
    if draft.prompt.len() > 4_096 || draft.project.len() > 4_096 {
        return Err("a job field is too long".to_string());
    }
    if draft.project.contains(['\0', '\n', '\r']) || draft.prompt.contains('\0') {
        return Err("invalid session field".to_string());
    }
    let target_agent = if draft.agent.is_empty() {
        "mine"
    } else {
        draft.agent.as_str()
    };
    if !valid_job_target(target_agent) {
        return Err("invalid session agent".to_string());
    }
    let schedule = parse_when(&draft.when).map_err(|error| error.to_string())?;
    let catch_up = parse_catch_up(&draft.catch_up).map_err(|error| error.to_string())?;
    let overlap = parse_overlap(&draft.overlap).map_err(|error| error.to_string())?;
    let rate = parse_rate(&draft.rate).map_err(|error| error.to_string())?;
    Ok(format!(
        "-- @mancer managed\nmancer.every({}, {{\n  name = {},\n  catch_up = {},\n  overlap = {},\n  rate = {},\n}}, function(ctx)\n  ctx:session({{\n    agent = {},\n    project = {},\n    prompt = {},\n    worktree = {},\n  }})\nend)\n",
        lua_quote(&schedule_label(&schedule)),
        lua_quote(&draft.name),
        lua_quote(catch_up.as_str()),
        lua_quote(overlap.as_str()),
        lua_quote(&rate_label(rate)),
        lua_quote(target_agent),
        lua_quote(&draft.project),
        lua_quote(&draft.prompt),
        lua_bool(draft.worktree),
    ))
}

fn lua_bool(value: bool) -> &'static str {
    if value { "true" } else { "false" }
}

fn lua_quote(text: &str) -> String {
    let mut out = String::from("\"");
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

fn render_agent(draft: &AgentDraft) -> Result<String, String> {
    if !valid_name(&draft.name) || !valid_name(&draft.agent) {
        return Err("invalid job name".to_string());
    }
    let target_agent = if draft.target_agent.is_empty() {
        "mine"
    } else {
        draft.target_agent.as_str()
    };
    if !valid_job_target(target_agent) {
        return Err("invalid session agent".to_string());
    }
    if draft.prompt.len() > 4_096 || draft.project.len() > 4_096 || draft.reason.len() > 120 {
        return Err("a job field is too long".to_string());
    }
    if draft.project.contains(['\0', '\n', '\r'])
        || draft.prompt.contains('\0')
        || draft.reason.contains(['\0', '\n', '\r'])
    {
        return Err("invalid session field".to_string());
    }
    let header = format!(
        "-- @mancer created_by {}\n-- @mancer session mcp\n-- @mancer reason {}\n",
        draft.agent, draft.reason
    );
    let body = match draft.kind.as_str() {
        "schedule" => {
            let schedule = parse_when(&draft.when).map_err(|error| error.to_string())?;
            format!(
                "mancer.every({}, {{\n  name = {},\n  catch_up = \"once\",\n  overlap = \"skip\",\n  rate = \"1m\",\n}}, function(ctx)\n  ctx:session({{\n    agent = {},\n    project = {},\n    prompt = {},\n    worktree = {},\n  }})\nend)\n",
                lua_quote(&schedule_label(&schedule)),
                lua_quote(&draft.name),
                lua_quote(target_agent),
                lua_quote(&draft.project),
                lua_quote(&draft.prompt),
                lua_bool(draft.worktree),
            )
        }
        "event" => {
            if !valid_event_name(&draft.when) {
                return Err("invalid event name".to_string());
            }
            format!(
                "mancer.on({}, {{\n  name = {},\n}}, function(ctx, _ev)\n  ctx:session({{\n    agent = {},\n    project = {},\n    prompt = {},\n    worktree = {},\n  }})\nend)\n",
                lua_quote(&draft.when),
                lua_quote(&draft.name),
                lua_quote(target_agent),
                lua_quote(&draft.project),
                lua_quote(&draft.prompt),
                lua_bool(draft.worktree),
            )
        }
        _ => return Err("invalid job kind".to_string()),
    };
    Ok(format!("{header}{body}"))
}

fn agent_path(dir: &Path, name: &str) -> Result<PathBuf, String> {
    if !valid_name(name) {
        return Err("invalid job name".to_string());
    }
    Ok(dir
        .join("automations")
        .join("agent")
        .join(format!("{name}.lua")))
}

fn agent_count(dir: &Path, agent: &str) -> Result<usize, String> {
    let folder = dir.join("automations").join("agent");
    if !folder.is_dir() {
        return Ok(0);
    }
    let mut count = 0;
    for entry in fs::read_dir(&folder)
        .map_err(|error| format!("failed to read {}: {error}", folder.display()))?
    {
        let path = entry
            .map_err(|error| format!("failed to read {}: {error}", folder.display()))?
            .path();
        if path.extension().is_none_or(|ext| ext != "lua") {
            continue;
        }
        let text = fs::read_to_string(&path)
            .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
        if read_header(&text).created_by == agent {
            count += 1;
        }
    }
    Ok(count)
}

fn append_audit(dir: &Path, tool: &str, target: &str, ok: bool) -> Result<(), String> {
    let folder = dir.join("automations");
    fs::create_dir_all(&folder)
        .map_err(|error| format!("failed to write {}: {error}", folder.display()))?;
    let path = folder.join("audit.log");
    let flag = if ok { "ok" } else { "err" };
    let line = format!(
        "{} {flag} {} {}\n",
        now_unix(),
        one_token(tool),
        one_token(target)
    );
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|error| format!("failed to write {}: {error}", path.display()))?;
    file.write_all(line.as_bytes())
        .map_err(|error| format!("failed to write {}: {error}", path.display()))?;
    let mut permissions = fs::metadata(&path)
        .map_err(|error| format!("failed to write {}: {error}", path.display()))?
        .permissions();
    permissions.set_mode(0o600);
    fs::set_permissions(&path, permissions)
        .map_err(|error| format!("failed to write {}: {error}", path.display()))?;
    let length = fs::metadata(&path)
        .map_err(|error| format!("failed to write {}: {error}", path.display()))?
        .len();
    if length > AUDIT_CAP {
        trim_audit(&path)?;
    }
    Ok(())
}

fn one_token(text: &str) -> String {
    let flat: String = text
        .chars()
        .map(|ch| if ch.is_whitespace() { ' ' } else { ch })
        .take(64)
        .collect();
    if flat.is_empty() {
        "-".to_string()
    } else {
        flat
    }
}

fn trim_audit(path: &Path) -> Result<(), String> {
    let text = fs::read_to_string(path)
        .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
    let start = text.len().saturating_sub(32_768);
    let tail = text[start..]
        .split_once('\n')
        .map(|(_, rest)| rest)
        .unwrap_or("");
    write_job(path, tail)
}

fn job_path(dir: &Path, name: &str) -> Result<PathBuf, String> {
    if !valid_name(name) {
        return Err("invalid job name".to_string());
    }
    Ok(dir.join("automations").join(format!("{name}.lua")))
}

fn is_managed(path: &Path) -> Result<bool, String> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(format!("failed to read {}: {error}", path.display())),
    };
    Ok(text.starts_with("-- @mancer managed\n"))
}

fn write_job(path: &Path, body: &str) -> Result<(), String> {
    let Some(folder) = path.parent() else {
        return Err("job path has no folder".to_string());
    };
    fs::create_dir_all(folder)
        .map_err(|error| format!("failed to write {}: {error}", folder.display()))?;
    let temp = folder.join(".job.lua.tmp");
    fs::write(&temp, body)
        .map_err(|error| format!("failed to write {}: {error}", temp.display()))?;
    let mut permissions = fs::metadata(&temp)
        .map_err(|error| format!("failed to write {}: {error}", temp.display()))?
        .permissions();
    permissions.set_mode(0o600);
    fs::set_permissions(&temp, permissions)
        .map_err(|error| format!("failed to write {}: {error}", temp.display()))?;
    fs::rename(&temp, path).map_err(|error| format!("failed to write {}: {error}", path.display()))
}

fn restore_file(path: &Path, backup: Option<&[u8]>) -> Result<(), String> {
    match backup {
        Some(bytes) => fs::write(path, bytes)
            .map_err(|error| format!("failed to write {}: {error}", path.display())),
        None => match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(format!("failed to write {}: {error}", path.display())),
        },
    }
}

fn reload_jobs(lua: &Runtime) -> Result<(), String> {
    match lua.reload_if_changed() {
        Ok(Reload::Failed(message)) => Err(message),
        Ok(Reload::Same | Reload::Applied) => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

fn hold_review(board: &mut Board, lua: &Runtime, known: &[String]) {
    let creators = match lua.agents() {
        Ok(agents) => agents
            .into_iter()
            .filter(|agent| agent.require_review)
            .map(|agent| agent.name)
            .collect::<Vec<_>>(),
        Err(_) => return,
    };
    if !creators.is_empty() {
        board.hold_fresh(&creators, known);
    }
    if !known
        .iter()
        .any(|name| name == super::chief::ideas::WEEKLY_IDEAS_JOB_NAME)
    {
        let _ = board.pause(super::chief::ideas::WEEKLY_IDEAS_JOB_NAME);
    }
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn state_path(dir: &Path) -> PathBuf {
    dir.join("automations").join("state.json")
}

#[derive(Default)]
struct LoadedState {
    jobs: Vec<Saved>,
    runs: Vec<Run>,
}

fn load_state(dir: &Path) -> Result<LoadedState, String> {
    let path = state_path(dir);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(LoadedState::default());
        }
        Err(error) => return Err(format!("failed to read {}: {error}", path.display())),
    };
    let value: serde_json::Value =
        serde_json::from_str(&text).map_err(|_| "job state is invalid".to_string())?;
    if value.is_array() {
        let jobs = serde_json::from_value(value).map_err(|_| "job state is invalid".to_string())?;
        return Ok(LoadedState {
            jobs,
            runs: Vec::new(),
        });
    }
    let jobs = serde_json::from_value(
        value
            .get("jobs")
            .cloned()
            .unwrap_or_else(|| serde_json::json!([])),
    )
    .map_err(|_| "job state is invalid".to_string())?;
    let runs = serde_json::from_value(
        value
            .get("runs")
            .cloned()
            .unwrap_or_else(|| serde_json::json!([])),
    )
    .map_err(|_| "job state is invalid".to_string())?;
    Ok(LoadedState { jobs, runs })
}

fn write_state(dir: &Path, saved: &[Saved], runs: &[Run]) -> Result<(), String> {
    let folder = dir.join("automations");
    fs::create_dir_all(&folder)
        .map_err(|error| format!("failed to write {}: {error}", folder.display()))?;
    let path = state_path(dir);
    let temp = folder.join(".state.json.tmp");
    let text = serde_json::to_string(&serde_json::json!({
        "jobs": saved,
        "runs": runs,
    }))
    .map_err(|_| "job state is invalid".to_string())?;
    fs::write(&temp, text)
        .map_err(|error| format!("failed to write {}: {error}", temp.display()))?;
    let mut permissions = fs::metadata(&temp)
        .map_err(|error| format!("failed to write {}: {error}", temp.display()))?
        .permissions();
    permissions.set_mode(0o600);
    fs::set_permissions(&temp, permissions)
        .map_err(|error| format!("failed to write {}: {error}", temp.display()))?;
    fs::rename(&temp, &path)
        .map_err(|error| format!("failed to write {}: {error}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Arc;

    use mancer_lua::InMemoryStore;
    use serde_json::Value;

    use super::*;

    fn draft(name: &str, previous: &str) -> JobDraft {
        JobDraft {
            name: name.to_string(),
            when: "daily 08:00".to_string(),
            catch_up: "once".to_string(),
            overlap: "skip".to_string(),
            rate: "60s".to_string(),
            prompt: "say \"hi\"".to_string(),
            project: "/srv/acme".to_string(),
            agent: "bot:qa-1".to_string(),
            worktree: true,
            previous: previous.to_string(),
        }
    }

    #[test]
    fn a_saved_job_round_trips_and_a_custom_file_stays() -> Result<(), String> {
        let dir = std::env::temp_dir().join(format!("mancer-job-ui-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
        let lua = Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()))
            .map_err(|error| error.to_string())?;
        let host = JobHost::open(&lua, Some(dir.clone()))?;
        host.run(&lua, JobOp::Save(draft("triage", "")))?;
        let path = dir.join("automations").join("triage.lua");
        let mode = fs::metadata(&path)
            .map_err(|error| error.to_string())?
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        let listed = host.run(&lua, JobOp::List)?;
        let job = &listed["jobs"][0];
        assert_eq!(job["prompt"], Value::String("say \"hi\"".to_string()));
        assert_eq!(job["project"], "/srv/acme");
        assert_eq!(job["agent"], "bot:qa-1");
        assert_eq!(job["worktree"], true);
        assert_eq!(job["managed"], true);
        assert_eq!(job["rate"], "1m");
        let custom = dir.join("automations").join("custom.lua");
        fs::write(
            &custom,
            "mancer.every(\"hourly\", { name = \"custom\" }, function() end)\n",
        )
        .map_err(|error| error.to_string())?;
        let refused = host.run(&lua, JobOp::Save(draft("custom", "")));
        assert!(refused.is_err());
        assert!(
            fs::read_to_string(&custom)
                .map_err(|error| error.to_string())?
                .contains("hourly")
        );
        host.run(&lua, JobOp::Save(draft("morning", "triage")))?;
        assert!(!path.exists());
        host.run(&lua, JobOp::Remove("morning".to_string()))?;
        assert!(host.run(&lua, JobOp::Save(draft("../x", ""))).is_err());
        host.run(&lua, JobOp::Save(draft("triage", "")))?;
        host.run(&lua, JobOp::Run("triage".to_string()))?;
        let listed = host.run(&lua, JobOp::List)?;
        assert_eq!(listed["runs"][0]["name"], "triage");
        assert_eq!(listed["runs"][0]["message"], "say \"hi\"");
        assert_eq!(listed["runs"][0]["agent"], "bot:qa-1");
        assert_eq!(listed["runs"][0]["done"], false);
        assert_eq!(listed["runs"][0]["response"], "");
        let host = JobHost::open(&lua, Some(dir.clone()))?;
        let listed = host.run(&lua, JobOp::List)?;
        assert_eq!(listed["runs"][0]["message"], "say \"hi\"");
        assert_eq!(listed["runs"][0]["agent"], "bot:qa-1");
        assert_eq!(listed["runs"][0]["done"], false);
        let ask = host.take_ask().ok_or_else(|| "missing ask".to_string())?;
        assert_eq!(ask.agent, "bot:qa-1");
        assert_eq!(ask.project.as_deref(), Some("/srv/acme"));
        assert!(ask.worktree);
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    fn agent_draft(name: &str) -> AgentDraft {
        AgentDraft {
            name: name.to_string(),
            kind: "schedule".to_string(),
            when: "daily 08:00".to_string(),
            prompt: "check the logs".to_string(),
            project: "acme".to_string(),
            agent: "harn".to_string(),
            target_agent: "mine".to_string(),
            reason: "watch".to_string(),
            worktree: false,
        }
    }

    #[test]
    fn an_agent_job_is_tagged_capped_and_paused() -> Result<(), String> {
        let dir = std::env::temp_dir().join(format!("mancer-agent-job-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
        let lua = Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()))
            .map_err(|error| error.to_string())?;
        let host = JobHost::open(&lua, Some(dir.clone()))?;
        host.save_agent(&lua, &agent_draft("watch"))?;
        let listed = host.run(&lua, JobOp::List)?;
        assert_eq!(listed["jobs"][0]["created_by"], "harn");
        let audit = fs::read_to_string(dir.join("automations").join("audit.log"))
            .map_err(|error| error.to_string())?;
        assert!(audit.contains("automations.save watch"));
        assert!(!audit.contains("check the logs"));
        let mut other = agent_draft("watch");
        other.agent = "other".to_string();
        assert!(host.save_agent(&lua, &other).is_err());
        host.pause_all();
        assert!(host.run(&lua, JobOp::Run("watch".to_string())).is_err());
        host.resume_all();
        for index in 0..AGENT_CAP {
            let mut draft = agent_draft(&format!("job{index}"));
            if index == 0 {
                draft.name = "watch".to_string();
            }
            host.save_agent(&lua, &draft)?;
        }
        assert!(host.save_agent(&lua, &agent_draft("extra")).is_err());
        assert!(host.save_agent(&lua, &agent_draft("../x")).is_err());
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn an_agent_job_keeps_the_worktree_flag() -> Result<(), String> {
        let dir = std::env::temp_dir().join(format!("mancer-agent-tree-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
        let lua = Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()))
            .map_err(|error| error.to_string())?;
        let host = JobHost::open(&lua, Some(dir.clone()))?;
        let mut tree = agent_draft("trees");
        tree.worktree = true;
        tree.target_agent = "chief".to_string();
        host.save_agent(&lua, &tree)?;
        let text = fs::read_to_string(dir.join("automations").join("agent").join("trees.lua"))
            .map_err(|error| error.to_string())?;
        assert!(text.contains("worktree = true"));
        assert!(text.contains("agent = \"chief\""));
        let fired = lua
            .fire_job("trees", "", "")
            .map_err(|error| error.to_string())?;
        assert!(fired.worktree);
        assert_eq!(fired.agent, "chief");
        host.run(&lua, JobOp::Run("trees".to_string()))?;
        let host = JobHost::open(&lua, Some(dir.clone()))?;
        let ask = host.take_ask().ok_or_else(|| "missing ask".to_string())?;
        assert!(ask.worktree);
        assert_eq!(ask.agent, "chief");
        assert_eq!(ask.prompt, "check the logs");
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn a_job_list_frame_runs_without_a_socket() -> Result<(), String> {
        let frame = mancer_protocol::ClientFrame::JobList {
            id: 1,
            session_id: mancer_protocol::SessionId::new("desk")
                .map_err(|error| error.to_string())?,
        };
        let mancer_protocol::ClientFrame::JobList { .. } = frame else {
            return Err("expected job list frame".to_string());
        };
        let lua = Runtime::open(None, Arc::new(InMemoryStore::default()))
            .map_err(|error| error.to_string())?;
        let host = JobHost::open(&lua, None)?;
        let listed = host.run(&lua, JobOp::List)?;
        assert!(listed.get("jobs").is_some());
        assert!(listed.get("runs").is_some());
        Ok(())
    }

    #[test]
    fn jobs_off_skips_the_tick_and_refuses_run_and_save() -> Result<(), String> {
        let dir = std::env::temp_dir().join(format!("mancer-jobs-off-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
        let lua = Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()))
            .map_err(|error| error.to_string())?;
        let host = JobHost::open(&lua, Some(dir.clone()))?;
        host.set_jobs_enabled(false);
        assert!(
            host.tick(&lua)
                .map_err(|error| error.to_string())?
                .is_empty()
        );
        assert!(host.run(&lua, JobOp::Run("watch".to_string())).is_err());
        let saved = host.run(&lua, JobOp::Save(draft("watch", "")));
        assert!(saved.is_err());
        let again = JobHost::open(&lua, Some(dir.clone()))?;
        assert!(again.jobs_enabled());
        again.set_jobs_enabled(false);
        assert!(
            again
                .tick(&lua)
                .map_err(|error| error.to_string())?
                .is_empty()
        );
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn jobs_off_does_not_set_the_global_pause() -> Result<(), String> {
        let lua = Runtime::open(None, Arc::new(InMemoryStore::default()))
            .map_err(|error| error.to_string())?;
        let host = JobHost::open(&lua, None)?;
        host.set_jobs_enabled(false);
        assert!(!host.jobs_enabled());
        assert!(
            !host.paused_all(),
            "turning jobs off must not pause delegated prompts"
        );
        host.pause_all();
        assert!(host.paused_all());
        host.set_jobs_enabled(true);
        assert!(host.jobs_enabled());
        assert!(
            host.paused_all(),
            "turning jobs on must not resume an explicit pause"
        );
        Ok(())
    }

    #[test]
    fn a_turn_event_fires_the_matching_job() -> Result<(), String> {
        let dir = std::env::temp_dir().join(format!("mancer-job-event-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let automations = dir.join("automations");
        fs::create_dir_all(&automations).map_err(|error| error.to_string())?;
        fs::write(
            automations.join("watch.lua"),
            "mancer.on(\"turn.finished\", { name = \"watch\" }, function(ctx, ev)\n  ctx:session({ agent = \"mine\", prompt = ev.agent })\nend)\n",
        )
        .map_err(|error| error.to_string())?;
        let lua = Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()))
            .map_err(|error| error.to_string())?;
        let host = JobHost::open(&lua, Some(dir.clone()))?;
        host.emit_event(
            &lua,
            "turn.finished",
            &EventPayload {
                agent: "harn".to_string(),
                ok: true,
                ..EventPayload::default()
            },
        )?;
        let ask = host.take_ask().ok_or_else(|| "missing ask".to_string())?;
        assert_eq!(ask.prompt, "harn");
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn require_review_pauses_a_new_agent_job_until_resume() -> Result<(), String> {
        let dir = std::env::temp_dir().join(format!("mancer-job-review-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("automations/agent")).map_err(|error| error.to_string())?;
        fs::write(
            dir.join("agents.lua"),
            "mancer.agent({ name = \"harn\", argv = { \"harn\", \"acp\" }, require_review = true })\n",
        )
        .map_err(|error| error.to_string())?;
        fs::write(
            dir.join("automations/agent/watch.lua"),
            "-- @mancer created_by harn\n-- @mancer session thread-1\n-- @mancer reason watch\nmancer.on(\"service.crashed\", { name = \"watch\" }, function(ctx, ev)\n  ctx:session({ agent = \"mine\", prompt = ev.service.name })\nend)\n",
        )
        .map_err(|error| error.to_string())?;
        let lua = Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()))
            .map_err(|error| error.to_string())?;
        let host = JobHost::open(&lua, Some(dir.clone()))?;
        let listed = host.run(&lua, JobOp::List)?;
        assert_eq!(listed["jobs"][0]["paused"], true);
        host.run(&lua, JobOp::Resume("watch".to_string()))?;
        let host = JobHost::open(&lua, Some(dir.clone()))?;
        let listed = host.run(&lua, JobOp::List)?;
        assert_eq!(listed["jobs"][0]["paused"], false);
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn weekly_ideas_automation_starts_paused_until_resumed() -> Result<(), String> {
        let dir = std::env::temp_dir().join(format!("mancer-weekly-ideas-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        crate::config_seed::prepare_config_dir(&dir).map_err(|error| error.to_string())?;
        let lua = Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()))
            .map_err(|error| error.to_string())?;
        let host = JobHost::open(&lua, Some(dir.clone()))?;
        let listed = host.run(&lua, JobOp::List)?;
        let jobs = listed["jobs"].as_array().ok_or("missing jobs array")?;
        let weekly = jobs
            .iter()
            .find(|job| job["name"] == crate::chief::ideas::WEEKLY_IDEAS_JOB_NAME)
            .ok_or("missing weekly-ideas job")?;
        assert_eq!(weekly["paused"], true);
        assert_eq!(weekly["when"], "0 9 * * 1");

        host.run(
            &lua,
            JobOp::Resume(crate::chief::ideas::WEEKLY_IDEAS_JOB_NAME.to_string()),
        )?;
        let host = JobHost::open(&lua, Some(dir.clone()))?;
        let listed = host.run(&lua, JobOp::List)?;
        let weekly = listed["jobs"]
            .as_array()
            .ok_or("missing jobs array")?
            .iter()
            .find(|job| job["name"] == crate::chief::ideas::WEEKLY_IDEAS_JOB_NAME)
            .ok_or("missing weekly-ideas job")?;
        assert_eq!(weekly["paused"], false);
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }
}
