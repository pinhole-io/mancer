use super::decide::keep_file;
use super::types::{FileLedger, LoadSlots};
use super::*;

impl Loaded {
    pub(super) fn open(
        config_dir: Option<&Path>,
        memory: Arc<dyn MemoryStore>,
        lenient: bool,
    ) -> Result<Self, LuaError> {
        let (files, mut ledger) = if lenient {
            let batch = load::read_files_lenient(config_dir);
            (
                batch.files,
                FileLedger {
                    issues: batch.issues,
                    valid_paths: BTreeSet::new(),
                    failed_paths: batch.failed,
                },
            )
        } else {
            (
                load::read_files(config_dir)?,
                FileLedger {
                    issues: Vec::new(),
                    valid_paths: BTreeSet::new(),
                    failed_paths: BTreeSet::new(),
                },
            )
        };
        let libs = StdLib::COROUTINE | StdLib::TABLE | StdLib::STRING | StdLib::UTF8 | StdLib::MATH;
        let lua = Lua::new_with(libs, LuaOptions::default()).map_err(lua_message)?;
        let budget = Arc::new(Mutex::new(None));
        let active_session = Arc::new(Mutex::new(String::new()));
        let slots = LoadSlots {
            permissions: Arc::new(Mutex::new(Permissions::empty())),
            agents: Arc::new(Mutex::new(Vec::new())),
            services: Arc::new(Mutex::new(Vec::new())),
            jobs: Arc::new(Mutex::new(Vec::new())),
            chief: Arc::new(Mutex::new(ChiefSpec::default())),
            bots: Arc::new(Mutex::new(Vec::new())),
            budgets: Arc::new(Mutex::new(HookBudget::default())),
            worktrees: Arc::new(Mutex::new(WorktreeConfig::default())),
        };
        host::install_host(
            &lua,
            Arc::clone(&memory),
            Arc::clone(&active_session),
            host::HostSlots {
                permissions: Arc::clone(&slots.permissions),
                agents: Arc::clone(&slots.agents),
                services: Arc::clone(&slots.services),
                jobs: Arc::clone(&slots.jobs),
                chief: Arc::clone(&slots.chief),
                bots: Arc::clone(&slots.bots),
                budgets: Arc::clone(&slots.budgets),
                worktrees: Arc::clone(&slots.worktrees),
                kv_path: config_dir.map(|dir| dir.join("lua_kv.json")),
            },
            Arc::clone(&budget),
        )?;
        let catalog = config_dir.map(|dir| dir.join("agents.lua"));
        let config = files.iter().find(|(path, _)| path.ends_with("config.lua"));
        if let Some((path, text)) = config {
            let snap = slots.snap(&lua)?;
            let result = lua
                .load(text)
                .set_name(path.display().to_string())
                .exec()
                .map_err(lua_message);
            keep_file(lenient, path, &snap, &lua, &slots, result, &mut ledger)?;
        }
        if let Some(path) = catalog.as_ref().filter(|path| path.is_file())
            && let Some(text) = files
                .iter()
                .find(|(candidate, _)| candidate == path)
                .map(|(_, text)| text.as_str())
        {
            let snap = slots.snap(&lua)?;
            let result = {
                *slots
                    .agents
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner()) = Vec::new();
                lua.load(text)
                    .set_name(path.display().to_string())
                    .exec()
                    .map_err(lua_message)
            };
            keep_file(lenient, path, &snap, &lua, &slots, result, &mut ledger)?;
        }
        for (path, text) in files.iter().filter(|(path, _)| bots::is_bot_source(path)) {
            let snap = slots.snap(&lua)?;
            let result = lua
                .load(text)
                .set_name(path.display().to_string())
                .exec()
                .map_err(lua_message);
            keep_file(lenient, path, &snap, &lua, &slots, result, &mut ledger)?;
        }
        for (path, text) in files
            .iter()
            .filter(|(path, _)| is_service_source(path) || is_user_automation(path))
        {
            let snap = slots.snap(&lua)?;
            let result = jobs::apply_origin(&lua, path, text)
                .map_err(lua_message)
                .and_then(|_| {
                    let loaded = slots
                        .jobs
                        .lock()
                        .unwrap_or_else(|poison| poison.into_inner())
                        .len();
                    lua.load(text)
                        .set_name(path.display().to_string())
                        .exec()
                        .map_err(lua_message)?;
                    jobs::fill_loaded(&slots.jobs, text, loaded);
                    Ok(())
                });
            keep_file(lenient, path, &snap, &lua, &slots, result, &mut ledger)?;
        }
        let service_specs = match services::finish(&slots.services) {
            Ok(specs) => specs,
            Err(error) => {
                let issue = format!("services: {}", lua_message(error));
                if lenient {
                    ledger.issues.push(issue);
                    Vec::new()
                } else {
                    return Err(LuaError::Message(issue));
                }
            }
        };
        let job_specs = match jobs::finish(&slots.jobs) {
            Ok(specs) => specs,
            Err(error) => {
                let issue = format!("jobs: {}", lua_message(error));
                if lenient {
                    ledger.issues.push(issue);
                    Vec::new()
                } else {
                    return Err(LuaError::Message(issue));
                }
            }
        };
        let list = lua.create_table().map_err(lua_message)?;
        for (path, text) in files.iter().filter(|(path, _)| {
            path.extension().is_some_and(|ext| ext == "lua")
                && !path.ends_with("config.lua")
                && catalog.as_ref() != Some(path)
                && !is_service_source(path)
                && !is_user_automation(path)
                && !bots::is_bot_source(path)
        }) {
            let snap = slots.snap(&lua)?;
            let result = lua
                .load(text)
                .set_name(path.display().to_string())
                .eval::<Table>()
                .map_err(lua_message);
            let table = result.as_ref().ok().cloned();
            keep_file(
                lenient,
                path,
                &snap,
                &lua,
                &slots,
                result.map(|_| ()),
                &mut ledger,
            )?;
            if let Some(table) = table {
                let len = list.raw_len();
                list.raw_set(len + 1, table).map_err(lua_message)?;
            }
        }
        lua.set_named_registry_value("mancer_middleware", list)
            .map_err(lua_message)?;
        let permissions = {
            let mut slot = slots
                .permissions
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            slot.ensure_global_default()?;
            slot.clone()
        };
        let agents = slots
            .agents
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone();
        let chief = slots
            .chief
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone();
        let bots = slots
            .bots
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone();
        let budgets = *slots
            .budgets
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let worktrees = slots
            .worktrees
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone();
        Ok(Self {
            lua,
            budget,
            active_session,
            permissions,
            agents,
            services: service_specs,
            jobs: job_specs,
            chief,
            bots,
            budgets,
            worktrees,
            files,
            issues: ledger.issues,
            valid_paths: ledger.valid_paths,
            failed_paths: ledger.failed_paths,
        })
    }
}
