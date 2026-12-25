//! Named agents. Each thread gets its own process.

use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};

use harn::runtime::Session;
use mancer_acp::{AgentHandle, McpCommand, PermissionAsk, QuestionAsk};
use mancer_lua::AgentSpec;
use mancer_protocol::{
    Decision, LineRole, QuestionAnswer, TranscriptLine, agent_name_from_program, cap,
};
use serde_json::{Value, json};

pub(crate) use crate::thread_index::StoredThread;
use crate::thread_index::ThreadIndex;
use crate::thread_log::ThreadLog;

pub(crate) enum Brain {
    Acp {
        handle: AgentHandle,
        thread_slot: Arc<Mutex<String>>,
    },
    Harn(Box<Session>),
}

impl Brain {
    pub(crate) fn set_thread_id(&self, id: &str) {
        if let Self::Acp { thread_slot, .. } = self {
            *thread_slot
                .lock()
                .unwrap_or_else(|poison| poison.into_inner()) = id.to_string();
        }
    }
}

pub(crate) type Decide = Arc<dyn Fn(&str, &str, &Path, PermissionAsk) -> Decision + Send + Sync>;
pub(crate) type AskText =
    Arc<dyn Fn(&str, &str, &Path, QuestionAsk) -> QuestionAnswer + Send + Sync>;

const MAX_LIVE_THREADS: usize = 16;

const MAX_STORED_LINES: usize = 200;
const MAX_STORED_LINE_CHARS: usize = 8_000;
const MAX_STORED_BYTES: usize = 256 * 1024;
const READ_CHAR_BUDGET: usize = 24_000;

struct LiveThread {
    id: String,
    brain: Arc<Brain>,
    preview: String,
    updated_at: String,
    folder: String,
    review_id: String,
    lines: Vec<TranscriptLine>,
}

struct Entry {
    spec: AgentSpec,
    threads: Vec<LiveThread>,
    error: String,
}

pub(crate) struct LiveRef {
    pub brain: Arc<Brain>,
    pub id: String,
    pub preview: String,
    pub updated_at: String,
    pub folder: String,
    pub lines: Vec<TranscriptLine>,
}

pub(crate) enum Attach {
    Resume(LiveRef),
    Fresh {
        brain: Arc<Brain>,
    },
    Restore {
        brain: Arc<Brain>,
        stored: StoredThread,
    },
}

pub(crate) struct ListedThread {
    pub name: String,
    pub id: String,
    pub preview: String,
    pub updated_at: String,
    pub folder: String,
}

pub(crate) struct AgentView {
    pub name: String,
    pub argv: Vec<String>,
    pub state: String,
    pub error: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AgentStep {
    Keep { name: String },
    Start { name: String, argv: Vec<String> },
    Stop { name: String },
    Restart { name: String, argv: Vec<String> },
}

struct Boot {
    ready: Mutex<bool>,
    cv: Condvar,
}

impl Boot {
    fn pending() -> Arc<Self> {
        Arc::new(Self {
            ready: Mutex::new(false),
            cv: Condvar::new(),
        })
    }

    fn wait(&self) {
        let mut ready = self
            .ready
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        while !*ready {
            ready = self
                .cv
                .wait(ready)
                .unwrap_or_else(|poison| poison.into_inner());
        }
    }

    fn notify(&self) {
        let mut ready = self
            .ready
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        *ready = true;
        self.cv.notify_all();
    }
}

struct BootGuard(Arc<Boot>);

impl Drop for BootGuard {
    fn drop(&mut self) {
        self.0.notify();
    }
}

pub(crate) struct Roster {
    entries: Vec<Entry>,
    pending: Vec<AgentSpec>,
    from_cli: bool,
    applying: bool,
    config_dir: Option<PathBuf>,
    project: PathBuf,
    decide: Decide,
    ask: AskText,
    boot: Arc<Boot>,
    mcp: Option<McpCommand>,
    index: ThreadIndex,
    logs: ThreadLog,
}

pub(crate) fn resolve_specs(cli: &[String], lua: Vec<AgentSpec>) -> (Vec<AgentSpec>, bool) {
    if cli.is_empty() {
        return (lua, false);
    }
    let name = agent_name_from_program(&cli[0]).unwrap_or_else(|| "agent".to_string());
    (vec![AgentSpec::new(name, cli.to_vec())], true)
}

pub(crate) fn plan(current: &[AgentSpec], desired: &[AgentSpec]) -> Vec<AgentStep> {
    let mut steps = Vec::new();
    for spec in current {
        if !desired.iter().any(|next| next.name == spec.name) {
            steps.push(AgentStep::Stop {
                name: spec.name.clone(),
            });
        }
    }
    for spec in desired {
        match current.iter().find(|current| current.name == spec.name) {
            None => steps.push(AgentStep::Start {
                name: spec.name.clone(),
                argv: spec.argv.clone(),
            }),
            Some(current)
                if current.argv != spec.argv
                    || current.system != spec.system
                    || current.env != spec.env =>
            {
                steps.push(AgentStep::Restart {
                    name: spec.name.clone(),
                    argv: spec.argv.clone(),
                });
            }
            Some(_) => steps.push(AgentStep::Keep {
                name: spec.name.clone(),
            }),
        }
    }
    steps
}

impl Roster {
    /// A roster whose programs start after the socket is open.
    pub(crate) fn pending(
        specs: Vec<AgentSpec>,
        from_cli: bool,
        config_dir: Option<PathBuf>,
        project: PathBuf,
        decide: Decide,
        ask: AskText,
        mcp: Option<McpCommand>,
    ) -> Self {
        Self {
            entries: Vec::new(),
            pending: specs,
            from_cli,
            applying: true,
            config_dir: config_dir.clone(),
            project,
            decide,
            ask,
            boot: Boot::pending(),
            mcp,
            index: ThreadIndex::open(config_dir.as_deref()),
            logs: ThreadLog::open(config_dir.as_deref()),
        }
    }

    pub(crate) fn is_from_cli(&self) -> bool {
        self.from_cli
    }

    pub(crate) fn spec_of(&self, name: &str) -> AgentSpec {
        self.entries
            .iter()
            .map(|entry| &entry.spec)
            .chain(self.pending.iter())
            .find(|spec| spec.name == name)
            .cloned()
            .unwrap_or_else(|| AgentSpec::new(name, Vec::new()))
    }

    pub(crate) fn views(&self) -> Vec<AgentView> {
        self.entries
            .iter()
            .map(|entry| AgentView {
                name: entry.spec.name.clone(),
                argv: entry.spec.argv.clone(),
                state: if entry.error.is_empty() {
                    "running".to_string()
                } else {
                    "failed".to_string()
                },
                error: entry.error.clone(),
            })
            .collect()
    }

    pub(crate) fn thread_rows(&self) -> Vec<ListedThread> {
        let mut rows = Vec::new();
        for entry in &self.entries {
            for live in &entry.threads {
                rows.push(ListedThread {
                    name: entry.spec.name.clone(),
                    id: live.id.clone(),
                    preview: live.preview.clone(),
                    updated_at: live.updated_at.clone(),
                    folder: live.folder.clone(),
                });
            }
        }
        rows
    }

    pub(crate) fn saved_thread(&self, agent: &str, id: &str) -> Option<StoredThread> {
        self.index.get(agent, id)
    }

