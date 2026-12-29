//! Durable approval queue and Lua permission gating.
//!
//! Pending approvals live in `Hub` keyed by `RequestId` and survive client
//! disconnects. A timed approval ends at `expires_unix`. An unbounded approval
//! stays until the user answers or the waiter is dropped. Both broadcast
//! `ApprovalResolved`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use mancer_acp::PermissionAsk;
use mancer_lua::{
    DecideQuery, EventPayload, Outcome, PermissionSource, Reload, Runtime, WaitScope,
};
use mancer_protocol::{
    ApprovalList, CODE_NO_PERMISSION, Decision, MAX_FRAME_BYTES, PermissionRequest, RequestId,
    RequestSource, ServerNotice, SessionId, ToolKind, cap,
};
use tokio::runtime::{Handle, RuntimeFlavor};
use tokio::sync::oneshot;

use super::hub::{ConnId, Hub, lock, shown_paths};

mod approval_request;

/// Default TTL (`15 minutes`) when no shorter wait is configured.
pub(crate) const DEFAULT_APPROVAL_TTL: Duration = Duration::from_secs(900);

pub(crate) struct PendingApproval {
    pub(crate) request: PermissionRequest,
    pub(crate) tx: oneshot::Sender<Decision>,
    pub(crate) forbid_allow_always: bool,
}

struct OpenedApproval {
    seq: u64,
    request_id: RequestId,
    rx: oneshot::Receiver<Decision>,
}

/// Removes the card when an unbounded wait is dropped before the user answers.
struct ClearOnDrop {
    hub: Arc<Hub>,
    seq: u64,
    live: bool,
}

