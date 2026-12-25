//! Async `SessionDesk` implementation for MCP tools with per-turn `oneshot` replies.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mancer_acp::PermissionAsk;
use mancer_lua::{InMemoryStore, Runtime};
use mancer_protocol::{Decision, RequestSource, ServerNotice, TurnSource};
use porque::AppState;
use tokio::runtime::Handle;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::agents::{self, Roster};
use crate::jobs::JobHost;
use crate::mcp::{BoxDeskFuture, SessionDesk};

use super::approvals::{ApprovalSpec, DEFAULT_APPROVAL_TTL, permission_exceeds_frame};
use super::desk::{merged_threads_async, open_agent_thread_async, wait_boot_async};
use super::hub::{Hub, lock};
use super::turn::{TurnExec, TurnJob, open_job_thread_async, spawn_turn_task};

pub(super) struct McpSessions {
    pub(super) roster: Arc<Mutex<Roster>>,
    pub(super) hub: Arc<Hub>,
    pub(super) lua: Arc<Runtime>,
    pub(super) memory: Arc<InMemoryStore>,
    pub(super) porque: Option<Arc<AppState>>,
    pub(super) jobs: Arc<JobHost>,
    pub(super) turn_runtime: Handle,
    pub(super) cancel: CancellationToken,
}

impl SessionDesk for McpSessions {
    fn list_threads(&self) -> BoxDeskFuture<'_, Result<serde_json::Value, String>> {
        Box::pin(async move {
            let hub = &self.hub;
            merged_threads_async(&self.roster, &hub.titles, None, None, |source| {
                hub.is_source_busy(source)
            })
        })
    }

    fn read_thread(
        &self,
        thread_id: String,
        agent: Option<String>,
    ) -> BoxDeskFuture<'_, Result<serde_json::Value, String>> {
        Box::pin(async move {
            let mut value = {
                let roster = lock(&self.roster);
                roster.conversation(agent.as_deref(), &thread_id)?
            };
            let agent_name = value
                .get("agent")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            let id = value
                .get("thread_id")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            if let Some(title) = self.hub.titles.get(agent_name, id) {
                value["title"] = serde_json::json!(title);
            } else if let Some(preview) = value.get("title").and_then(serde_json::Value::as_str) {
                value["title"] = serde_json::json!(super::desk::shown_preview(preview));
            }
            Ok(value)
        })
    }

    fn open_thread(
        &self,
        id: Option<String>,
    ) -> BoxDeskFuture<'_, Result<serde_json::Value, String>> {
        Box::pin(async move {
            wait_boot_async(&self.roster).await;
            let (name, thread_id, folder_path, mut value) = open_agent_thread_async(
                &self.roster,
                &self.hub.project,
                None,
                id.as_deref(),
                None,
                None,
            )
            .await?;
            let seq = self.hub.begin_open();
            crate::titles::apply_async(&self.hub.titles, &name, &thread_id, &mut value).await;
            self.hub.finish_open(seq, name, thread_id, folder_path);
            Ok(value)
        })
    }

    fn prompt<'a>(
        &'a self,
        text: &'a str,
        fresh: bool,
        worktree: bool,
        thread_id: Option<&'a str>,
    ) -> BoxDeskFuture<'a, Result<serde_json::Value, String>> {
        Box::pin(async move { run_mcp_prompt(self, text, fresh, worktree, thread_id, None).await })
    }

    fn list_agents(&self) -> BoxDeskFuture<'_, Result<serde_json::Value, String>> {
        Box::pin(async move {
            let agents: Vec<serde_json::Value> = lock(&self.roster)
                .views()
                .into_iter()
                .map(|view| {
                    serde_json::json!({
                        "name": view.name,
                        "state": view.state,
                    })
                })
                .collect();
            Ok(serde_json::json!({ "agents": agents }))
        })
    }

    fn prompt_on<'a>(
        &'a self,
        text: &'a str,
        fresh: bool,
        worktree: bool,
        thread_id: Option<&'a str>,
        agent: Option<&'a str>,
    ) -> BoxDeskFuture<'a, Result<serde_json::Value, String>> {
        Box::pin(async move { run_mcp_prompt(self, text, fresh, worktree, thread_id, agent).await })
    }

    fn notify_review(&self, id: &str) {
        self.hub
            .send_event(ServerNotice::Review { id: id.to_string() });
    }

    fn ask_permission(&self, ask: PermissionAsk) -> BoxDeskFuture<'_, Decision> {
        Box::pin(async move {
            if permission_exceeds_frame(&ask) {
                return Decision::Deny;
            }
            // Lua already returned Ask. The desk setting still decides whether a card opens.
            if !self.hub.ask_mode().asks(ask.kind) {
                return Decision::Allow;
            }
            let spec = ApprovalSpec::from_acp(
                RequestSource::Mcp {
                    caller: "mcp".to_string(),
                },
                &self.hub.project,
                &ask,
            );
            let (timeout, unanswered) =
                match self
                    .lua
                    .permission_wait_for(crate::server::approvals::wait_scope(
                        &spec,
                        &self.hub.project,
                    )) {
                    Ok((wait, default_decision)) => (Some(wait), default_decision),
                    Err(_) => (Some(DEFAULT_APPROVAL_TTL), Decision::Deny),
                };
            self.hub
                .request_approval_async(spec, timeout, unanswered)
                .await
        })
    }
}