    /// Saved conversation for one agent thread.
    ///
    /// Live lines win when the thread is open. An empty live transcript falls
    /// back to the saved lines. The newest lines stay inside the read budget.
    pub(crate) fn conversation(
        &self,
        agent: Option<&str>,
        thread_id: &str,
    ) -> Result<Value, String> {
        if thread_id.is_empty() || thread_id.contains('\0') {
            return Err("invalid `thread_id`".to_string());
        }
        let saved = self.index.list();
        let mut rows = Vec::new();
        for entry in &self.entries {
            if agent.is_some_and(|name| name != entry.spec.name) {
                continue;
            }
            let Some(live) = entry.threads.iter().find(|live| live.id == thread_id) else {
                continue;
            };
            let stored = saved
                .iter()
                .find(|row| row.agent == entry.spec.name && row.id == thread_id);
            rows.push(StoredThread {
                agent: entry.spec.name.clone(),
                id: live.id.clone(),
                preview: if live.preview.is_empty() {
                    stored.map(|row| row.preview.clone()).unwrap_or_default()
                } else {
                    live.preview.clone()
                },
                updated_at: if live.updated_at.is_empty() {
                    stored.map(|row| row.updated_at.clone()).unwrap_or_default()
                } else {
                    live.updated_at.clone()
                },
                folder: if live.folder.is_empty() {
                    stored.map(|row| row.folder.clone()).unwrap_or_default()
                } else {
                    live.folder.clone()
                },
                review_id: if live.review_id.is_empty() {
                    stored.map(|row| row.review_id.clone()).unwrap_or_default()
                } else {
                    live.review_id.clone()
                },
                lines: if live.lines.is_empty() {
                    stored.map(|row| row.lines.clone()).unwrap_or_default()
                } else {
                    live.lines.clone()
                },
            });
        }
        for row in saved {
            if row.id != thread_id || agent.is_some_and(|name| name != row.agent) {
                continue;
            }
            if rows.iter().any(|found| found.agent == row.agent) {
                continue;
            }
            rows.push(row);
        }
        let row = match rows.len() {
            0 => return Err("unknown thread".to_string()),
            1 => rows.remove(0),
            _ => {
                let mut names: Vec<&str> = rows.iter().map(|row| row.agent.as_str()).collect();
                names.sort_unstable();
                return Err(format!(
                    "thread id is used by more than one agent: {}",
                    names.join(", ")
                ));
            }
        };
        Ok(conversation_json(row))
    }

    /// Threads saved on disk that are not running in this process.
    pub(crate) fn saved_rows(&self) -> Vec<ListedThread> {
        self.index
            .list()
            .into_iter()
            .map(|row| ListedThread {
                name: row.agent,
                id: row.id,
                preview: row.preview,
                updated_at: row.updated_at,
                folder: row.folder,
            })
            .collect()
    }

    pub(crate) fn pick(&self, requested: Option<&str>) -> Result<String, String> {
        if self.applying {
            return Err("agents are updating".to_string());
        }
        if let Some(name) = requested.filter(|name| !name.is_empty()) {
            let entry = self
                .entries
                .iter()
                .find(|entry| entry.spec.name == name)
                .ok_or_else(|| format!("unknown agent {name}"))?;
            if !entry.error.is_empty() {
                return Err(entry.error.clone());
            }
            return Ok(name.to_string());
        }
        self.entries
            .iter()
            .find(|entry| entry.error.is_empty())
            .map(|entry| entry.spec.name.clone())
            .ok_or_else(|| "no agent is running".to_string())
    }

    pub(crate) fn thread_brain(
        &self,
        requested: Option<&str>,
        thread: &str,
    ) -> Result<(String, Arc<Brain>, PathBuf), String> {
        if thread.is_empty() {
            return Err("open a thread first".to_string());
        }
        let name = self.pick(requested)?;
        let entry = self
            .entries
            .iter()
            .find(|entry| entry.spec.name == name)
            .ok_or_else(|| format!("unknown agent {name}"))?;
        let live = entry
            .threads
            .iter()
            .find(|live| live.id == thread)
            .ok_or_else(|| "that thread is not running".to_string())?;
        let folder = if live.folder.is_empty() {
            self.project.clone()
        } else {
            PathBuf::from(&live.folder)
        };
        Ok((name, Arc::clone(&live.brain), folder))
    }

    pub(crate) fn latest_brain(
        &self,
        requested: Option<&str>,
    ) -> Result<(String, String, Arc<Brain>, PathBuf), String> {
        let name = self.pick(requested)?;
        let entry = self
            .entries
            .iter()
            .find(|entry| entry.spec.name == name)
            .ok_or_else(|| format!("unknown agent {name}"))?;
        let live = entry
            .threads
            .iter()
            .max_by(|left, right| left.updated_at.cmp(&right.updated_at))
            .ok_or_else(|| "open a thread first".to_string())?;
        let folder = if live.folder.is_empty() {
            self.project.clone()
        } else {
            PathBuf::from(&live.folder)
        };
        Ok((name, live.id.clone(), Arc::clone(&live.brain), folder))
    }

    /// Finds `thread` on any agent. An unknown id is an error.
    pub(crate) fn thread_by_id(
        &self,
        thread: &str,
    ) -> Result<(String, Arc<Brain>, PathBuf), String> {
        if thread.is_empty() {
            return Err("missing thread id".to_string());
        }
        for entry in &self.entries {
            let Some(live) = entry.threads.iter().find(|live| live.id == thread) else {
                continue;
            };
            let folder = if live.folder.is_empty() {
                self.project.clone()
            } else {
                PathBuf::from(&live.folder)
            };
            return Ok((entry.spec.name.clone(), Arc::clone(&live.brain), folder));
        }
        Err(format!("unknown thread {thread}"))
    }

    pub(crate) fn touch(&mut self, name: &str, id: &str) {
        let Some(entry) = self
            .entries
            .iter_mut()
            .find(|entry| entry.spec.name == name)
        else {
            return;
        };
        let Some(live) = entry.threads.iter_mut().find(|live| live.id == id) else {
            return;
        };
        live.updated_at = utc_stamp();
    }
}

pub(crate) fn wait_boot(roster: &Mutex<Roster>) {
    let boot = Arc::clone(&lock(roster).boot);
    boot.wait();
}

pub(crate) async fn launch_pending(roster: &Mutex<Roster>) {
    let boot = Arc::clone(&lock(roster).boot);
    let _notify = BootGuard(boot);
    let _clear = ApplyFlag(roster);
    let specs = {
        let mut roster = lock(roster);
        std::mem::take(&mut roster.pending)
    };
    let entries = specs.into_iter().map(record).collect();
    lock(roster).entries = entries;
}

pub(crate) async fn attach(
    roster: &Mutex<Roster>,
    name: &str,
    thread_id: Option<&str>,
    folder: &Path,
) -> Result<Attach, String> {
    if lock(roster).applying {
        return Err("agents are updating".to_string());
    }
    if let Some(id) = thread_id.filter(|id| !id.is_empty()) {
        let (live, stored, launch_args) = {
            let roster = lock(roster);
            let entry = roster
                .entries
                .iter()
                .find(|entry| entry.spec.name == name)
                .ok_or_else(|| format!("unknown agent {name}"))?;
            if !entry.error.is_empty() {
                return Err(entry.error.clone());
            }
            let live = entry
                .threads
                .iter()
                .find(|live| live.id == id)
                .map(|live| LiveRef {
                    brain: Arc::clone(&live.brain),
                    id: live.id.clone(),
                    preview: live.preview.clone(),
                    updated_at: live.updated_at.clone(),
                    folder: live.folder.clone(),
                    lines: live.lines.clone(),
                });
            let stored = roster.index.get(name, id);
            let launch_args = (
                entry.spec.clone(),
                roster.project.clone(),
                Arc::clone(&roster.decide),
                Arc::clone(&roster.ask),
                roster.mcp.clone(),
            );
            (live, stored, launch_args)
        };
        if let Some(live) = live {
            return Ok(Attach::Resume(live));
        }
        let Some(stored) = stored else {
            return Err("that thread is not running".to_string());
        };
        let (spec, project, decide, ask, mcp) = launch_args;
        let saved_folder = if stored.folder.is_empty() {
            project.clone()
        } else {
            PathBuf::from(&stored.folder)
        };
        let brain = launch(&spec, &project, &saved_folder, &decide, &ask, mcp).await?;
        return Ok(Attach::Restore {
            brain: Arc::new(brain),
            stored,
        });
    }
    let (spec, project, decide, ask, mcp) = {
        let roster = lock(roster);
        let entry = roster
            .entries
            .iter()
            .find(|entry| entry.spec.name == name)
            .ok_or_else(|| format!("unknown agent {name}"))?;
        if !entry.error.is_empty() {
            return Err(entry.error.clone());
        }
        if entry.threads.len() >= MAX_LIVE_THREADS {
            return Err(format!("{name} already has {MAX_LIVE_THREADS} threads"));
        }
        (
            entry.spec.clone(),
            roster.project.clone(),
            Arc::clone(&roster.decide),
            Arc::clone(&roster.ask),
            roster.mcp.clone(),
        )
    };
    let brain = launch(&spec, &project, folder, &decide, &ask, mcp).await?;
    Ok(Attach::Fresh {
        brain: Arc::new(brain),
    })
}

pub(crate) async fn start_fresh(
    roster: &Mutex<Roster>,
    requested: Option<&str>,
    folder: &Path,
) -> Result<(String, Arc<Brain>), String> {
    let name = lock(roster).pick(requested)?;
    match attach(roster, &name, None, folder).await? {
        Attach::Fresh { brain } => Ok((name, brain)),
        Attach::Resume(_) | Attach::Restore { .. } => Err("the thread did not open".to_string()),
    }
}

pub(crate) struct ThreadWrite<'a> {
    pub name: &'a str,
    pub id: &'a str,
    pub brain: Arc<Brain>,
    pub preview: &'a str,
    pub updated_at: &'a str,
    pub folder: &'a Path,
    pub lines: &'a [TranscriptLine],
}

