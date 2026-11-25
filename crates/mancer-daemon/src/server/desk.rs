//! Socket accept loop, one session, and the prompt path.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mancer_protocol::{CODE_PARAMS, CODE_TURN, SessionId};
use tokio::runtime::Handle;

use crate::agents::{self, AgentView, Brain, Roster};

use super::hub::*;

pub(super) enum DeskCall {
    Threads,
    Open {
        agent: Option<String>,
        thread_id: Option<String>,
        folder: Option<String>,
    },
    Models,
    Model(String),
    Thinking(String),
    Paths(String),
    Delete {
        agent: Option<String>,
        thread_id: String,
    },
}

impl DeskCall {
    pub(super) fn sets_open_agent(&self) -> bool {
        matches!(self, DeskCall::Open { .. })
    }

    pub(super) fn blocks(&self) -> bool {
        matches!(
            self,
            Self::Model(_) | Self::Thinking(_) | Self::Delete { .. }
        )
    }
}

pub(super) fn desk(
    hub: &Arc<Hub>,
    id: u64,
    session: &SessionId,
    roster: &Arc<Mutex<Roster>>,
    turn_runtime: &Handle,
    call: DeskCall,
) {
    if let Err((code, message)) = hub.ready(session, call.blocks()) {
        hub.send_error(Some(id), code, message);
        return;
    }
    let open_seq = if call.sets_open_agent() {
        Some(hub.begin_open())
    } else {
        None
    };
    let hub = Arc::clone(hub);
    let worker = Arc::clone(&hub);
    let roster = Arc::clone(roster);
    let turn_runtime = turn_runtime.clone();
    let spawned = std::thread::Builder::new()
        .name("mancer-desk".to_string())
        .spawn(move || {
            let result = run_desk_call(&worker, &roster, &turn_runtime, call, open_seq);
            match result {
                Ok(value) => worker.send_result(id, &value),
                Err(message) => worker.send_error(Some(id), CODE_TURN, &message),
            }
        });
    if spawned.is_err() {
        hub.send_error(Some(id), CODE_TURN, "the desk call failed");
    }
}

pub(super) fn run_desk_call(
    hub: &Hub,
    roster: &Mutex<Roster>,
    turn_runtime: &Handle,
    call: DeskCall,
    open_seq: Option<u64>,
) -> Result<serde_json::Value, String> {
    agents::wait_boot(roster);
    if matches!(call, DeskCall::Threads) {
        return merged_threads(roster, &hub.titles);
    }
    if let DeskCall::Open {
        agent,
        thread_id,
        folder,
    } = &call
    {
        let (name, mut value) = open_agent_thread(
            roster,
            turn_runtime,
            &hub.project,
            agent.as_deref(),
            thread_id.as_deref(),
            folder.as_deref(),
        )?;
        if let Some(seq) = open_seq {
            if hub.turn_busy() {
                crate::titles::use_saved(&hub.titles, &name, &mut value);
            } else {
                crate::titles::apply(&hub.titles, turn_runtime, &name, &mut value);
            }
            let thread = value
                .get("id")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .to_string();
            let folder = PathBuf::from(json_str(&value, "folder"));
            hub.finish_open(seq, name, thread, folder);
        }
        return Ok(value);
    }
    if let DeskCall::Delete { agent, thread_id } = &call {
        return delete_agent_thread(hub, roster, turn_runtime, agent.as_deref(), thread_id);
    }
    let requested = match &call {
        DeskCall::Models | DeskCall::Model(_) | DeskCall::Thinking(_) | DeskCall::Paths(_) => {
            let open = hub.open_agent();
            if open.is_empty() { None } else { Some(open) }
        }
        DeskCall::Open { .. } | DeskCall::Delete { .. } | DeskCall::Threads => None,
    };
    let thread = hub.open_thread();
    let bound = lock(roster).thread_brain(requested.as_deref(), &thread);
    let (_name, brain) = match bound {
        Ok(pair) => pair,
        Err(message) => {
            if let DeskCall::Paths(query) = &call {
                return Ok(serde_json::json!({
                    "paths": project_paths(&hub.project, query)
                }));
            }
            return Err(message);
        }
    };
    match brain.as_ref() {
        Brain::Acp(agent) => acp_value(agent, &hub.project, call),
        Brain::Harn(_) => turn_runtime.block_on(harn_value(&brain, call)),
    }
}