async fn run_mcp_prompt(
    desk: &McpSessions,
    text: &str,
    fresh: bool,
    worktree: bool,
    thread_id: Option<&str>,
    harness: Option<&str>,
) -> Result<serde_json::Value, String> {
    if desk.jobs.paused_all() {
        return Err("everything is paused".to_string());
    }
    if text.is_empty() || text.len() > 4_096 || text.contains('\0') {
        return Err("invalid prompt".to_string());
    }
    let targeted = thread_id.map(str::trim).filter(|id| !id.is_empty());
    if targeted.is_some() && worktree {
        return Err("worktree applies only to a new thread".to_string());
    }
    wait_boot_async(&desk.roster).await;

    let mut review = None;
    let base_folder = if fresh && worktree && targeted.is_none() {
        let project = desk.hub.project.clone();
        let prompt = text.to_string();
        let row = tokio::task::spawn_blocking(move || {
            crate::worktree::create_prompt(&project, &prompt, "", false, &[])
        })
        .await
        .map_err(|_| "the review call stopped".to_string())??;
        desk.hub
            .send_event(ServerNotice::Review { id: row.id.clone() });
        let path = PathBuf::from(&row.path);
        review = serde_json::to_value(&row).ok();
        path
    } else {
        desk.hub.project.clone()
    };

    let (agent_name, thread_id, brain, folder) = if let Some(id) = targeted {
        let (agent, brain, folder) = lock(&desk.roster).thread_by_id(id)?;
        (agent, id.to_string(), brain, folder)
    } else if fresh {
        let (agent, brain) = agents::start_fresh(&desk.roster, harness, &base_folder).await?;
        let thread = open_job_thread_async(&brain, &base_folder).await?;
        brain.set_thread_id(&thread);
        agents::store_thread(
            &desk.roster,
            agents::ThreadWrite {
                name: &agent,
                id: &thread,
                brain: Arc::clone(&brain),
                preview: "",
                updated_at: "",
                folder: &base_folder,
                lines: &[],
            },
        )?;
        if let Some(row) = review.as_ref().and_then(|value| value.get("id"))
            && let Some(id) = row.as_str()
        {
            crate::worktree::remember_thread(id, &agent, &thread);
        }
        (agent, thread, brain, base_folder)
    } else {
        let open_thread = desk.hub.open_thread();
        if open_thread.is_empty() {
            lock(&desk.roster).latest_brain(None)?
        } else {
            let open_agent = desk.hub.open_agent();
            let requested = (!open_agent.is_empty()).then_some(open_agent);
            let (agent, brain, folder) =
                lock(&desk.roster).thread_brain(requested.as_deref(), &open_thread)?;
            (agent, open_thread, brain, folder)
        }
    };

    let source = TurnSource::Agent {
        agent: agent_name.clone(),
        thread_id: thread_id.clone(),
    };
    let opened_agent = agent_name.clone();
    let cancel = desk
        .hub
        .try_begin_turn(source.clone(), None)
        .map_err(str::to_string)?;
    let (reply_tx, reply_rx) = oneshot::channel();

    spawn_turn_task(
        Arc::clone(&desk.hub),
        TurnJob {
            id: desk.hub.next_turn_id(),
            conn_id: None,
            source,
            text: text.to_string(),
            lua: Arc::clone(&desk.lua),
            memory: Arc::clone(&desk.memory),
            porque: desk.porque.clone(),
            turn_runtime: desk.turn_runtime.clone(),
            job_run: None,
            job_name: None,
            jobs: Arc::clone(&desk.jobs),
            live: true,
            reply_tx: Some(reply_tx),
            cancel,
            exec: TurnExec::Agent {
                roster: Arc::clone(&desk.roster),
                brain,
                agent_name,
                thread_id,
                folder,
            },
        },
    );

    tokio::select! {
        biased;
        () = desk.cancel.cancelled() => Err("the daemon is stopping".to_string()),
        timed = tokio::time::timeout(Duration::from_secs(600), reply_rx) => match timed {
            Ok(Ok(Ok(reply))) => {
                let mut value = serde_json::json!({
                    "agent": opened_agent,
                    "thread": reply.thread,
                    "text": reply.text,
                });
                if let Some(review) = review {
                    value["review"] = review;
                }
                Ok(value)
            }
            Ok(Ok(Err(message))) => Err(message),
            Ok(Err(_)) => Err("the turn stopped".to_string()),
            Err(_) => Err("the turn timed out".to_string()),
        },
    }
}
