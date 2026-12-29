use super::types::{FileLedger, LoadSlots, SlotSnap};
use super::*;

impl Runtime {
    pub fn decide(
        &self,
        kind: ToolKind,
        command: Option<&str>,
        paths: &[PathBuf],
        project: &Path,
    ) -> Result<Outcome, LuaError> {
        self.decide_query(DecideQuery::basic(
            kind,
            command.map(str::to_string),
            paths.to_vec(),
            project.to_path_buf(),
        ))
    }

    pub async fn decide_async(
        &self,
        kind: ToolKind,
        command: Option<&str>,
        paths: &[PathBuf],
        project: &Path,
    ) -> Result<Outcome, LuaError> {
        self.decide_query_async(DecideQuery::basic(
            kind,
            command.map(str::to_string),
            paths.to_vec(),
            project.to_path_buf(),
        ))
        .await
    }

    pub fn decide_query(&self, query: DecideQuery) -> Result<Outcome, LuaError> {
        match self.call(JobKind::Decide(query))? {
            JobReply::Decide(outcome) => Ok(outcome),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub async fn decide_query_async(&self, query: DecideQuery) -> Result<Outcome, LuaError> {
        match self.call_async(JobKind::Decide(query)).await? {
            JobReply::Decide(outcome) => Ok(outcome),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub fn permission_wait(&self) -> Result<(Duration, Decision), LuaError> {
        self.permission_wait_for(WaitScope {
            agent: None,
            bot_id: None,
            source: PermissionSource::Manual,
            project: PathBuf::new(),
        })
    }

    pub async fn permission_wait_async(&self) -> Result<(Duration, Decision), LuaError> {
        self.permission_wait_for_async(WaitScope {
            agent: None,
            bot_id: None,
            source: PermissionSource::Manual,
            project: PathBuf::new(),
        })
        .await
    }

    pub fn permission_wait_for(&self, scope: WaitScope) -> Result<(Duration, Decision), LuaError> {
        match self.call(JobKind::Wait(scope))? {
            JobReply::Wait {
                timeout,
                unanswered,
            } => Ok((timeout, unanswered)),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub async fn permission_wait_for_async(
        &self,
        scope: WaitScope,
    ) -> Result<(Duration, Decision), LuaError> {
        match self.call_async(JobKind::Wait(scope)).await? {
            JobReply::Wait {
                timeout,
                unanswered,
            } => Ok((timeout, unanswered)),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub(super) fn call(&self, kind: JobKind) -> Result<JobReply, LuaError> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.enqueue(Job {
            kind,
            reply: ReplyTx::Sync(reply_tx),
        })?;
        match reply_rx.recv_timeout(Duration::from_secs(3)) {
            Ok(result) => result,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                self.restart()?;
                Err(LuaError::Message(
                    "the hook exceeded its time budget".to_string(),
                ))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(LuaError::Stopped),
        }
    }

    pub(super) async fn call_async(&self, kind: JobKind) -> Result<JobReply, LuaError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.enqueue(Job {
            kind,
            reply: ReplyTx::Async(reply_tx),
        })?;
        match tokio::time::timeout(Duration::from_secs(3), reply_rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(LuaError::Stopped),
            Err(_) => {
                self.restart()?;
                Err(LuaError::Message(
                    "the hook exceeded its time budget".to_string(),
                ))
            }
        }
    }

    pub(super) fn enqueue(&self, job: Job) -> Result<(), LuaError> {
        let guard = self.tx.lock().unwrap_or_else(|poison| poison.into_inner());
        let tx = guard.as_ref().ok_or(LuaError::Stopped)?;
        tx.send(job).map_err(|_| LuaError::Stopped)
    }

    pub(super) fn restart(&self) -> Result<(), LuaError> {
        {
            let mut guard = self.tx.lock().unwrap_or_else(|poison| poison.into_inner());
            guard.take();
        }
        {
            let mut thread = self
                .thread
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            drop(thread.take());
        }
        let (tx, rx) = mpsc::channel();
        let config_dir = self.config_dir.clone();
        let memory = Arc::clone(&self.memory);
        let resilient = self.resilient;
        let thread = std::thread::Builder::new()
            .name("mancer-lua".to_string())
            .spawn(move || thread_main(rx, config_dir, memory, resilient))
            .map_err(|source| LuaError::Io {
                path: PathBuf::from("mancer-lua"),
                source,
            })?;
        *self.tx.lock().unwrap_or_else(|poison| poison.into_inner()) = Some(tx);
        *self
            .thread
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = Some(thread);
        Ok(())
    }
}

pub(super) fn thread_main(
    rx: Receiver<Job>,
    config_dir: Option<PathBuf>,
    memory: Arc<dyn MemoryStore>,
    resilient: bool,
) {
    let loaded = match Loaded::open(config_dir.as_deref(), Arc::clone(&memory), resilient) {
        Ok(loaded) => loaded,
        Err(error) => {
            while let Ok(job) = rx.recv() {
                job.reply.send(Err(LuaError::Message(error.to_string())));
            }
            return;
        }
    };
    let seen_read_failed = read_failures(&loaded);
    let reported = loaded.issues.clone();
    let mut engine = Engine {
        config_dir,
        memory,
        loaded,
        last_failed_files: None,
        seen_read_failed,
        reported,
    };
    while let Ok(job) = rx.recv() {
        let reply = engine.handle(job.kind);
        job.reply.send(reply);
    }
}

pub(super) fn issue_lines(message: &str) -> Vec<String> {
    let lines: Vec<String> = message
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect();
    if lines.is_empty() {
        vec!["lua config failed".to_string()]
    } else {
        lines
    }
}

pub(super) fn read_failures(loaded: &Loaded) -> BTreeSet<PathBuf> {
    loaded
        .failed_paths
        .iter()
        .filter(|path| !loaded.files.iter().any(|(file, _)| file == *path))
        .cloned()
        .collect()
}

pub(super) fn job_names(lua: &Lua) -> Result<Vec<String>, LuaError> {
    let funcs: Table = lua
        .named_registry_value("mancer_job_fns")
        .map_err(lua_message)?;
    let mut names = Vec::new();
    for pair in funcs.pairs::<String, Value>() {
        let (key, _) = pair.map_err(lua_message)?;
        names.push(key);
    }
    Ok(names)
}

pub(super) fn keep_file(
    lenient: bool,
    path: &Path,
    snap: &SlotSnap,
    lua: &Lua,
    slots: &LoadSlots,
    result: Result<(), LuaError>,
    ledger: &mut FileLedger,
) -> Result<(), LuaError> {
    match result {
        Ok(()) => {
            ledger.valid_paths.insert(path.to_path_buf());
            Ok(())
        }
        Err(error) => {
            slots.restore(lua, snap)?;
            ledger.failed_paths.insert(path.to_path_buf());
            let issue = format!("{}: {error}", path.display());
            if lenient {
                ledger.issues.push(issue);
                Ok(())
            } else {
                Err(LuaError::Message(issue))
            }
        }
    }
}