pub(super) fn merged_threads(
    roster: &Mutex<Roster>,
    titles: &crate::titles::Titles,
) -> Result<serde_json::Value, String> {
    let mut rows = Vec::new();
    for listed in lock(roster).thread_rows() {
        let preview = titles
            .get(&listed.name, &listed.id)
            .unwrap_or_else(|| shown_preview(&listed.preview));
        rows.push(mancer_protocol::ThreadRow {
            id: listed.id,
            preview,
            updated_at: listed.updated_at,
            agent: listed.name,
            folder: listed.folder,
        });
    }
    rows.sort_by(|left, right| right.updated_at.cmp(&left.updated_at));
    let list = mancer_protocol::ThreadList { threads: rows };
    serde_json::to_value(&list).map_err(|error| error.to_string())
}

pub(super) fn open_agent_thread(
    roster: &Mutex<Roster>,
    runtime: &Handle,
    project: &Path,
    agent: Option<&str>,
    thread_id: Option<&str>,
    folder: Option<&str>,
) -> Result<(String, serde_json::Value), String> {
    let name = lock(roster).pick(agent)?;
    let path = open_folder(project, thread_id, folder)?;
    let attached = runtime.block_on(agents::attach(roster, &name, thread_id, &path))?;
    let value = match attached {
        agents::Attach::Resume(live) => resume_value(runtime, &name, &live),
        agents::Attach::Fresh { brain } => {
            let value = create_value(runtime, &brain, &name, &path)?;
            let id = json_str(&value, "id");
            if id.is_empty() {
                let _ = runtime.block_on(agents::release_brain(brain));
                return Err("the thread did not open".to_string());
            }
            let preview = json_str(&value, "preview");
            let updated = json_str(&value, "updated_at");
            let stored = json_str(&value, "folder");
            let folder_path = if stored.is_empty() {
                path.clone()
            } else {
                PathBuf::from(stored)
            };
            agents::store_thread(roster, &name, &id, brain, &preview, &updated, &folder_path)?;
            value
        }
    };
    Ok((name, value))
}

fn delete_agent_thread(
    hub: &Hub,
    roster: &Mutex<Roster>,
    runtime: &Handle,
    agent: Option<&str>,
    thread_id: &str,
) -> Result<serde_json::Value, String> {
    let name = lock(roster).pick(agent)?;
    if let Some(brain) = agents::take_thread(roster, &name, thread_id)? {
        match brain.as_ref() {
            Brain::Acp(agent) => {
                let _ = agent.delete(thread_id);
            }
            Brain::Harn(session) => {
                let _ = runtime.block_on(session.delete_thread(thread_id));
            }
        }
        runtime.block_on(agents::release_brain(brain));
    }
    hub.clear_open_thread(&name, thread_id);
    Ok(serde_json::json!({ "opened": null }))
}

fn resume_value(runtime: &Handle, name: &str, live: &agents::LiveRef) -> serde_json::Value {
    let (model, thinking, models, levels) = model_fields(runtime, &live.brain);
    let thread = mancer_protocol::OpenedThread {
        id: live.id.clone(),
        preview: shown_preview(&live.preview),
        updated_at: live.updated_at.clone(),
        model,
        thinking,
        levels,
        models,
        lines: Vec::new(),
        agent: name.to_string(),
        folder: live.folder.clone(),
    };
    serde_json::to_value(&thread).unwrap_or_else(|_| serde_json::json!({}))
}