pub(crate) fn store_thread(roster: &Mutex<Roster>, thread: ThreadWrite<'_>) -> Result<(), String> {
    let ThreadWrite {
        name,
        id,
        brain,
        preview,
        updated_at,
        folder,
        lines,
    } = thread;
    if id.is_empty() {
        return Err("the thread did not open".to_string());
    }
    brain.set_thread_id(id);
    let mut roster = lock(roster);
    let detected = crate::review::worktree_id(folder).unwrap_or_default();
    let prior = roster
        .index
        .get(name, id)
        .map(|row| row.review_id)
        .filter(|value| !value.is_empty())
        .unwrap_or(detected);
    let snap = {
        let entry = roster
            .entries
            .iter_mut()
            .find(|entry| entry.spec.name == name)
            .ok_or_else(|| format!("unknown agent {name}"))?;
        if let Some(live) = entry.threads.iter_mut().find(|live| live.id == id) {
            if !preview.is_empty() {
                live.preview = preview.to_string();
            }
            if !updated_at.is_empty() {
                live.updated_at = updated_at.to_string();
            }
            if live.folder.is_empty() {
                live.folder = folder.display().to_string();
            }
            if live.review_id.is_empty() {
                live.review_id = prior.clone();
            }
            if !lines.is_empty() {
                live.lines = lines.to_vec();
            }
            Some(stored_from(name, live))
        } else {
            if entry.threads.len() >= MAX_LIVE_THREADS {
                return Err(format!("{name} already has {MAX_LIVE_THREADS} threads"));
            }
            entry.threads.push(LiveThread {
                id: id.to_string(),
                brain,
                preview: preview.to_string(),
                updated_at: if updated_at.is_empty() {
                    utc_stamp()
                } else {
                    updated_at.to_string()
                },
                folder: folder.display().to_string(),
                review_id: prior,
                lines: lines.to_vec(),
            });
            entry
                .threads
                .iter()
                .find(|live| live.id == id)
                .map(|live| stored_from(name, live))
        }
    };
    if let Some(snap) = snap {
        roster.index.upsert(snap);
    }
    Ok(())
}

pub(crate) fn retarget_folder(
    roster: &Mutex<Roster>,
    name: &str,
    id: &str,
    folder: &Path,
    review_id: &str,
) {
    let mut roster = lock(roster);
    let snap = {
        let Some(entry) = roster
            .entries
            .iter_mut()
            .find(|entry| entry.spec.name == name)
        else {
            return;
        };
        let Some(live) = entry.threads.iter_mut().find(|live| live.id == id) else {
            return;
        };
        live.folder = folder.display().to_string();
        if !review_id.is_empty() {
            live.review_id = review_id.to_string();
        }
        Some(stored_from(name, live))
    };
    if let Some(snap) = snap {
        roster.index.upsert(snap);
    }
}

/// Stores one finished ACP turn on the live thread.
///
/// The next resume reads these lines. Harn threads load their own transcript.
pub(crate) fn note_completed_turn(
    roster: &Mutex<Roster>,
    name: &str,
    id: &str,
    user: &str,
    assistant: &str,
) {
    let mut roster = lock(roster);
    let snap = {
        let Some(entry) = roster
            .entries
            .iter_mut()
            .find(|entry| entry.spec.name == name)
        else {
            return;
        };
        let Some(live) = entry.threads.iter_mut().find(|live| live.id == id) else {
            return;
        };
        push_completed_turn(
            &mut live.lines,
            &mut live.preview,
            &mut live.updated_at,
            user,
            assistant,
        );
        stored_from(name, live)
    };
    roster.index.upsert(snap);
}

fn push_completed_turn(
    lines: &mut Vec<TranscriptLine>,
    preview: &mut String,
    updated_at: &mut String,
    user: &str,
    assistant: &str,
) {
    let user = clip_chars(user.trim(), MAX_STORED_LINE_CHARS);
    let assistant = clip_chars(assistant.trim(), MAX_STORED_LINE_CHARS);
    if !user.is_empty() {
        lines.push(TranscriptLine {
            role: LineRole::User,
            text: user.clone(),
        });
    }
    if !assistant.is_empty() {
        lines.push(TranscriptLine {
            role: LineRole::Assistant,
            text: assistant,
        });
    }
    trim_stored_lines(lines);
    if preview.is_empty() && !user.is_empty() {
        *preview = clip_chars(&user, 200);
    }
    *updated_at = utc_stamp();
}

fn trim_stored_lines(lines: &mut Vec<TranscriptLine>) {
    while lines.len() > MAX_STORED_LINES {
        lines.remove(0);
    }
    let mut bytes: usize = lines.iter().map(|line| line.text.len()).sum();
    while bytes > MAX_STORED_BYTES && lines.len() > 1 {
        let removed = lines.remove(0);
        bytes = bytes.saturating_sub(removed.text.len());
    }
}

fn clip_chars(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

fn conversation_json(row: StoredThread) -> Value {
    let (lines, omitted) = bounded_lines(&row.lines);
    let mut value = json!({
        "agent": row.agent,
        "thread_id": row.id,
        "title": row.preview,
        "updated_at": row.updated_at,
        "omitted": omitted,
        "lines": lines,
    });
    if !row.folder.is_empty() {
        value["folder"] = json!(row.folder);
    }
    value
}

fn bounded_lines(lines: &[TranscriptLine]) -> (Vec<Value>, usize) {
    let mut chosen: Vec<(LineRole, String)> = Vec::new();
    let mut used = 0usize;
    for line in lines.iter().rev() {
        let text = clip_chars(&line.text, MAX_STORED_LINE_CHARS);
        let len = text.chars().count();
        if used > 0 && used.saturating_add(len) > READ_CHAR_BUDGET {
            break;
        }
        let text = if used == 0 && len > READ_CHAR_BUDGET {
            clip_chars(&text, READ_CHAR_BUDGET)
        } else {
            text
        };
        used = used.saturating_add(text.chars().count());
        chosen.push((line.role, text));
        if used >= READ_CHAR_BUDGET {
            break;
        }
    }
    let omitted = lines.len().saturating_sub(chosen.len());
    chosen.reverse();
    let values = chosen
        .into_iter()
        .map(|(role, text)| json!({"role": role_name(role), "text": text}))
        .collect();
    (values, omitted)
}

fn role_name(role: LineRole) -> &'static str {
    match role {
        LineRole::User => "user",
        LineRole::Assistant => "assistant",
        LineRole::Thinking => "thinking",
        LineRole::Tool => "tool",
    }
}

pub(crate) fn remember_saved(roster: &Mutex<Roster>, row: StoredThread) {
    lock(roster).index.upsert(row);
}

pub(crate) fn take_thread(
    roster: &Mutex<Roster>,
    name: &str,
    id: &str,
) -> Result<Option<Arc<Brain>>, String> {
    let mut roster = lock(roster);
    let brain = {
        let entry = roster
            .entries
            .iter_mut()
            .find(|entry| entry.spec.name == name)
            .ok_or_else(|| format!("unknown agent {name}"))?;
        match entry.threads.iter().position(|live| live.id == id) {
            Some(index) => Some(entry.threads.remove(index).brain),
            None => None,
        }
    };
    roster.index.remove(name, id);
    Ok(brain)
}

fn stored_from(name: &str, live: &LiveThread) -> StoredThread {
    StoredThread {
        agent: name.to_string(),
        id: live.id.clone(),
        preview: live.preview.clone(),
        updated_at: live.updated_at.clone(),
        folder: live.folder.clone(),
        review_id: live.review_id.clone(),
        lines: live.lines.clone(),
    }
}

