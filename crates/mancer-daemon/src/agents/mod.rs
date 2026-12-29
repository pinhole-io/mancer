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

mod catalog;
mod command;
mod conversation_completed;
mod env_agent;
mod flag;
mod install_launch;
mod thread_store;

#[cfg(test)]
use catalog::render_catalog;
pub(crate) use command::mancer_command;
use command::record;
#[cfg(test)]
use command::{command_argv, locate_mancer_mcp, resolve_program};
#[cfg(test)]
use conversation_completed::push_completed_turn;
pub(crate) use conversation_completed::{note_completed_turn, remember_saved};
pub(crate) use env_agent::exec_clean_agent_env;
use flag::ApplyFlag;
pub(crate) use flag::save;
#[cfg(test)]
use install_launch::{adapter_pin, agent_environment, format_unix};
pub(crate) use install_launch::{install_missing, release_brain, shutdown, utc_stamp};
use install_launch::{launch, lock};
pub(crate) use thread_store::{
    logs, retarget_folder, store_thread, take_thread, thread_checkout, thread_for_review,
};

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

#[cfg(test)]
mod tests;
