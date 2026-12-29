use super::decide::job_names;
use super::*;

pub(super) struct LoadSlots {
    pub(super) permissions: Arc<Mutex<Permissions>>,
    pub(super) agents: Arc<Mutex<Vec<AgentSpec>>>,
    pub(super) services: Arc<Mutex<Vec<Spec>>>,
    pub(super) jobs: Arc<Mutex<Vec<JobSpec>>>,
    pub(super) chief: Arc<Mutex<ChiefSpec>>,
    pub(super) bots: Arc<Mutex<Vec<BotSpec>>>,
    pub(super) budgets: Arc<Mutex<HookBudget>>,
    pub(super) worktrees: Arc<Mutex<WorktreeConfig>>,
}

pub(super) struct SlotSnap {
    pub(super) permissions: Permissions,
    pub(super) agents: Vec<AgentSpec>,
    pub(super) services: Vec<Spec>,
    pub(super) jobs: Vec<JobSpec>,
    pub(super) chief: ChiefSpec,
    pub(super) bots: Vec<BotSpec>,
    pub(super) budgets: HookBudget,
    pub(super) worktrees: WorktreeConfig,
    pub(super) job_names: Vec<String>,
}

impl LoadSlots {
    pub(super) fn snap(&self, lua: &Lua) -> Result<SlotSnap, LuaError> {
        Ok(SlotSnap {
            permissions: self
                .permissions
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .clone(),
            agents: self
                .agents
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .clone(),
            services: self
                .services
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .clone(),
            jobs: self
                .jobs
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .clone(),
            chief: self
                .chief
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .clone(),
            bots: self
                .bots
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .clone(),
            budgets: *self
                .budgets
                .lock()
                .unwrap_or_else(|poison| poison.into_inner()),
            worktrees: self
                .worktrees
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .clone(),
            job_names: job_names(lua)?,
        })
    }

    pub(super) fn restore(&self, lua: &Lua, snap: &SlotSnap) -> Result<(), LuaError> {
        *self
            .permissions
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = snap.permissions.clone();
        *self
            .agents
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = snap.agents.clone();
        *self
            .services
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = snap.services.clone();
        *self
            .jobs
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = snap.jobs.clone();
        *self
            .chief
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = snap.chief.clone();
        *self
            .bots
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = snap.bots.clone();
        *self
            .budgets
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = snap.budgets;
        *self
            .worktrees
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = snap.worktrees.clone();
        let funcs: Table = lua
            .named_registry_value("mancer_job_fns")
            .map_err(lua_message)?;
        let mut current = Vec::new();
        for pair in funcs.pairs::<String, Value>() {
            let (key, _) = pair.map_err(lua_message)?;
            current.push(key);
        }
        for key in current {
            if !snap.job_names.iter().any(|name| name == &key) {
                funcs.set(key, Value::Nil).map_err(lua_message)?;
            }
        }
        Ok(())
    }
}

pub(super) struct FileLedger {
    pub(super) issues: Vec<String>,
    pub(super) valid_paths: BTreeSet<PathBuf>,
    pub(super) failed_paths: BTreeSet<PathBuf>,
}