pub(crate) fn logs(roster: &Mutex<Roster>) -> ThreadLog {
    lock(roster).logs.clone()
}

pub(crate) fn thread_checkout(
    roster: &Mutex<Roster>,
    agent: &str,
    id: &str,
) -> Result<(std::path::PathBuf, String), String> {
    let roster = lock(roster);
    if let Some(entry) = roster.entries.iter().find(|entry| entry.spec.name == agent)
        && let Some(live) = entry.threads.iter().find(|live| live.id == id)
    {
        let review_id = if live.review_id.is_empty() {
            crate::review::worktree_id(std::path::Path::new(&live.folder)).unwrap_or_default()
        } else {
            live.review_id.clone()
        };
        return Ok((std::path::PathBuf::from(&live.folder), review_id));
    }
    let Some(row) = roster.index.get(agent, id) else {
        return Err("unknown thread".to_string());
    };
    let review_id = if row.review_id.is_empty() {
        crate::review::worktree_id(std::path::Path::new(&row.folder)).unwrap_or_default()
    } else {
        row.review_id.clone()
    };
    Ok((std::path::PathBuf::from(row.folder), review_id))
}

pub(crate) fn thread_for_review(
    roster: &Mutex<Roster>,
    review_id: &str,
) -> Option<(String, String)> {
    if review_id.is_empty() {
        return None;
    }
    let roster = lock(roster);
    for entry in &roster.entries {
        for live in &entry.threads {
            let found = if live.review_id.is_empty() {
                crate::review::worktree_id(std::path::Path::new(&live.folder))
            } else {
                Some(live.review_id.clone())
            };
            if found.as_deref() == Some(review_id) {
                return Some((entry.spec.name.clone(), live.id.clone()));
            }
        }
    }
    roster.index.list().into_iter().find_map(|row| {
        let found = if row.review_id.is_empty() {
            crate::review::worktree_id(std::path::Path::new(&row.folder))
        } else {
            Some(row.review_id)
        };
        (found.as_deref() == Some(review_id)).then_some((row.agent, row.id))
    })
}

fn ensure_config_dir(roster: &Mutex<Roster>) -> Result<PathBuf, String> {
    if let Some(dir) = lock(roster).config_dir.clone() {
        return Ok(dir);
    }
    let dir = crate::titles::state_dir(None);
    std::fs::create_dir_all(&dir)
        .map_err(|error| format!("failed to create {}: {error}", dir.display()))?;
    let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    lock(roster).config_dir = Some(dir.clone());
    Ok(dir)
}

pub(crate) fn install_missing(
    roster: &Mutex<Roster>,
    desired: &[AgentSpec],
) -> Vec<(String, String)> {
    if lock(roster).from_cli {
        return Vec::new();
    }
    if let Err(error) = ensure_config_dir(roster) {
        return desired
            .iter()
            .map(|spec| (spec.name.clone(), error.clone()))
            .collect();
    }
    let current = {
        lock(roster)
            .entries
            .iter()
            .map(|entry| entry.spec.clone())
            .collect::<Vec<_>>()
    };
    let steps = plan(&current, desired);
    let mut errors = Vec::new();
    for spec in desired {
        let launch_it = steps.iter().any(|step| match step {
            AgentStep::Start { name, .. } | AgentStep::Restart { name, .. } => name == &spec.name,
            AgentStep::Keep { .. } | AgentStep::Stop { .. } => false,
        });
        if !launch_it {
            continue;
        }
        let Some(program) = spec.argv.first() else {
            continue;
        };
        if let Err(error) = ensure_program(program) {
            errors.push((spec.name.clone(), error));
        }
    }
    errors
}

pub(crate) async fn save(
    roster: &Mutex<Roster>,
    desired: Vec<AgentSpec>,
    install_errors: Vec<(String, String)>,
) -> Result<Vec<AgentView>, String> {
    let (from_cli, current) = {
        let roster = lock(roster);
        if roster.applying {
            return Err("agents are updating".to_string());
        }
        (
            roster.from_cli,
            roster
                .entries
                .iter()
                .map(|entry| entry.spec.clone())
                .collect::<Vec<_>>(),
        )
    };
    if from_cli {
        return Err("stop mancerd and start it without --agent".to_string());
    }
    let dir = ensure_config_dir(roster)?;
    write_catalog(&dir, &desired)?;
    lock(roster).applying = true;
    let guard = ApplyFlag(roster);
    let steps = plan(&current, &desired);
    let mut kept = Vec::new();
    let mut doomed = Vec::new();
    {
        let mut roster = lock(roster);
        let entries = std::mem::take(&mut roster.entries);
        for entry in entries {
            let name = entry.spec.name.clone();
            let drop_it = steps.iter().any(|step| match step {
                AgentStep::Stop { name: stopped } | AgentStep::Restart { name: stopped, .. } => {
                    stopped == &name
                }
                AgentStep::Keep { .. } | AgentStep::Start { .. } => false,
            });
            if drop_it {
                doomed.push(entry);
            } else {
                kept.push(entry);
            }
        }
    }
    for entry in doomed {
        release(entry).await;
    }
    let mut fresh = Vec::new();
    for spec in &desired {
        let launch_it = steps.iter().any(|step| match step {
            AgentStep::Start { name, .. } | AgentStep::Restart { name, .. } => name == &spec.name,
            AgentStep::Keep { .. } | AgentStep::Stop { .. } => false,
        });
        if !launch_it {
            continue;
        }
        if let Some((_, error)) = install_errors.iter().find(|(name, _)| name == &spec.name) {
            fresh.push(Entry {
                spec: spec.clone(),
                threads: Vec::new(),
                error: error.clone(),
            });
            continue;
        }
        fresh.push(record(spec.clone()));
    }
    let views = {
        let mut roster = lock(roster);
        let mut next = Vec::new();
        for spec in &desired {
            if let Some(index) = kept.iter().position(|entry| entry.spec.name == spec.name) {
                let mut entry = kept.swap_remove(index);
                entry.spec = spec.clone();
                next.push(entry);
            } else if let Some(index) = fresh.iter().position(|entry| entry.spec.name == spec.name)
            {
                next.push(fresh.swap_remove(index));
            }
        }
        roster.entries = next;
        roster.views()
    };
    drop(guard);
    Ok(views)
}

pub(crate) async fn shutdown(roster: &Mutex<Roster>) {
    wait_boot(roster);
    let entries = {
        let mut roster = lock(roster);
        std::mem::take(&mut roster.entries)
    };
    for entry in entries {
        release(entry).await;
    }
}

struct ApplyFlag<'a>(&'a Mutex<Roster>);

impl Drop for ApplyFlag<'_> {
    fn drop(&mut self) {
        lock(self.0).applying = false;
    }
}

struct AdapterPin {
    package: &'static str,
    version: &'static str,
    integrity: &'static str,
}

fn adapter_pin(program: &str) -> Option<AdapterPin> {
    match program {
        "claude-agent-acp" => Some(AdapterPin {
            package: "@agentclientprotocol/claude-agent-acp",
            version: "0.108.1",
            integrity: "sha512-Qn1EjtmqJtEhwvMLfeWPZXLv9++hfM5dkAiVOTJEp28TBcebLR7Gypm7KGWAf1g7/ei1R3w3teOlMIl9f3+j4Q==",
        }),
        "codex-acp" => Some(AdapterPin {
            package: "@agentclientprotocol/codex-acp",
            version: "2.7.0",
            integrity: "sha512-fFFU/tV5DltBzN4cZIh5tJEWGTZFXbwHU7I5RxPkmrGraw3jhAIuvTeudYwK3wAbV311WgIi7qONl2I8uRV2jw==",
        }),
        _ => None,
    }
}

fn ensure_program(program: &str) -> Result<(), String> {
    if resolve_program(program).is_some() {
        return Ok(());
    }
    let Some(pin) = adapter_pin(program) else {
        return Ok(());
    };
    install_adapter(&pin)?;
    if resolve_program(program).is_some() {
        Ok(())
    } else {
        Err(format!("{program} is not on PATH after npm install"))
    }
}

