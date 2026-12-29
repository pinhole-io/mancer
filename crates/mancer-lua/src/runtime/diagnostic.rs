use super::decide::{issue_lines, thread_main};
use super::finish::with_budget;
use super::*;

impl Runtime {
    pub fn open(
        config_dir: Option<PathBuf>,
        memory: Arc<dyn MemoryStore>,
    ) -> Result<Self, LuaError> {
        Self::start(config_dir, memory, false)
    }

    /// Load every config file that parses. A broken file is skipped.
    ///
    /// Missing permissions fall back to the balanced preset.
    pub fn open_resilient(
        config_dir: Option<PathBuf>,
        memory: Arc<dyn MemoryStore>,
    ) -> Result<Self, LuaError> {
        Self::start(config_dir, memory, true)
    }

    pub(super) fn start(
        config_dir: Option<PathBuf>,
        memory: Arc<dyn MemoryStore>,
        resilient: bool,
    ) -> Result<Self, LuaError> {
        let (tx, rx) = mpsc::channel();
        let ready_tx = tx.clone();
        drop(tx);
        let kept_dir = config_dir.clone();
        let kept_memory = Arc::clone(&memory);
        let thread = std::thread::Builder::new()
            .name("mancer-lua".to_string())
            .spawn(move || thread_main(rx, config_dir, memory, resilient))
            .map_err(|source| LuaError::Io {
                path: PathBuf::from("mancer-lua"),
                source,
            })?;
        let runtime = Self {
            tx: Mutex::new(Some(ready_tx)),
            thread: Mutex::new(Some(thread)),
            config_dir: kept_dir,
            memory: kept_memory,
            resilient,
        };
        runtime.call(JobKind::Ping)?;
        Ok(runtime)
    }

    pub fn diagnostics(&self) -> Result<Vec<String>, LuaError> {
        match self.call(JobKind::Diagnostics)? {
            JobReply::Diagnostics(issues) => Ok(issues),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub async fn diagnostics_async(&self) -> Result<Vec<String>, LuaError> {
        match self.call_async(JobKind::Diagnostics).await? {
            JobReply::Diagnostics(issues) => Ok(issues),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    /// Issues the desk should show. This stays on the last failed edit.
    pub fn config_issues(&self) -> Result<Vec<String>, LuaError> {
        match self.call(JobKind::ConfigIssues)? {
            JobReply::ConfigIssues(issues) => Ok(issues),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub fn reload_if_changed(&self) -> Result<Reload, LuaError> {
        match self.call(JobKind::Reload)? {
            JobReply::Reload(outcome) => Ok(outcome),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub async fn reload_if_changed_async(&self) -> Result<Reload, LuaError> {
        match self.call_async(JobKind::Reload).await? {
            JobReply::Reload(outcome) => Ok(outcome),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub fn services(&self) -> Result<Vec<Spec>, LuaError> {
        match self.call(JobKind::Services)? {
            JobReply::Services(specs) => Ok(specs),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub async fn services_async(&self) -> Result<Vec<Spec>, LuaError> {
        match self.call_async(JobKind::Services).await? {
            JobReply::Services(specs) => Ok(specs),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub fn jobs(&self) -> Result<Vec<JobSpec>, LuaError> {
        match self.call(JobKind::Jobs)? {
            JobReply::Jobs(specs) => Ok(specs),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub async fn jobs_async(&self) -> Result<Vec<JobSpec>, LuaError> {
        match self.call_async(JobKind::Jobs).await? {
            JobReply::Jobs(specs) => Ok(specs),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }
}

impl Engine {
    pub(super) fn handle(&mut self, kind: JobKind) -> Result<JobReply, LuaError> {
        match kind {
            JobKind::Ping => Ok(JobReply::Pong),
            JobKind::Reload => Ok(JobReply::Reload(self.reload())),
            JobKind::Services => Ok(JobReply::Services(self.loaded.services.clone())),
            JobKind::Jobs => Ok(JobReply::Jobs(self.loaded.jobs.clone())),
            JobKind::Chief => Ok(JobReply::Chief(self.loaded.chief.clone())),
            JobKind::Bots => Ok(JobReply::Bots(self.loaded.bots.clone())),
            JobKind::Diagnostics => Ok(JobReply::Diagnostics(self.loaded.issues.clone())),
            JobKind::ConfigIssues => Ok(JobReply::ConfigIssues(self.reported.clone())),
            JobKind::Fire {
                name,
                event,
                payload,
            } => {
                let report = with_budget(&self.loaded.budget, self.loaded.budgets.turn, || {
                    jobs::fire(&self.loaded.lua, &name, &event, &payload).map_err(lua_message)
                })?;
                Ok(JobReply::Fire(report))
            }
            JobKind::Agents => Ok(JobReply::Agents(self.loaded.agents.clone())),
            JobKind::Worktrees => Ok(JobReply::Worktrees(self.loaded.worktrees.clone())),
            JobKind::Prompt { scope, text } => {
                Ok(JobReply::Prompt(self.loaded.prepare(&scope, &text)?))
            }
            JobKind::Update(input) => Ok(JobReply::Update(self.loaded.observe(input)?)),
            JobKind::Turn(end) => Ok(JobReply::Update(self.loaded.finish(end)?)),
            JobKind::Decide(query) => {
                let outcome = self.loaded.permissions.decide(&Query {
                    kind: query.kind,
                    command: query.command.as_deref(),
                    paths: &query.paths,
                    project: &query.project,
                    config: self.config_dir.as_deref(),
                    agent: query.agent.as_deref(),
                    bot_id: query.bot_id.as_deref(),
                    source: query.source,
                    tool: query.tool.as_deref(),
                });
                Ok(JobReply::Decide(outcome))
            }
            JobKind::Wait(scope) => {
                let project = if scope.project.as_os_str().is_empty() {
                    None
                } else {
                    Some(scope.project.as_path())
                };
                let (timeout, unanswered) =
                    self.loaded
                        .permissions
                        .wait_for(&crate::permissions::WaitQuery {
                            agent: scope.agent.as_deref(),
                            bot_id: scope.bot_id.as_deref(),
                            source: scope.source,
                            project,
                        });
                Ok(JobReply::Wait {
                    timeout,
                    unanswered,
                })
            }
        }
    }

    pub(super) fn reload(&mut self) -> Reload {
        let batch = load::read_files_lenient(self.config_dir.as_deref());
        let unchanged = batch.failed == self.seen_read_failed
            && if let Some(failed) = &self.last_failed_files {
                failed == &batch.files
            } else {
                batch.files == self.loaded.files
            };
        if unchanged {
            return Reload::Same;
        }
        match Loaded::open(self.config_dir.as_deref(), Arc::clone(&self.memory), true) {
            Ok(loaded) => {
                let regressed = self
                    .loaded
                    .valid_paths
                    .iter()
                    .any(|path| loaded.failed_paths.contains(path));
                self.seen_read_failed = batch.failed;
                if regressed {
                    self.last_failed_files = Some(batch.files);
                    let message = if loaded.issues.is_empty() {
                        "lua config failed".to_string()
                    } else {
                        loaded.issues.join("\n")
                    };
                    self.reported = issue_lines(&message);
                    Reload::Failed(message)
                } else {
                    self.reported = loaded.issues.clone();
                    self.loaded = loaded;
                    self.last_failed_files = None;
                    Reload::Applied
                }
            }
            Err(error) => {
                let message = error.to_string();
                self.reported = issue_lines(&message);
                Reload::Failed(message)
            }
        }
    }
}