fn create_value(
    runtime: &Handle,
    brain: &Brain,
    name: &str,
    folder: &Path,
) -> Result<serde_json::Value, String> {
    match brain {
        Brain::Acp(agent) => agent
            .open(None, folder)
            .map(|opened| acp_opened_json(&opened, name))
            .map_err(|error| error.to_string()),
        Brain::Harn(session) => {
            let id = runtime
                .block_on(session.ensure_thread())
                .map_err(|error| error.to_string())?;
            let (model, thinking, models, levels) = model_fields(runtime, brain);
            let thread = mancer_protocol::OpenedThread {
                id,
                preview: String::new(),
                updated_at: String::new(),
                model,
                thinking,
                levels,
                models,
                lines: Vec::new(),
                agent: name.to_string(),
                folder: folder.display().to_string(),
            };
            Ok(serde_json::to_value(&thread).unwrap_or_else(|_| serde_json::json!({})))
        }
    }
}

fn model_fields(runtime: &Handle, brain: &Brain) -> (String, String, Vec<String>, Vec<String>) {
    match brain {
        Brain::Acp(agent) => match agent.models() {
            Ok(list) => (list.current, list.thinking, list.models, list.levels),
            Err(_) => (String::new(), String::new(), Vec::new(), Vec::new()),
        },
        Brain::Harn(session) => match runtime.block_on(session.models()) {
            Ok(choices) => (
                choices.current,
                choices.thinking,
                choices.models,
                choices.levels,
            ),
            Err(_) => (String::new(), String::new(), Vec::new(), Vec::new()),
        },
    }
}

fn json_str(value: &serde_json::Value, key: &str) -> String {
    value
        .get(key)
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_string()
}

pub(super) fn acp_value(
    agent: &mancer_acp::AgentHandle,
    project: &Path,
    call: DeskCall,
) -> Result<serde_json::Value, String> {
    match call {
        DeskCall::Threads => Err("the thread list is collected once".to_string()),
        DeskCall::Open { .. } => Err("open a thread from its own process".to_string()),
        DeskCall::Models => agent
            .models()
            .map(|list| {
                serde_json::json!({
                    "current": list.current,
                    "thinking": list.thinking,
                    "models": list.models,
                    "levels": list.levels,
                })
            })
            .map_err(|error| error.to_string()),
        DeskCall::Model(model) => agent
            .set_model(&model)
            .map(|list| {
                serde_json::json!({
                    "current": list.current,
                    "thinking": list.thinking,
                    "models": list.models,
                    "levels": list.levels,
                })
            })
            .map_err(|error| error.to_string()),
        DeskCall::Thinking(level) => agent
            .set_thinking(&level)
            .map(|()| serde_json::json!({}))
            .map_err(|error| error.to_string()),
        DeskCall::Paths(query) => Ok(serde_json::json!({
            "paths": project_paths(project, &query)
        })),
        DeskCall::Delete { .. } => Err("delete the thread from its own process".to_string()),
    }
}

pub(super) async fn harn_value(brain: &Brain, call: DeskCall) -> Result<serde_json::Value, String> {
    let Brain::Harn(session) = brain else {
        return Err("this agent has no threads".to_string());
    };
    match call {
        DeskCall::Threads => Err("the thread list is collected once".to_string()),
        DeskCall::Open { .. } => Err("open a thread from its own process".to_string()),
        DeskCall::Delete { .. } => Err("delete the thread from its own process".to_string()),
        DeskCall::Models => {
            let choices = session.models().await.map_err(|error| error.to_string())?;
            Ok(serde_json::json!({
                "current": choices.current,
                "thinking": choices.thinking,
                "models": choices.models,
                "levels": choices.levels,
            }))
        }
        DeskCall::Model(model) => {
            let levels = session
                .set_model(&model)
                .await
                .map_err(|error| error.to_string())?;
            let choices = session.models().await.map_err(|error| error.to_string())?;
            Ok(serde_json::json!({
                "current": choices.current,
                "thinking": choices.thinking,
                "models": choices.models,
                "levels": levels,
            }))
        }
        DeskCall::Thinking(level) => {
            session
                .set_thinking(&level)
                .await
                .map_err(|error| error.to_string())?;
            Ok(serde_json::json!({}))
        }
        DeskCall::Paths(query) => {
            let paths = session
                .paths(&query)
                .await
                .map_err(|error| error.to_string())?;
            Ok(serde_json::json!({ "paths": paths }))
        }
    }
}