fn install_adapter(pin: &AdapterPin) -> Result<(), String> {
    let npm = resolve_program("npm").ok_or_else(|| "npm is not available".to_string())?;
    let dir = std::env::temp_dir().join(format!("mancer-npm-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)
        .map_err(|error| format!("npm install {} failed: {error}", pin.package))?;
    let spec = format!("{}@{}", pin.package, pin.version);
    let packed = npm_output(&npm, &dir, &["pack", &spec, "--ignore-scripts"])?;
    if !packed.status.success() {
        return Err(format!("npm pack {spec} failed"));
    }
    let tarball = packed_tarball(&dir)?;
    let digest = sha512_base64(&tarball)?;
    let expected = pin
        .integrity
        .strip_prefix("sha512-")
        .unwrap_or(pin.integrity);
    if digest != expected {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(format!("npm integrity mismatch for {spec}"));
    }
    let mut child = npm_command(&npm)
        .args(["install", "-g", "--ignore-scripts"])
        .arg(&tarball)
        .current_dir(&dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|error| format!("npm is not available: {error}"))?;
    let stderr = child.stderr.take();
    let reader = std::thread::spawn(move || {
        let mut err = String::new();
        if let Some(stderr) = stderr {
            use std::io::Read;
            let mut limited = stderr.take(4096);
            let _ = limited.read_to_string(&mut err);
            let mut stderr = limited.into_inner();
            let mut rest = Vec::new();
            let _ = stderr.read_to_end(&mut rest);
        }
        err
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = reader.join();
                return Err(format!("npm install {spec} timed out"));
            }
            Err(error) => {
                let _ = reader.join();
                return Err(format!("npm install {spec} failed: {error}"));
            }
        }
    };
    let err = reader.join().unwrap_or_default();
    let _ = std::fs::remove_dir_all(&dir);
    if status.success() {
        return Ok(());
    }
    let err = err.trim();
    let detail = if err.is_empty() {
        "npm install failed".to_string()
    } else {
        format!("npm install failed: {err}")
    };
    Err(cap(&detail))
}

fn npm_command(npm: &Path) -> std::process::Command {
    let mut command = std::process::Command::new(npm);
    command.env_clear();
    if let Some(path) = std::env::var_os("PATH") {
        command.env("PATH", path);
    }
    if let Some(home) = std::env::var_os("HOME") {
        command.env("HOME", home);
    }
    command
}

fn npm_output(npm: &Path, dir: &Path, args: &[&str]) -> Result<std::process::Output, String> {
    npm_command(npm)
        .args(args)
        .current_dir(dir)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|error| format!("npm is not available: {error}"))
}

fn packed_tarball(dir: &Path) -> Result<PathBuf, String> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(|error| format!("npm pack failed: {error}"))? {
        let entry = entry.map_err(|error| format!("npm pack failed: {error}"))?;
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "tgz") {
            found.push(path);
        }
    }
    if found.len() == 1 {
        Ok(found.remove(0))
    } else {
        Err("npm pack did not write one tarball".to_string())
    }
}

fn sha512_base64(path: &Path) -> Result<String, String> {
    let digest = std::process::Command::new("openssl")
        .args(["dgst", "-sha512", "-binary"])
        .arg(path)
        .output()
        .map_err(|error| format!("openssl is not available: {error}"))?;
    if !digest.status.success() {
        return Err("openssl could not hash the npm tarball".to_string());
    }
    let encoded = std::process::Command::new("base64")
        .arg("-w0")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .map_err(|error| format!("base64 is not available: {error}"))?;
    use std::io::Write;
    let mut child = encoded;
    child
        .stdin
        .as_mut()
        .ok_or_else(|| "base64 stdin closed".to_string())?
        .write_all(&digest.stdout)
        .map_err(|error| format!("base64 failed: {error}"))?;
    let output = child
        .wait_with_output()
        .map_err(|error| format!("base64 failed: {error}"))?;
    if !output.status.success() {
        return Err("base64 failed".to_string());
    }
    String::from_utf8(output.stdout)
        .map(|text| text.trim().to_string())
        .map_err(|_| "base64 returned invalid text".to_string())
}

const PROCESS_ENV: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TMPDIR",
    "TERM",
    "XDG_RUNTIME_DIR",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_CACHE_HOME",
    "HARN_HOME",
];

const MODEL_ENV: &[&str] = &[
    "SUPERGLUE_GATEWAY_KEY",
    "SUPERGLUE_GATEWAY_URL",
    "SUPERGLUE_GATEWAY_ORIGIN_URL",
    "SUPERGLUE_GATEWAY_MODELS_URL",
    "OPENAI_API_KEY",
    "OPENAI_BASE_URL",
    "ANTHROPIC_API_KEY",
    "XAI_API_KEY",
    "GROQ_API_KEY",
    "OPENROUTER_API_KEY",
    "OPENROUTER_GATEWAY_KEY",
    "RUNINFRA_GATEWAY_KEY",
    "VERCEL_GATEWAY_KEY",
    "AWS_BEARER_TOKEN_BEDROCK",
    "BEDROCK_API_KEY",
    "BEDROCK_BASE_URL",
    "AWS_REGION",
    "AWS_DEFAULT_REGION",
    "TYPESAFE_API_KEY",
    "TYPESAFE_BASE_URL",
];

const ARGV_ENV: &[&str] = &["PATH", "HOME", "USER", "LANG", "TMPDIR"];

fn launch_command(argv: &[String], env_file: Option<&Path>) -> Vec<String> {
    let exe = std::env::current_exe().ok();
    let name = exe
        .as_ref()
        .and_then(|path| path.file_name())
        .and_then(|name| name.to_str());
    let path = exe.as_ref().map(|path| path.to_string_lossy().into_owned());
    command_argv(
        name,
        path.as_deref(),
        argv,
        env_file.and_then(|path| path.to_str()),
        |key| std::env::var(key),
    )
}

fn command_argv(
    exe_name: Option<&str>,
    exe_path: Option<&str>,
    argv: &[String],
    env_file: Option<&str>,
    lookup: fn(&str) -> Result<String, std::env::VarError>,
) -> Vec<String> {
    if exe_name == Some("mancerd")
        && let Some(path) = exe_path.filter(|path| !path.is_empty())
    {
        let mut wrapped = Vec::with_capacity(argv.len() + 5);
        wrapped.push(path.to_string());
        wrapped.push("--clean-env".to_string());
        if let Some(file) = env_file.filter(|file| !file.is_empty()) {
            wrapped.push("--env-file".to_string());
            wrapped.push(file.to_string());
        }
        wrapped.push("--".to_string());
        wrapped.extend(argv.iter().cloned());
        return wrapped;
    }
    let mut clean = vec!["/usr/bin/env".to_string(), "-i".to_string()];
    for (key, value) in copied_env(ARGV_ENV, lookup) {
        clean.push(format!("{key}={value}"));
    }
    clean.extend(argv.iter().cloned());
    clean
}

pub(crate) fn exec_clean_agent_env() -> ! {
    let mut args = std::env::args_os();
    let _program = args.next();
    let _flag = args.next();
    let mut env_file = None;
    let marker = args.next();
    if marker.as_deref() == Some(std::ffi::OsStr::new("--env-file")) {
        env_file = args.next();
        let separator = args.next();
        if separator.as_deref() != Some(std::ffi::OsStr::new("--")) {
            eprintln!("mancerd: clean env needs -- before the command");
            std::process::exit(1);
        }
    } else if marker.as_deref() != Some(std::ffi::OsStr::new("--")) {
        eprintln!("mancerd: clean env needs -- before the command");
        std::process::exit(1);
    }
    let Some(program) = args.next().filter(|program| !program.is_empty()) else {
        eprintln!("mancerd: clean env needs a command");
        std::process::exit(1);
    };
    let extra = env_file
        .as_deref()
        .map(Path::new)
        .map(read_agent_env_file)
        .unwrap_or_default();
    let mut command = std::process::Command::new(program);
    command.args(args);
    command.env_clear();
    for (key, value) in agent_environment(|key| std::env::var(key)) {
        command.env(key, value);
    }
    for (key, value) in extra {
        command.env(key, value);
    }
    let error = {
        use std::os::unix::process::CommandExt;
        command.exec()
    };
    eprintln!("mancerd: the agent did not start: {error}");
    std::process::exit(1);
}

