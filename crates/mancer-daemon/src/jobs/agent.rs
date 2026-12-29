use super::launch::LoadedState;
use super::*;

impl JobHost {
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

    pub(super) fn write_agent(&self, lua: &Runtime, draft: &AgentDraft) -> Result<(), String> {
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

    pub(super) fn delete_agent(
        &self,
        lua: &Runtime,
        name: &str,
        agent: &str,
    ) -> Result<(), String> {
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

    pub(super) fn store(&self) -> Result<(), String> {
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

pub(super) fn job_path(dir: &Path, name: &str) -> Result<PathBuf, String> {
    if !valid_name(name) {
        return Err("invalid job name".to_string());
    }
    Ok(dir.join("automations").join(format!("{name}.lua")))
}

pub(super) fn is_managed(path: &Path) -> Result<bool, String> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(format!("failed to read {}: {error}", path.display())),
    };
    Ok(text.starts_with("-- @mancer managed\n"))
}

pub(super) fn write_job(path: &Path, body: &str) -> Result<(), String> {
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

pub(super) fn restore_file(path: &Path, backup: Option<&[u8]>) -> Result<(), String> {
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

pub(super) fn reload_jobs(lua: &Runtime) -> Result<(), String> {
    match lua.reload_if_changed() {
        Ok(Reload::Failed(message)) => Err(message),
        Ok(Reload::Same | Reload::Applied) => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

pub(super) fn hold_review(board: &mut Board, lua: &Runtime, known: &[String]) {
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
        .any(|name| name == super::super::chief::ideas::WEEKLY_IDEAS_JOB_NAME)
    {
        let _ = board.pause(super::super::chief::ideas::WEEKLY_IDEAS_JOB_NAME);
    }
}

pub(super) fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

pub(super) fn state_path(dir: &Path) -> PathBuf {
    dir.join("automations").join("state.json")
}

pub(super) fn load_state(dir: &Path) -> Result<LoadedState, String> {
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

pub(super) fn write_state(dir: &Path, saved: &[Saved], runs: &[Run]) -> Result<(), String> {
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
