//! Socket accept loop, one session, and the prompt path.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mancer_acp::PermissionAsk;
use mancer_lua::{InMemoryStore, Runtime};
use mancer_protocol::{Decision, ServerNotice, SessionId};
use porque::turn::TurnEngine;
use tokio::runtime::Handle;

use crate::agents::{self, Roster};
use crate::jobs::JobHost;

use super::desk::*;
use super::hub::*;
use super::turn::*;

pub(super) struct McpSessions {
    pub(super) roster: Arc<Mutex<Roster>>,
    pub(super) hub: Arc<Hub>,
    pub(super) lua: Arc<Runtime>,
    pub(super) memory: Arc<InMemoryStore>,
    pub(super) porque: Option<Arc<TurnEngine>>,
    pub(super) jobs: Arc<JobHost>,
    pub(super) turn_runtime: Handle,
    pub(super) stop: Arc<AtomicBool>,
}

impl crate::mcp::SessionDesk for McpSessions {
    fn list_threads(&self) -> Result<serde_json::Value, String> {
        merged_threads(&self.roster, &self.hub.titles)
    }

    fn open_thread(&self, id: Option<String>) -> Result<serde_json::Value, String> {
        agents::wait_boot(&self.roster);
        let (name, mut value) = open_agent_thread(
            &self.roster,
            &self.turn_runtime,
            &self.hub.project,
            None,
            id.as_deref(),
            None,
        )?;
        let seq = self.hub.begin_open();
        crate::titles::apply(&self.hub.titles, &self.turn_runtime, &name, &mut value);
        let thread = value
            .get("id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .to_string();
        let folder = PathBuf::from(
            value
                .get("folder")
                .and_then(serde_json::Value::as_str)
                .unwrap_or(""),
        );
        self.hub.finish_open(seq, name, thread, folder);
        Ok(value)
    }

    fn prompt(&self, text: &str, fresh: bool, worktree: bool) -> Result<serde_json::Value, String> {
        run_mcp_prompt(self, text, fresh, worktree)
    }

    fn notify_review(&self, id: &str) {
        self.hub
            .send_event(ServerNotice::Review { id: id.to_string() });
    }

    fn ask_permission(&self, ask: PermissionAsk) -> Decision {
        if permission_exceeds_frame(&ask) {
            return Decision::Deny;
        }
        ask_user(&self.lua, &self.hub, ask)
    }
}

pub(super) fn run_mcp_prompt(
    desk: &McpSessions,
    text: &str,
    fresh: bool,
    worktree: bool,
) -> Result<serde_json::Value, String> {
    if desk.jobs.paused_all() {
        return Err("everything is paused".to_string());
    }
    if text.is_empty() || text.len() > 4_096 || text.contains('\0') {
        return Err("invalid prompt".to_string());
    }
    if !desk.hub.claim_turn() {
        return Err("a turn is already running".to_string());
    }
    let (sender, receiver) = mpsc::channel();
    desk.hub.arm_reply(sender);
    let session = match desk.hub.session_id() {
        Some(session) => session,
        None => match SessionId::new("mcp") {
            Ok(session) => session,
            Err(error) => {
                desk.hub.end_turn();
                desk.hub.drop_reply();
                return Err(error.to_string());
            }
        },
    };
    agents::wait_boot(&desk.roster);
    let mut review = None;
    let folder = if fresh && worktree {
        match crate::review::open(&desk.hub.project) {
            Ok(row) => {
                desk.hub
                    .send_event(ServerNotice::Review { id: row.id.clone() });
                let path = PathBuf::from(&row.path);
                review = serde_json::to_value(&row).ok();
                path
            }
            Err(error) => {
                desk.hub.end_turn();
                desk.hub.drop_reply();
                return Err(error);
            }
        }
    } else {
        desk.hub.project.clone()
    };
    let (agent_name, brain) = if fresh {
        match desk
            .turn_runtime
            .block_on(agents::start_fresh(&desk.roster, None, &folder))
        {
            Ok(pair) => pair,
            Err(error) => {
                desk.hub.end_turn();
                desk.hub.drop_reply();
                return Err(error);
            }
        }
    } else {
        let thread = desk.hub.open_thread();
        if thread.is_empty() {
            lock(&desk.roster).latest_brain(None)?
        } else {
            lock(&desk.roster).thread_brain(None, &thread)?
        }
    };
    desk.hub.launch_turn(TurnJob {
        id: desk.hub.next_turn_id(),
        session,
        text: text.to_string(),
        lua: Arc::clone(&desk.lua),
        brain,
        agent_name,
        memory: Arc::clone(&desk.memory),
        porque: desk.porque.clone(),
        turn_runtime: desk.turn_runtime.clone(),
        job_run: None,
        job_name: None,
        jobs: Arc::clone(&desk.jobs),
        fresh,
        roster: Arc::clone(&desk.roster),
        folder,
    });
    let deadline = Instant::now() + Duration::from_secs(600);
    loop {
        if desk.stop.load(Ordering::Relaxed) {
            desk.hub.drop_reply();
            return Err("the daemon is stopping".to_string());
        }
        if Instant::now() >= deadline {
            desk.hub.drop_reply();
            return Err("the turn timed out".to_string());
        }
        match receiver.recv_timeout(Duration::from_millis(200)) {
            Ok(Ok(reply)) => {
                let mut value = serde_json::json!({
                    "thread": reply.thread,
                    "text": reply.text,
                });
                if let Some(review) = review {
                    value["review"] = review;
                }
                return Ok(value);
            }
            Ok(Err(message)) => return Err(message),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err("the turn stopped".to_string());
            }
        }
    }
}