fn write_agent_env_file(env: &[(String, String)]) -> Result<PathBuf, String> {
    for (key, value) in env {
        if !mancer_lua::env_key_allowed(key) || value.contains('\0') || value.len() > 4 * 1024 {
            return Err("agent env was rejected".to_string());
        }
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let path =
        std::env::temp_dir().join(format!("mancer-agent-env-{}-{nanos}", std::process::id()));
    let mut body = String::from("[\n");
    for (key, value) in env {
        body.push_str("  [");
        body.push_str(&json_string(key));
        body.push(',');
        body.push_str(&json_string(value));
        body.push_str("],\n");
    }
    body.push_str("]\n");
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(&path)
            .map_err(|error| format!("failed to write the agent env file: {error}"))?;
        file.write_all(body.as_bytes())
            .map_err(|error| format!("failed to write the agent env file: {error}"))?;
    }
    Ok(path)
}

fn read_agent_env_file(path: &Path) -> Vec<(String, String)> {
    let bytes = {
        use std::os::unix::fs::OpenOptionsExt;
        const O_NOFOLLOW: i32 = 0x20000;
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(O_NOFOLLOW)
            .open(path);
        let Ok(file) = file else {
            let _ = std::fs::remove_file(path);
            return Vec::new();
        };
        let meta = file.metadata().ok();
        let allowed = meta
            .as_ref()
            .is_some_and(|meta| meta.mode() & 0o777 == 0o600);
        let mut bytes = Vec::new();
        if allowed && meta.as_ref().is_some_and(|meta| meta.len() <= 256 * 1024) {
            use std::io::Read;
            let mut file = file;
            let _ = file.read_to_end(&mut bytes);
        }
        let _ = std::fs::remove_file(path);
        if !allowed {
            return Vec::new();
        }
        bytes
    };
    let Ok(text) = String::from_utf8(bytes) else {
        return Vec::new();
    };
    parse_env_pairs(&text)
        .into_iter()
        .filter(|(key, value)| {
            mancer_lua::env_key_allowed(key) && !value.contains('\0') && value.len() <= 4 * 1024
        })
        .collect()
}

fn parse_env_pairs(text: &str) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    let bytes = text.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'[' {
            index += 1;
            if bytes.get(index) == Some(&b'"') {
                let Some(key) = read_json_string(bytes, &mut index) else {
                    break;
                };
                if bytes.get(index) == Some(&b',') {
                    index += 1;
                }
                let Some(value) = read_json_string(bytes, &mut index) else {
                    break;
                };
                pairs.push((key, value));
            }
        } else {
            index += 1;
        }
    }
    pairs
}

fn json_string(value: &str) -> String {
    let mut out = String::from("\"");
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            ch if ch.is_control() => out.push_str(&format!("\\u{:04x}", u32::from(ch))),
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}

fn read_json_string(bytes: &[u8], index: &mut usize) -> Option<String> {
    while bytes.get(*index).is_some_and(u8::is_ascii_whitespace) {
        *index += 1;
    }
    if bytes.get(*index) != Some(&b'"') {
        return None;
    }
    *index += 1;
    let mut raw = Vec::new();
    while let Some(byte) = bytes.get(*index).copied() {
        *index += 1;
        match byte {
            b'"' => return String::from_utf8(raw).ok(),
            b'\\' => {
                let next = bytes.get(*index).copied()?;
                *index += 1;
                match next {
                    b'"' => raw.push(b'"'),
                    b'\\' => raw.push(b'\\'),
                    b'n' => raw.push(b'\n'),
                    b'r' => raw.push(b'\r'),
                    _ => return None,
                }
            }
            byte if byte < 0x20 => return None,
            byte => raw.push(byte),
        }
    }
    None
}

fn agent_environment(
    lookup: fn(&str) -> Result<String, std::env::VarError>,
) -> Vec<(String, String)> {
    let mut names = Vec::with_capacity(PROCESS_ENV.len() + MODEL_ENV.len());
    names.extend_from_slice(PROCESS_ENV);
    names.extend_from_slice(MODEL_ENV);
    copied_env(&names, lookup)
}

fn copied_env(
    names: &[&str],
    lookup: fn(&str) -> Result<String, std::env::VarError>,
) -> Vec<(String, String)> {
    names
        .iter()
        .filter_map(|key| {
            let value = lookup(key).ok()?;
            if value.is_empty() || value.contains('\0') {
                return None;
            }
            Some(((*key).to_string(), value))
        })
        .collect()
}

/// The stdio proxy for this daemon. A missing binary leaves the session without it.
pub(crate) fn mancer_command(socket: &Path) -> Option<McpCommand> {
    let command = locate_mancer_mcp(std::env::current_exe().ok().as_deref(), |name| {
        resolve_program(name)
    })?;
    if !command.is_absolute() {
        return None;
    }
    Some(McpCommand {
        command,
        socket: socket.to_path_buf(),
    })
}

fn locate_mancer_mcp(
    exe: Option<&Path>,
    on_path: impl Fn(&str) -> Option<PathBuf>,
) -> Option<PathBuf> {
    if let Some(exe) = exe
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join("mancer-mcp");
        if sibling.is_file() {
            return Some(sibling);
        }
    }
    on_path("mancer-mcp")
}

fn resolve_program(program: &str) -> Option<PathBuf> {
    if program.contains('/') {
        let path = PathBuf::from(program);
        return path.is_file().then_some(path);
    }
    if let Some(path) = search_path(program) {
        return Some(path);
    }
    let dir = npm_global_bin()?;
    let candidate = dir.join(program);
    candidate.is_file().then_some(candidate)
}

fn search_path(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).find_map(|dir| {
        let candidate = dir.join(program);
        candidate.is_file().then_some(candidate)
    })
}

fn npm_global_bin() -> Option<PathBuf> {
    let output = std::process::Command::new("npm")
        .args(["prefix", "-g"])
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let prefix = String::from_utf8(output.stdout).ok()?;
    let dir = PathBuf::from(prefix.trim()).join("bin");
    dir.is_dir().then_some(dir)
}

fn record(spec: AgentSpec) -> Entry {
    let error = ready_error(&spec);
    Entry {
        spec,
        threads: Vec::new(),
        error,
    }
}

fn ready_error(spec: &AgentSpec) -> String {
    let Some(program) = spec.argv.first() else {
        return String::new();
    };
    if resolve_program(program).is_some() {
        String::new()
    } else {
        format!("{program} is not installed")
    }
}

async fn launch(
    spec: &AgentSpec,
    project: &Path,
    folder: &Path,
    decide: &Decide,
    ask: &AskText,
    mcp: Option<McpCommand>,
) -> Result<Brain, String> {
    if spec.argv.is_empty() {
        let session = Session::open(folder)
            .await
            .map_err(|error| cap(&error.to_string()))?;
        return Ok(Brain::Harn(Box::new(session)));
    }
    let mut argv = spec.argv.clone();
    let program = argv[0].clone();
    let Some(path) = resolve_program(&program) else {
        return Err(format!("{program} is not installed"));
    };
    argv[0] = path.to_string_lossy().into_owned();
    let env_file = if spec.env.is_empty() {
        None
    } else {
        Some(write_agent_env_file(&spec.env)?)
    };
    if env_file.is_some()
        && std::env::current_exe()
            .ok()
            .and_then(|path| path.file_name().map(|name| name.to_os_string()))
            .as_deref()
            != Some(std::ffi::OsStr::new("mancerd"))
    {
        return Err("agent env needs the mancerd clean-env wrapper".to_string());
    }
    let argv = launch_command(&argv, env_file.as_deref());
    let decide = Arc::clone(decide);
    let ask = Arc::clone(ask);
    let agent_name = spec.name.clone();
    let question_agent = agent_name.clone();
    let folder_cb = folder.to_path_buf();
    let question_folder = folder_cb.clone();
    let thread_slot = Arc::new(Mutex::new(String::new()));
    let thread_cb = Arc::clone(&thread_slot);
    let question_thread = Arc::clone(&thread_slot);
    let system = mancer_acp::compose_system(&spec.system);
    let handle = AgentHandle::launch(
        argv,
        project.to_path_buf(),
        mcp,
        system,
        move |permission| {
            let thread_id = thread_cb
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .clone();
            decide(&agent_name, &thread_id, &folder_cb, permission)
        },
        move |question| {
            let thread_id = question_thread
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .clone();
            ask(&question_agent, &thread_id, &question_folder, question)
        },
    )
    .await
    .map_err(|error| cap(&error.to_string()))?;
    Ok(Brain::Acp {
        handle,
        thread_slot,
    })
}