pub(super) fn acp_opened_json(opened: &mancer_acp::AcpOpened, agent: &str) -> serde_json::Value {
    let thread = mancer_protocol::OpenedThread {
        id: opened.id.clone(),
        preview: opened.preview.clone(),
        updated_at: opened.updated_at.clone(),
        model: opened.model.clone(),
        thinking: opened.thinking.clone(),
        levels: opened.levels.clone(),
        models: opened.models.clone(),
        lines: opened
            .lines
            .iter()
            .filter_map(|line| {
                Some(mancer_protocol::TranscriptLine {
                    role: line_role(&line.role)?,
                    text: line.text.clone(),
                })
            })
            .collect(),
        agent: agent.to_string(),
        folder: opened.folder.clone(),
    };
    serde_json::to_value(&thread).unwrap_or_else(|_| serde_json::json!({}))
}

pub(super) fn line_role(role: &str) -> Option<mancer_protocol::LineRole> {
    match role {
        "user" => Some(mancer_protocol::LineRole::User),
        "assistant" => Some(mancer_protocol::LineRole::Assistant),
        "thinking" => Some(mancer_protocol::LineRole::Thinking),
        "tool" => Some(mancer_protocol::LineRole::Tool),
        _ => None,
    }
}

pub(super) fn open_folder(
    project: &Path,
    thread_id: Option<&str>,
    requested: Option<&str>,
) -> Result<PathBuf, String> {
    if thread_id.is_some_and(|id| !id.is_empty()) {
        return Ok(project.to_path_buf());
    }
    let path = match requested.filter(|path| !path.is_empty()) {
        Some(path) => PathBuf::from(path),
        None => project.to_path_buf(),
    };
    let canon = path
        .canonicalize()
        .map_err(|_| "the folder is missing".to_string())?;
    if !canon.is_dir() {
        return Err("the folder is not a directory".to_string());
    }
    if canon.parent().is_none() {
        return Err("the folder cannot be the root".to_string());
    }
    Ok(canon)
}

pub(super) fn project_paths(root: &Path, query: &str) -> Vec<String> {
    const SCAN: usize = 4_000;
    let needle = query.trim().to_lowercase();
    if let Some(cached) = cached_paths(root) {
        return filter_paths(&needle, &cached);
    }
    if !PATH_WALK
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
        .is_ok()
    {
        return filter_paths(&needle, &cached_paths(root).unwrap_or_default());
    }
    let found = walk_paths(root, SCAN);
    store_paths(root, &found);
    PATH_WALK.store(false, Ordering::Release);
    filter_paths(&needle, &found)
}

pub(super) fn walk_paths(root: &Path, scan: usize) -> Vec<String> {
    let mut found = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    let mut seen = 0usize;
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            seen += 1;
            if seen > scan {
                return found;
            }
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if matches!(name, ".git" | ".harn" | "target" | "node_modules") {
                continue;
            }
            let path = entry.path();
            let Ok(relative) = path.strip_prefix(root) else {
                continue;
            };
            let text = relative.to_string_lossy().replace('\\', "/");
            if path.is_dir() {
                pending.push(path);
            }
            if !text.is_empty() {
                found.push(text);
            }
        }
    }
    found
}

static PATH_WALK: AtomicBool = AtomicBool::new(false);

pub(super) struct PathCache {
    pub(super) root: PathBuf,
    pub(super) paths: Vec<String>,
    pub(super) at: Instant,
}

pub(super) fn path_cache() -> &'static Mutex<Option<PathCache>> {
    static CACHE: Mutex<Option<PathCache>> = Mutex::new(None);
    &CACHE
}

pub(super) fn cached_paths(root: &Path) -> Option<Vec<String>> {
    let cache = path_cache()
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    let cache = cache.as_ref()?;
    if cache.root == root && cache.at.elapsed() < Duration::from_secs(5) {
        Some(cache.paths.clone())
    } else {
        None
    }
}

pub(super) fn store_paths(root: &Path, paths: &[String]) {
    *path_cache()
        .lock()
        .unwrap_or_else(|poison| poison.into_inner()) = Some(PathCache {
        root: root.to_path_buf(),
        paths: paths.to_vec(),
        at: Instant::now(),
    });
}

