//! Audited internal desk tools registered for the resident `Chief`.

use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use mancer_lua::{Outcome, Runtime};
use mancer_protocol::{
    BotConfig, BotId, BotVmMode, Decision, PlanStep, RequestSource, ServerNotice, ToolKind,
    TurnSource, valid_host_folder,
};
use serde_json::{Map, Value, json};
use superglue::tools::{
    OnToolError, Tool, ToolContextPolicy, ToolInvokeError, ToolRegistry, ToolRetryPolicy, ToolSpec,
};

use crate::bots::BotHost;
use crate::jobs::{AgentDraft, JobHost, JobOp};
use crate::mcp::SessionDesk;
use crate::review::{self, ReviewOp};
use crate::server::Hub;
use crate::server::approvals::{ApprovalSpec, evaluate_approval_async};
use crate::services::{self, ServiceHost, ServiceOp};

use super::ideas::{
    exec_ideas_expand, exec_ideas_followups, exec_ideas_outcome, exec_ideas_read, exec_ideas_start,
    exec_ideas_topics_list, exec_ideas_topics_save,
};
use super::research::{self, ResearchFeed, ResearchSession};

mod chief;
mod exec;
mod opt;

pub(super) use opt::{opt_bool, opt_str, req_str, require_chief_approval};

const BOT_ID_DESC: &str = "Bot identifier slug (1-32 lowercase chars of a-z, 0-9, and '-'; cannot be 'chief', 'owner', or 'mine').";

pub(super) const CHIEF_TOOL_NAMES: &[&str] = &[
    "bots_list",
    "bots_status",
    "bots_create",
    "bots_delegate",
    "bots_wake",
    "bots_pause",
    "agents_list",
    "sessions_list",
    "sessions_read",
    "sessions_delegate",
    "automations_list",
    "automations_save",
    "automations_pause",
    "automations_resume",
    "services_list",
    "services_start",
    "services_stop",
    "services_restart",
    "reviews_list",
    "reviews_diff",
    "plans_read",
    "plans_save",
    "research",
    "ideas_start",
    "ideas_read",
    "ideas_expand",
    "ideas_followups",
    "ideas_outcome",
    "ideas_topics_list",
    "ideas_topics_save",
];

#[derive(Clone)]
pub(super) struct ChiefToolContext {
    pub(super) thread_id: String,
    pub(super) folder: PathBuf,
    pub(super) hub: Arc<Hub>,
    pub(super) lua: Arc<Runtime>,
    pub(super) bots: Arc<BotHost>,
    pub(super) jobs: Arc<JobHost>,
    pub(super) services: Arc<ServiceHost>,
    pub(super) sessions: Arc<dyn SessionDesk>,
    pub(super) state: Arc<Mutex<super::PersistedChiefState>>,
    pub(super) state_path: PathBuf,
    pub(super) research: ResearchSession,
    pub(super) research_feed: Arc<ResearchFeed>,
    pub(super) porque: Option<Arc<porque::AppState>>,
}