async fn release(mut entry: Entry) {
    for live in std::mem::take(&mut entry.threads) {
        release_brain(live.brain).await;
    }
}

pub(crate) async fn release_brain(brain: Arc<Brain>) {
    match Arc::try_unwrap(brain) {
        Ok(Brain::Harn(session)) => session.shutdown().await,
        Ok(Brain::Acp { .. }) => {}
        Err(shared) => drop(shared),
    }
}

pub(crate) fn utc_stamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    format_unix(secs)
}

fn format_unix(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let tod = secs % 86_400;
    let hour = tod / 3_600;
    let minute = (tod % 3_600) / 60;
    let second = tod % 60;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

fn civil_from_days(mut z: i64) -> (i32, u32, u32) {
    z += 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { year + 1 } else { year };
    (year as i32, month as u32, day as u32)
}

fn write_catalog(dir: &Path, specs: &[AgentSpec]) -> Result<(), String> {
    let path = dir.join("agents.lua");
    let tmp = dir.join(".agents.lua.tmp");
    std::fs::write(&tmp, render_catalog(specs))
        .map_err(|source| format!("failed to write {}: {source}", tmp.display()))?;
    std::fs::rename(&tmp, &path)
        .map_err(|source| format!("failed to write {}: {source}", path.display()))?;
    Ok(())
}

fn render_catalog(specs: &[AgentSpec]) -> String {
    let mut out = String::new();
    for spec in specs {
        out.push_str("mancer.agent({\n  name = ");
        out.push_str(&lua_string(&spec.name));
        out.push_str(",\n  argv = { ");
        for (index, word) in spec.argv.iter().enumerate() {
            if index > 0 {
                out.push_str(", ");
            }
            out.push_str(&lua_string(word));
        }
        out.push_str(" },\n");
        if !spec.system.is_empty() {
            out.push_str("  system = ");
            out.push_str(&lua_string(&spec.system));
            out.push_str(",\n");
        }
        if let Some(model) = &spec.model {
            out.push_str("  model = ");
            out.push_str(&lua_string(model));
            out.push_str(",\n");
        }
        if let Some(thinking) = &spec.thinking {
            out.push_str("  thinking = ");
            out.push_str(&lua_string(thinking));
            out.push_str(",\n");
        }
        if let Some(folder) = &spec.default_folder {
            out.push_str("  default_folder = ");
            out.push_str(&lua_string(folder));
            out.push_str(",\n");
        }
        if !spec.env.is_empty() {
            out.push_str("  env = { ");
            for (index, (key, value)) in spec.env.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                out.push_str(key);
                out.push_str(" = ");
                out.push_str(&lua_string(value));
            }
            out.push_str(" },\n");
        }
        if spec.require_review {
            out.push_str("  require_review = true,\n");
        }
        out.push_str("})\n");
    }
    out
}