impl Drop for ClearOnDrop {
    fn drop(&mut self) {
        if !self.live {
            return;
        }
        let Some(entry) = lock(&self.hub.approvals).remove(&self.seq) else {
            return;
        };
        let _ = entry.tx.send(Decision::Deny);
        self.hub.note_signal(crate::porque::approval_signal(
            &entry.request,
            Decision::Deny,
        ));
        self.hub.send_event(ServerNotice::ApprovalResolved {
            request_id: entry.request.id.clone(),
            decision: Decision::Deny,
        });
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ApprovalSpec {
    pub(crate) source: RequestSource,
    pub(crate) kind: ToolKind,
    pub(crate) title: String,
    pub(crate) command: Option<String>,
    pub(crate) path: Option<String>,
    pub(crate) project: Option<String>,
    pub(crate) resource: Option<String>,
    pub(crate) input: String,
    pub(crate) requires_human: bool,
}

impl ApprovalSpec {
    pub(crate) fn from_acp(source: RequestSource, folder: &Path, ask: &PermissionAsk) -> Self {
        Self {
            source,
            kind: ask.kind,
            title: ask.title.clone(),
            command: ask.command.clone(),
            path: shown_paths(&ask.paths),
            project: Some(folder.display().to_string()),
            resource: None,
            input: ask.input.clone(),
            requires_human: false,
        }
    }

    pub(crate) fn forbids_allow_always(&self) -> bool {
        if self.requires_human {
            return true;
        }
        let resource = self.resource.as_deref().unwrap_or("");
        coven::is_allow_always_forbidden(&self.title, resource)
    }
}

pub(crate) fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Runs an async future from a synchronous context without panicking whether called
/// inside a multi-threaded Tokio worker (`block_in_place`) or an external OS thread.
pub(crate) fn block_on_safe<F: Future>(handle: &Handle, fut: F) -> F::Output {
    if let Ok(current) = Handle::try_current()
        && current.runtime_flavor() == RuntimeFlavor::MultiThread
    {
        tokio::task::block_in_place(|| current.block_on(fut))
    } else {
        handle.block_on(fut)
    }
}

pub(crate) fn spec_exceeds_frame(spec: &ApprovalSpec) -> bool {
    spec.title.len() > MAX_FRAME_BYTES / 2
        || spec
            .command
            .as_ref()
            .is_some_and(|cmd| cmd.len() > MAX_FRAME_BYTES / 2)
        || spec
            .path
            .as_ref()
            .is_some_and(|path| path.len() > MAX_FRAME_BYTES / 2)
        || spec.input.len() > MAX_FRAME_BYTES / 2
}

pub(crate) fn permission_exceeds_frame(ask: &PermissionAsk) -> bool {
    ask.title.len() > MAX_FRAME_BYTES / 2
        || ask
            .command
            .as_ref()
            .is_some_and(|command| command.len() > MAX_FRAME_BYTES / 2)
        || ask
            .paths
            .iter()
            .any(|path| path.len() > MAX_FRAME_BYTES / 2)
        || ask.input.len() > MAX_FRAME_BYTES / 2
}

/// Harn names its approval `Approve tool call: mancer_services`.
/// An older binary still sends `mcp__mancer__services`.
pub(crate) fn desk_owns_mcp(title: &str) -> bool {
    let name = title.strip_prefix("Approve tool call: ").unwrap_or(title);
    let name = name.split(':').next().unwrap_or(name).trim();
    name.starts_with("mancer_") || name.starts_with("mcp__mancer__")
}

pub(crate) fn scoped_query(spec: &ApprovalSpec, folder: &Path, paths: Vec<PathBuf>) -> DecideQuery {
    let (source, agent, bot_id) = scope_parts(&spec.source);
    DecideQuery {
        kind: spec.kind,
        command: spec.command.clone(),
        paths,
        project: folder.to_path_buf(),
        agent,
        bot_id,
        source,
        tool: Some(tool_label(&spec.title)),
    }
}

pub(crate) fn wait_scope(spec: &ApprovalSpec, folder: &Path) -> WaitScope {
    let (source, agent, bot_id) = scope_parts(&spec.source);
    WaitScope {
        agent,
        bot_id,
        source,
        project: folder.to_path_buf(),
    }
}

fn scope_parts(source: &RequestSource) -> (PermissionSource, Option<String>, Option<String>) {
    match source {
        RequestSource::Agent { agent, thread_id } => {
            let kind = if thread_id.starts_with("job-") {
                PermissionSource::Schedule
            } else {
                PermissionSource::Manual
            };
            (kind, Some(agent.clone()), None)
        }
        RequestSource::Bot { bot_id, thread_id } => {
            let kind = if thread_id.starts_with("job-") {
                PermissionSource::Schedule
            } else {
                PermissionSource::Bot
            };
            (kind, None, Some(bot_id.as_str().to_string()))
        }
        RequestSource::Chief { thread_id } => {
            let kind = if thread_id.starts_with("job-") {
                PermissionSource::Schedule
            } else {
                PermissionSource::Chief
            };
            (kind, None, None)
        }
        RequestSource::Mcp { .. } => (PermissionSource::Mcp, None, None),
    }
}

fn tool_label(title: &str) -> String {
    let name = title.strip_prefix("Approve tool call: ").unwrap_or(title);
    name.split(':').next().unwrap_or(name).trim().to_string()
}

fn event_payload(source: &RequestSource, title: &str) -> EventPayload {
    let (kind, agent, bot_id) = scope_parts(source);
    EventPayload {
        source: kind.as_str().to_string(),
        agent: agent.unwrap_or_default(),
        bot_id: bot_id.unwrap_or_default(),
        error: title.chars().take(500).collect(),
        ..EventPayload::default()
    }
}

enum ApprovalWait {
    Timed,
    Unbounded,
}

/// Evaluates Lua permissions and, on `Outcome::Ask` (or whenever `requires_human` is true),
/// enqueues a durable approval on `Hub`.
///
/// Security invariant: `requires_human` (`credential://` or `request_human_takeover`) is NEVER
/// bypassed by `Outcome::Allow` (`Preset::Trusting`). Only `Outcome::Deny` rejects early.
///
/// `timeout: None` on the timed path stays [`DEFAULT_APPROVAL_TTL`].
pub(crate) async fn evaluate_approval_async(
    lua: &Runtime,
    hub: &Arc<Hub>,
    folder: &Path,
    spec: ApprovalSpec,
) -> Decision {
    evaluate_approval(lua, hub, folder, spec, ApprovalWait::Timed).await
}

async fn evaluate_approval(
    lua: &Runtime,
    hub: &Arc<Hub>,
    folder: &Path,
    spec: ApprovalSpec,
    wait: ApprovalWait,
) -> Decision {
    match lua.reload_if_changed() {
        Ok(Reload::Failed(message)) => {
            hub.send_event(ServerNotice::Error {
                source: spec.source.as_turn_source(),
                message: cap(&message),
            });
            hub.send_event(crate::server::lua_config_event(vec![message]));
        }
        Ok(Reload::Applied) => {
            if let Ok(issues) = lua.config_issues() {
                hub.send_event(crate::server::lua_config_event(issues));
            }
        }
        Ok(Reload::Same) | Err(_) => {}
    }
    if spec_exceeds_frame(&spec) {
        return Decision::Deny;
    }
    if !spec.requires_human && desk_owns_mcp(&spec.title) {
        return Decision::Allow;
    }

    let paths: Vec<PathBuf> = spec
        .path
        .as_deref()
        .map(|joined| joined.lines().map(PathBuf::from).collect())
        .unwrap_or_default();
    let query = scoped_query(&spec, folder, paths);
    let outcome = lua.decide_query(query);
    match outcome {
        Ok(Outcome::Deny) => Decision::Deny,
        Ok(Outcome::Allow) if !spec.forbids_allow_always() => Decision::Allow,
        Ok(Outcome::Allow | Outcome::Ask) => {
            if !spec.requires_human && !hub.ask_mode().asks(spec.kind) {
                return Decision::Allow;
            }
            match wait {
                ApprovalWait::Timed => {
                    let (timeout, unanswered) =
                        match lua.permission_wait_for(wait_scope(&spec, folder)) {
                            Ok((lua_wait, default_decision)) => (Some(lua_wait), default_decision),
                            Err(_) => (Some(DEFAULT_APPROVAL_TTL), Decision::Deny),
                        };
                    hub.request_approval_async(spec, timeout, unanswered).await
                }
                ApprovalWait::Unbounded => hub.request_approval_unbounded(spec).await,
            }
        }
        Err(error) => {
            hub.send_event(ServerNotice::Error {
                source: spec.source.as_turn_source(),
                message: cap(&error.to_string()),
            });
            Decision::Deny
        }
    }
}

pub(crate) fn decide_permission(
    lua: &Runtime,
    hub: &Arc<Hub>,
    handle: &Handle,
    source: RequestSource,
    folder: &Path,
    ask: PermissionAsk,
) -> Decision {
    if permission_exceeds_frame(&ask) {
        return Decision::Deny;
    }
    let spec = ApprovalSpec::from_acp(source, folder, &ask);
    block_on_safe(
        handle,
        evaluate_approval(lua, hub, folder, spec, ApprovalWait::Unbounded),
    )
}

#[cfg(test)]
pub(crate) fn wait_for_decision(
    rx: &std::sync::mpsc::Receiver<Decision>,
    timeout: Duration,
    unanswered: Decision,
) -> Decision {
    rx.recv_timeout(timeout).unwrap_or(unanswered)
}

#[cfg(test)]
mod scope_tests;