pub(super) async fn register_chief_tools(
    registry: &ToolRegistry,
    allow: Option<&[String]>,
    ctx: ChiefToolContext,
) -> Result<(), String> {
    let policy = ToolRetryPolicy {
        on_error: OnToolError::Skip,
    };
    let reads = Arc::new(Mutex::new(ReadLoopGuard::default()));
    for kind in ChiefToolKind::ALL {
        if allow.is_some_and(|names| !names.iter().any(|name| name == kind.name())) {
            continue;
        }
        registry
            .register_with_policy(
                Arc::new(ChiefTool {
                    kind,
                    ctx: ctx.clone(),
                    reads: Arc::clone(&reads),
                }),
                policy.clone(),
            )
            .await
            .map_err(|err| err.to_string())?;
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChiefToolKind {
    BotsList,
    BotsStatus,
    BotsCreate,
    BotsDelegate,
    BotsWake,
    BotsPause,
    AgentsList,
    SessionsList,
    SessionsRead,
    SessionsDelegate,
    AutomationsList,
    AutomationsSave,
    AutomationsPause,
    AutomationsResume,
    ServicesList,
    ServicesStart,
    ServicesStop,
    ServicesRestart,
    ReviewsList,
    ReviewsDiff,
    PlansRead,
    PlansSave,
    Research,
    IdeasStart,
    IdeasRead,
    IdeasExpand,
    IdeasFollowups,
    IdeasOutcome,
    IdeasTopicsList,
    IdeasTopicsSave,
}

impl ChiefToolKind {
    const ALL: [Self; 30] = [
        Self::BotsList,
        Self::BotsStatus,
        Self::BotsCreate,
        Self::BotsDelegate,
        Self::BotsWake,
        Self::BotsPause,
        Self::AgentsList,
        Self::SessionsList,
        Self::SessionsRead,
        Self::SessionsDelegate,
        Self::AutomationsList,
        Self::AutomationsSave,
        Self::AutomationsPause,
        Self::AutomationsResume,
        Self::ServicesList,
        Self::ServicesStart,
        Self::ServicesStop,
        Self::ServicesRestart,
        Self::ReviewsList,
        Self::ReviewsDiff,
        Self::PlansRead,
        Self::PlansSave,
        Self::Research,
        Self::IdeasStart,
        Self::IdeasRead,
        Self::IdeasExpand,
        Self::IdeasFollowups,
        Self::IdeasOutcome,
        Self::IdeasTopicsList,
        Self::IdeasTopicsSave,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::BotsList => "bots_list",
            Self::BotsStatus => "bots_status",
            Self::BotsCreate => "bots_create",
            Self::BotsDelegate => "bots_delegate",
            Self::BotsWake => "bots_wake",
            Self::BotsPause => "bots_pause",
            Self::AgentsList => "agents_list",
            Self::SessionsList => "sessions_list",
            Self::SessionsRead => "sessions_read",
            Self::SessionsDelegate => "sessions_delegate",
            Self::AutomationsList => "automations_list",
            Self::AutomationsSave => "automations_save",
            Self::AutomationsPause => "automations_pause",
            Self::AutomationsResume => "automations_resume",
            Self::ServicesList => "services_list",
            Self::ServicesStart => "services_start",
            Self::ServicesStop => "services_stop",
            Self::ServicesRestart => "services_restart",
            Self::ReviewsList => "reviews_list",
            Self::ReviewsDiff => "reviews_diff",
            Self::PlansRead => "plans_read",
            Self::PlansSave => "plans_save",
            Self::Research => "research",
            Self::IdeasStart => "ideas_start",
            Self::IdeasRead => "ideas_read",
            Self::IdeasExpand => "ideas_expand",
            Self::IdeasFollowups => "ideas_followups",
            Self::IdeasOutcome => "ideas_outcome",
            Self::IdeasTopicsList => "ideas_topics_list",
            Self::IdeasTopicsSave => "ideas_topics_save",
        }
    }

    const fn is_read_only(self) -> bool {
        matches!(
            self,
            Self::BotsList
                | Self::BotsStatus
                | Self::AgentsList
                | Self::SessionsList
                | Self::SessionsRead
                | Self::AutomationsList
                | Self::ServicesList
                | Self::ReviewsList
                | Self::ReviewsDiff
                | Self::PlansRead
                | Self::IdeasRead
                | Self::IdeasTopicsList
        )
    }
}

const MAX_TRACKED_READS: usize = 64;

struct ReadSnapshot {
    kind: ChiefToolKind,
    args: Value,
    result: Value,
}

#[derive(Clone, PartialEq, Eq)]
struct DelegateKey {
    prompt: String,
    agent: Option<String>,
    thread_id: Option<String>,
    worktree: bool,
}

struct CompletedDelegation {
    key: DelegateKey,
    result: Value,
}

const MAX_TRACKED_DELEGATIONS: usize = 32;

/// Per-turn guard that stops unchanged repeated read calls by closing tools
/// for the next model round (`superglue::chat::tool_loop::tool_round_closes`).
///
/// Completed `sessions_delegate` calls stay for the whole turn. A later read
/// can still see a thread the first delegation created.
#[derive(Default)]
struct ReadLoopGuard {
    snapshots: Vec<ReadSnapshot>,
    delegations: Vec<CompletedDelegation>,
}

impl ReadLoopGuard {
    fn clear(&mut self) {
        self.snapshots.clear();
    }

    fn cached_delegation(&self, key: &DelegateKey) -> Option<Value> {
        self.delegations
            .iter()
            .find(|row| row.key == *key)
            .map(|row| row.result.clone())
    }

    fn remember_delegation(&mut self, key: DelegateKey, result: Value) {
        if let Some(existing) = self.delegations.iter_mut().find(|row| row.key == key) {
            existing.result = result;
            return;
        }
        if self.delegations.len() >= MAX_TRACKED_DELEGATIONS {
            self.delegations.remove(0);
        }
        self.delegations.push(CompletedDelegation { key, result });
    }

    /// Returns `true` when the exact `(kind, args)` call already returned the
    /// same result in this turn with no intervening mutating tool call.
    fn note_read(&mut self, kind: ChiefToolKind, args: &Value, result: &Value) -> bool {
        if let Some(existing) = self
            .snapshots
            .iter_mut()
            .find(|snap| snap.kind == kind && snap.args == *args)
        {
            if existing.result == *result {
                return true;
            }
            existing.result = result.clone();
            return false;
        }
        if self.snapshots.len() >= MAX_TRACKED_READS {
            self.snapshots.remove(0);
        }
        self.snapshots.push(ReadSnapshot {
            kind,
            args: args.clone(),
            result: result.clone(),
        });
        false
    }
}

fn repeated_read_response(tool: &str, result: Value) -> Value {
    json!({
        "repeated": true,
        "close_tools": true,
        "tool": tool,
        "result": result,
        "message": "This read tool already returned this exact result in this turn. Answer using the result above without calling tools again.",
    })
}

fn repeated_delegate_response(result: Value) -> Value {
    json!({
        "repeated": true,
        "close_tools": true,
        "tool": "sessions_delegate",
        "result": result,
        "message": "This delegation already ran in this turn. Answer using the result above without calling tools again.",
    })
}

struct ChiefTool {
    kind: ChiefToolKind,
    ctx: ChiefToolContext,
    reads: Arc<Mutex<ReadLoopGuard>>,
}

fn prop_str(description: &str) -> Value {
    json!({ "type": "string", "description": description })
}

fn prop_str_enum(values: &[&str], description: &str) -> Value {
    json!({ "type": "string", "enum": values, "description": description })
}

fn prop_bool(description: &str) -> Value {
    json!({ "type": "boolean", "description": description })
}

fn tool_schema(properties: Vec<(&str, Value)>, required: &[&str]) -> Value {
    let mut map = Map::new();
    for (name, schema) in properties {
        map.insert(name.to_owned(), schema);
    }
    json!({
        "type": "object",
        "properties": Value::Object(map),
        "required": required,
        "additionalProperties": false
    })
}

#[cfg(test)]
mod tests;