fn lua_string(text: &str) -> String {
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

fn lock(roster: &Mutex<Roster>) -> std::sync::MutexGuard<'_, Roster> {
    roster.lock().unwrap_or_else(|poison| poison.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(name: &str, argv: &[&str]) -> AgentSpec {
        AgentSpec::new(name, argv.iter().map(|word| (*word).to_string()).collect())
    }

    #[test]
    fn plan_stops_a_removed_agent_and_starts_a_new_one() {
        let current = vec![
            spec("harn", &["harn", "acp"]),
            spec("claude-code", &["claude-agent-acp"]),
        ];
        let desired = vec![
            spec("harn", &["harn", "acp"]),
            spec("codex", &["codex-acp"]),
        ];
        let steps = plan(&current, &desired);
        assert_eq!(
            steps,
            vec![
                AgentStep::Stop {
                    name: "claude-code".to_string(),
                },
                AgentStep::Keep {
                    name: "harn".to_string(),
                },
                AgentStep::Start {
                    name: "codex".to_string(),
                    argv: vec!["codex-acp".to_string()],
                },
            ]
        );
    }

    #[test]
    fn plan_restarts_when_the_env_changes_and_the_catalog_keeps_lua_fields() {
        let mut current = spec("harn", &["harn", "acp"]);
        let mut desired = spec("harn", &["harn", "acp"]);
        desired
            .env
            .push(("MANCER_EXTRA".to_string(), "1".to_string()));
        desired.model = Some("stub-model".to_string());
        desired.require_review = true;
        let steps = plan(&[current.clone()], &[desired.clone()]);
        assert!(matches!(steps[0], AgentStep::Restart { .. }));
        current.env = desired.env.clone();
        current.model = desired.model.clone();
        current.require_review = true;
        let steps = plan(&[current], &[desired.clone()]);
        assert!(matches!(steps[0], AgentStep::Keep { .. }));
        let catalog = render_catalog(&[desired]);
        assert!(catalog.contains("stub-model"));
        assert!(catalog.contains("MANCER_EXTRA"));
        assert!(catalog.contains("require_review = true"));
    }

    #[test]
    fn plan_restarts_when_the_arguments_change() {
        let current = vec![spec("harn", &["harn", "acp"])];
        let desired = vec![spec("harn", &["harn", "acp", "--verbose"])];
        let steps = plan(&current, &desired);
        assert_eq!(
            steps,
            vec![AgentStep::Restart {
                name: "harn".to_string(),
                argv: vec![
                    "harn".to_string(),
                    "acp".to_string(),
                    "--verbose".to_string()
                ],
            }]
        );
    }

    #[test]
    fn a_pending_boot_waits_until_it_is_marked() {
        let boot = Boot::pending();
        let ready = boot
            .ready
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        assert!(!*ready);
        drop(ready);
        boot.notify();
        boot.wait();
    }

    #[test]
    fn known_adapters_use_fixed_npm_packages() {
        assert_eq!(
            adapter_pin("claude-agent-acp").map(|pin| pin.package),
            Some("@agentclientprotocol/claude-agent-acp")
        );
        assert_eq!(
            adapter_pin("codex-acp").map(|pin| pin.version),
            Some("2.7.0")
        );
        assert!(adapter_pin("harn").is_none());
        assert!(adapter_pin("agent").is_none());
        assert!(adapter_pin("npm install evil").is_none());
    }

    #[test]
    fn a_missing_program_name_does_not_resolve() {
        assert!(resolve_program("mancer-not-a-program-xyz").is_none());
    }

    #[test]
    fn the_mcp_binary_beside_the_daemon_wins() -> Result<(), String> {
        let dir = std::env::temp_dir().join(format!("mancer-bin-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let exe = dir.join("mancerd");
        let sibling = dir.join("mancer-mcp");
        std::fs::write(&exe, b"").map_err(|error| error.to_string())?;
        std::fs::write(&sibling, b"").map_err(|error| error.to_string())?;
        let found = locate_mancer_mcp(Some(&exe), |_| Some(PathBuf::from("/usr/bin/other")));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(found, Some(sibling));
        assert!(locate_mancer_mcp(None, |_| None).is_none());
        Ok(())
    }

    #[test]
    fn unix_epoch_formats_as_utc() {
        assert_eq!(format_unix(0), "1970-01-01T00:00:00Z");
        assert_eq!(format_unix(1_700_000_000), "2023-11-14T22:13:20Z");
    }

    #[test]
    fn a_saved_agent_is_ready_before_any_thread_starts() {
        let decide: Decide = Arc::new(|_, _, _, _| Decision::Deny);
        let mut roster = Roster::pending(
            Vec::new(),
            false,
            None,
            PathBuf::from("/tmp"),
            decide,
            Arc::new(|_, _, _, _| QuestionAnswer::Cancel),
            None,
        );
        roster.applying = false;
        roster.entries.push(record(spec("harn", &[])));
        roster
            .entries
            .push(record(spec("cursor", &["mancer-not-a-program-xyz"])));
        let views = roster.views();
        assert_eq!(views[0].state, "running");
        assert!(views[0].error.is_empty());
        assert_eq!(views[1].state, "failed");
        assert!(views[1].error.contains("not installed"));
        assert!(roster.thread_rows().is_empty());
        assert_eq!(roster.pick(Some("harn")).as_deref(), Ok("harn"));
        assert!(roster.pick(Some("cursor")).is_err());
        assert!(matches!(
            roster.thread_by_id("18ec87abab4ea211"),
            Err(error) if error.contains("unknown thread")
        ));
    }

    #[test]
    fn model_credentials_stay_out_of_the_command_line() {
        let argv = command_argv(
            Some("mancerd"),
            Some("/usr/bin/mancerd"),
            &["harn".to_string(), "acp".to_string()],
            None,
            |_| Err(std::env::VarError::NotPresent),
        );
        assert_eq!(
            argv,
            vec![
                "/usr/bin/mancerd".to_string(),
                "--clean-env".to_string(),
                "--".to_string(),
                "harn".to_string(),
                "acp".to_string(),
            ]
        );
        let copied = agent_environment(|key| match key {
            "OPENAI_API_KEY" => Ok("sk-test".to_string()),
            "SUPERGLUE_GATEWAY_KEY" => Ok("gw-test".to_string()),
            "UNRELATED_TOKEN" => Ok("nope".to_string()),
            "HOME" => Ok(String::new()),
            "PATH" => Ok("a\0b".to_string()),
            _ => Err(std::env::VarError::NotPresent),
        });
        assert!(
            copied
                .iter()
                .any(|(key, value)| key == "OPENAI_API_KEY" && value == "sk-test")
        );
        assert!(
            copied
                .iter()
                .any(|(key, value)| key == "SUPERGLUE_GATEWAY_KEY" && value == "gw-test")
        );
        assert!(
            !copied
                .iter()
                .any(|(key, _)| { key == "UNRELATED_TOKEN" || key == "HOME" || key == "PATH" })
        );
    }

    #[test]
    fn a_test_binary_still_clears_the_environment() {
        let argv = command_argv(
            Some("mancer-daemon"),
            Some("/tmp/test"),
            &["stub".to_string()],
            None,
            |_| Err(std::env::VarError::NotPresent),
        );
        assert_eq!(argv[0], "/usr/bin/env");
        assert_eq!(argv[1], "-i");
        assert_eq!(argv.last().map(String::as_str), Some("stub"));
        assert!(!argv.iter().any(|arg| arg.starts_with("OPENAI_API_KEY=")));
    }

    #[test]
    fn a_quote_in_an_argument_stays_inside_the_lua_string() {
        let text = render_catalog(&[spec("harn", &["harn", "a\"b\\c"])]);
        assert!(text.contains(r#""a\"b\\c""#), "{text}");
    }

    #[test]
    fn a_completed_turn_is_kept_for_the_next_resume() {
        let mut lines = Vec::new();
        let mut preview = String::new();
        let mut updated_at = String::new();
        push_completed_turn(
            &mut lines,
            &mut preview,
            &mut updated_at,
            "Hi What can I help you with?",
            "Hi! What can I help you with?",
        );
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].role, LineRole::User);
        assert_eq!(lines[0].text, "Hi What can I help you with?");
        assert_eq!(lines[1].role, LineRole::Assistant);
        assert_eq!(preview, "Hi What can I help you with?");
        assert!(!updated_at.is_empty());

        let kept_preview = preview.clone();
        push_completed_turn(&mut lines, &mut preview, &mut updated_at, "second", "reply");
        assert_eq!(lines.len(), 4);
        assert_eq!(preview, kept_preview);

        let mut bulky = Vec::new();
        let mut bulky_preview = String::new();
        let mut bulky_updated = String::new();
        let wide = "x".repeat(MAX_STORED_LINE_CHARS);
        for _ in 0..MAX_STORED_LINES {
            push_completed_turn(
                &mut bulky,
                &mut bulky_preview,
                &mut bulky_updated,
                &wide,
                &wide,
            );
        }
        assert!(bulky.len() <= MAX_STORED_LINES);
        assert!(bulky.iter().map(|line| line.text.len()).sum::<usize>() <= MAX_STORED_BYTES);
        assert_eq!(
            bulky.last().map(|line| line.role),
            Some(LineRole::Assistant)
        );
    }

    #[test]
    fn saved_threads_return_after_the_roster_reopens() {
        let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("temp dir: {error:?}"));
        let index = crate::thread_index::ThreadIndex::open(Some(dir.path()));
        index.upsert(StoredThread {
            agent: "harn".to_string(),
            id: "t1".to_string(),
            preview: "hi".to_string(),
            updated_at: "2026-12-02T18:00:00Z".to_string(),
            folder: dir.path().display().to_string(),
            review_id: String::new(),
            lines: vec![TranscriptLine {
                role: LineRole::User,
                text: "hi".to_string(),
            }],
        });
        drop(index);
        let decide: Decide = Arc::new(|_, _, _, _| Decision::Allow);
        let roster = Roster::pending(
            Vec::new(),
            false,
            Some(dir.path().to_path_buf()),
            dir.path().to_path_buf(),
            decide,
            Arc::new(|_, _, _, _| QuestionAnswer::Cancel),
            None,
        );
        let rows = roster.saved_rows();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "harn");
        assert_eq!(rows[0].id, "t1");
        let full = roster
            .saved_thread("harn", "t1")
            .unwrap_or_else(|| panic!("saved thread"));
        assert_eq!(full.lines[0].text, "hi");
    }

    #[test]
    fn a_saved_conversation_returns_the_newest_lines() {
        let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("temp dir: {error:?}"));
        let index = crate::thread_index::ThreadIndex::open(Some(dir.path()));
        let mut lines = Vec::new();
        for n in 0..30 {
            lines.push(TranscriptLine {
                role: LineRole::User,
                text: format!("user {n} {}", "x".repeat(1_000)),
            });
            lines.push(TranscriptLine {
                role: LineRole::Assistant,
                text: format!("assistant {n}"),
            });
        }
        index.upsert(StoredThread {
            agent: "harn".to_string(),
            id: "t1".to_string(),
            preview: "New thread".to_string(),
            updated_at: "2026-12-07T03:47:59Z".to_string(),
            folder: dir.path().display().to_string(),
            review_id: String::new(),
            lines,
        });
        index.upsert(StoredThread {
            agent: "claude-code".to_string(),
            id: "t1".to_string(),
            preview: "other".to_string(),
            updated_at: "2026-12-07T03:48:00Z".to_string(),
            folder: dir.path().display().to_string(),
            review_id: String::new(),
            lines: vec![TranscriptLine {
                role: LineRole::User,
                text: "other project".to_string(),
            }],
        });
        drop(index);
        let decide: Decide = Arc::new(|_, _, _, _| Decision::Allow);
        let roster = Roster::pending(
            Vec::new(),
            false,
            Some(dir.path().to_path_buf()),
            dir.path().to_path_buf(),
            decide,
            Arc::new(|_, _, _, _| QuestionAnswer::Cancel),
            None,
        );
        assert_eq!(
            roster
                .conversation(None, "missing")
                .map_or_else(|error| error, |_| panic!("missing thread")),
            "unknown thread"
        );
        let ambiguous = roster
            .conversation(None, "t1")
            .map_or_else(|error| error, |_| panic!("two agents share the id"));
        assert!(
            ambiguous.contains("claude-code") && ambiguous.contains("harn"),
            "{ambiguous}"
        );
        let value = roster
            .conversation(Some("harn"), "t1")
            .unwrap_or_else(|error| panic!("harn thread: {error:?}"));
        assert_eq!(value["agent"], "harn");
        assert_eq!(value["thread_id"], "t1");
        assert_eq!(value["title"], "New thread");
        assert!(value["omitted"].as_u64().unwrap_or(0) > 0);
        let shown = value["lines"].as_array().unwrap_or_else(|| panic!("lines"));
        let last = shown.last().unwrap_or_else(|| panic!("newest line"));
        assert_eq!(last["role"], "assistant");
        assert_eq!(last["text"], "assistant 29");
        assert!(
            shown
                .iter()
                .all(|line| !line["text"].as_str().unwrap_or("").starts_with("user 0 "))
        );
        let chars: usize = shown
            .iter()
            .map(|line| line["text"].as_str().unwrap_or("").chars().count())
            .sum();
        assert!(chars <= READ_CHAR_BUDGET);
    }
}
