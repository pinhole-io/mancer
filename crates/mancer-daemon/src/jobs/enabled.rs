use super::agent::{hold_review, is_managed, job_path, reload_jobs, restore_file};
use super::*;

impl JobHost {
    pub(super) fn save(&self, lua: &Runtime, draft: &JobDraft) -> Result<(), String> {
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

    pub(super) fn remove(&self, lua: &Runtime, name: &str) -> Result<(), String> {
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

    pub(super) fn adopt(&self, lua: &Runtime) -> Result<(), String> {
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

    pub(super) fn enqueue(&self, ask: JobAsk) {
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

    pub(super) fn listed_runs(&self) -> Vec<serde_json::Value> {
        let board = self
            .board
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        run_rows(&board)
    }

    pub(super) fn rows(&self) -> Vec<serde_json::Value> {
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
}