pub(super) fn filter_paths(needle: &str, paths: &[String]) -> Vec<String> {
    const MAX: usize = 20;
    let mut starts = Vec::new();
    let mut rest = Vec::new();
    for path in paths {
        let lower = path.to_lowercase();
        let name = lower.rsplit('/').next().unwrap_or(&lower);
        if needle.is_empty() || lower.starts_with(needle) || name.starts_with(needle) {
            starts.push(path.clone());
        } else if lower.contains(needle) {
            rest.push(path.clone());
        }
        if needle.is_empty() && starts.len() == MAX {
            break;
        }
    }
    starts.truncate(MAX);
    if starts.len() < MAX {
        let room = MAX - starts.len();
        starts.extend(rest.into_iter().take(room));
    }
    starts
}

pub(super) fn config_get(
    hub: &Hub,
    id: u64,
    session: &SessionId,
    roster: &Mutex<Roster>,
    section: &str,
) {
    if let Err((code, message)) = hub.ready(session, false) {
        hub.send_error(Some(id), code, message);
        return;
    }
    if section != "agents" {
        hub.send_error(Some(id), CODE_PARAMS, "unknown section");
        return;
    }
    agents::wait_boot(roster);
    hub.send_result(id, &agent_section(&lock(roster)));
}

pub(super) fn config_set(
    hub: &Arc<Hub>,
    id: u64,
    session: &SessionId,
    roster: &Arc<Mutex<Roster>>,
    turn_runtime: &Handle,
    section: &str,
    agents: Vec<mancer_protocol::AgentConfig>,
) {
    if let Err((code, message)) = hub.ready(session, true) {
        hub.send_error(Some(id), code, message);
        return;
    }
    if section != "agents" {
        hub.send_error(Some(id), CODE_PARAMS, "unknown section");
        return;
    }
    let specs = {
        let roster = lock(roster);
        agents
            .into_iter()
            .map(|agent| {
                let system = roster.system_of(&agent.name);
                mancer_lua::AgentSpec {
                    name: agent.name,
                    argv: agent.argv,
                    system,
                }
            })
            .collect::<Vec<_>>()
    };
    let roster = Arc::clone(roster);
    let worker = Arc::clone(hub);
    let turn_runtime = turn_runtime.clone();
    let spawned = std::thread::Builder::new()
        .name("mancer-config".to_string())
        .spawn(move || {
            let install_errors = agents::install_missing(&roster, &specs);
            let (tx, rx) = std::sync::mpsc::channel();
            let saving = Arc::clone(&roster);
            turn_runtime.spawn(async move {
                let result = agents::save(&saving, specs, install_errors).await;
                let _ = tx.send(result);
            });
            let result = rx
                .recv()
                .unwrap_or_else(|_| Err("the agent update stopped".to_string()));
            match result {
                Ok(views) => {
                    let from_cli = lock(&roster).from_cli();
                    worker.send_result(id, &agent_section_views(from_cli, &views));
                }
                Err(message) => worker.send_error(Some(id), CODE_TURN, &message),
            }
        });
    if spawned.is_err() {
        hub.send_error(Some(id), CODE_TURN, "the config call failed");
    }
}

pub(super) fn agent_section(roster: &Roster) -> serde_json::Value {
    agent_section_views(roster.from_cli(), &roster.views())
}

pub(super) fn agent_section_views(from_cli: bool, views: &[AgentView]) -> serde_json::Value {
    let section = mancer_protocol::AgentSection {
        section: "agents".to_string(),
        from_cli,
        agents: views
            .iter()
            .map(|view| mancer_protocol::AgentConfig {
                name: view.name.clone(),
                argv: view.argv.clone(),
                state: view.state.clone(),
                error: view.error.clone(),
            })
            .collect(),
    };
    serde_json::to_value(&section).unwrap_or_else(|_| serde_json::json!({}))
}

pub(super) fn shown_preview(preview: &str) -> String {
    let preview = mancer_acp::strip_memory(&mancer_acp::strip_system(preview));
    if preview.is_empty() {
        "New thread".to_string()
    } else {
        preview
    }
}
