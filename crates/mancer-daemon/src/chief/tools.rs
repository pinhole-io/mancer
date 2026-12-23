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
    exec_ideas_outcome, exec_ideas_read, exec_ideas_start, exec_ideas_topics_list,
    exec_ideas_topics_save,
};
use super::research::{self, ResearchFeed, ResearchSession};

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
    IdeasOutcome,
    IdeasTopicsList,
    IdeasTopicsSave,
}

impl ChiefToolKind {
    const ALL: [Self; 28] = [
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

impl Tool for ChiefTool {
    fn spec(&self) -> ToolSpec {
        match self.kind {
            ChiefToolKind::BotsList => ToolSpec::new("bots_list", tool_schema(vec![], &[]))
                .with_description("List all configured Coven microVM bots and their current presence."),
            ChiefToolKind::BotsStatus => ToolSpec::new(
                "bots_status",
                tool_schema(vec![("bot_id", prop_str(BOT_ID_DESC))], &["bot_id"]),
            )
            .with_description("Fetch status and configuration summary for one Coven bot."),
            ChiefToolKind::BotsCreate => ToolSpec::new(
                "bots_create",
                tool_schema(
                    vec![
                        ("bot_id", prop_str(BOT_ID_DESC)),
                        ("name", prop_str("Human-readable display name for the bot (e.g. 'Hello World').")),
                        (
                            "vm_mode",
                            prop_str_enum(
                                &["coding", "browser", "hybrid"],
                                "MicroVM capability mode: 'coding' (default), 'browser', or 'hybrid'.",
                            ),
                        ),
                        ("role_prompt", prop_str("Optional system role instructions for the bot.")),
                        ("project", prop_str("Optional host project directory path mounted for the bot.")),
                    ],
                    &["bot_id", "name"],
                ),
            )
            .with_description("Create a new Coven microVM bot (requires both bot_id slug and display name)."),
            ChiefToolKind::BotsDelegate => ToolSpec::new(
                "bots_delegate",
                tool_schema(
                    vec![
                        ("bot_id", prop_str(BOT_ID_DESC)),
                        ("prompt", prop_str("The user's request, written as the user, plus the context they gave you. The bot sees only this text.")),
                    ],
                    &["bot_id", "prompt"],
                ),
            )
            .with_description(
                "Wake a Coven bot and send the user's request. Write the prompt as the user and include the context they gave you.",
            ),
            ChiefToolKind::BotsWake => ToolSpec::new(
                "bots_wake",
                tool_schema(
                    vec![
                        ("bot_id", prop_str(BOT_ID_DESC)),
                        ("prompt", prop_str("Optional wake prompt; uses the bot's role prompt when omitted.")),
                    ],
                    &["bot_id"],
                ),
            )
            .with_description("Wake an idle or sleeping Coven bot."),
            ChiefToolKind::BotsPause => ToolSpec::new(
                "bots_pause",
                tool_schema(vec![("bot_id", prop_str(BOT_ID_DESC))], &["bot_id"]),
            )
            .with_description("Pause an active Coven bot and cancel any pending wake."),
            ChiefToolKind::AgentsList => ToolSpec::new("agents_list", tool_schema(vec![], &[]))
                .with_description(
                    "List configured harnesses and whether each one is running. Pass a running name as agent to sessions_delegate when you open a new thread.",
                ),
            ChiefToolKind::SessionsList => ToolSpec::new("sessions_list", tool_schema(vec![], &[]))
                .with_description(
                    "List existing agent threads. An empty list means there are no threads. The list has titles only. Do not call this again for the same question.",
                ),
            ChiefToolKind::SessionsRead => ToolSpec::new(
                "sessions_read",
                tool_schema(
                    vec![
                        (
                            "thread_id",
                            prop_str("Agent thread id from sessions_list."),
                        ),
                        (
                            "agent",
                            prop_str(
                                "Agent name from sessions_list. Pass it when more than one agent uses the same thread id.",
                            ),
                        ),
                    ],
                    &["thread_id"],
                ),
            )
            .with_description(
                "Read the saved conversation of one agent thread. sessions_list does not include the conversation. Call this once for each thread.",
            ),
            ChiefToolKind::SessionsDelegate => ToolSpec::new(
                "sessions_delegate",
                tool_schema(
                    vec![
                        ("prompt", prop_str("The user's request, written as the user, plus the context they gave you. The thread sees only this text.")),
                        (
                            "agent",
                            prop_str(
                                "Harness name from agents_list. Applies when thread_id is omitted. Omit it to use the first running harness.",
                            ),
                        ),
                        (
                            "thread_id",
                            prop_str(
                                "Existing agent thread id from sessions_list. Omit this to open a new thread.",
                            ),
                        ),
                        ("worktree", prop_bool("When true, run the delegated task inside an isolated git review worktree. Applies only when thread_id is omitted.")),
                    ],
                    &["prompt"],
                ),
            )
            .with_description(
                "Open or continue a thread on one configured harness. Write the prompt as the user and include the context they gave you. Omit thread_id to open a new thread and pass agent from agents_list. Omit agent to use the first running harness. Pass thread_id to continue that thread. Call this once for each delegation.",
            ),
            ChiefToolKind::AutomationsList => {
                ToolSpec::new("automations_list", tool_schema(vec![], &[]))
                    .with_description("List all scheduled automations and their recent run status.")
            }
            ChiefToolKind::AutomationsSave => ToolSpec::new(
                "automations_save",
                tool_schema(
                    vec![
                        ("name", prop_str("Unique name for the scheduled automation.")),
                        ("when", prop_str("Schedule expression or timestamp (e.g. cron or RFC3339).")),
                        ("prompt", prop_str("Prompt executed whenever the automation triggers.")),
                        ("kind", prop_str("Optional job kind (defaults to 'schedule').")),
                        ("project", prop_str("Optional host project directory path (defaults to the active folder).")),
                        ("target", prop_str("Optional target agent or bot name (defaults to 'mine').")),
                        ("reason", prop_str("Optional audit reason (defaults to 'chief').")),
                        ("worktree", prop_bool("When true, run the scheduled prompt in an isolated git review worktree.")),
                    ],
                    &["name", "when", "prompt"],
                ),
            )
            .with_description("Create or update a scheduled automation."),
            ChiefToolKind::AutomationsPause => {
                ToolSpec::new("automations_pause", tool_schema(vec![], &[]))
                    .with_description("Pause all scheduled automations.")
            }
            ChiefToolKind::AutomationsResume => {
                ToolSpec::new("automations_resume", tool_schema(vec![], &[]))
                    .with_description("Resume all paused scheduled automations.")
            }
            ChiefToolKind::ServicesList => ToolSpec::new("services_list", tool_schema(vec![], &[]))
                .with_description("List supervised background services and their runtime status."),
            ChiefToolKind::ServicesStart => ToolSpec::new(
                "services_start",
                tool_schema(
                    vec![
                        ("name", prop_str("Display name for the background service.")),
                        ("run", prop_str("Shell command to execute for the service.")),
                        ("project", prop_str("Optional working directory path (defaults to the active folder).")),
                    ],
                    &["name", "run"],
                ),
            )
            .with_description("Start a supervised background service."),
            ChiefToolKind::ServicesStop => ToolSpec::new(
                "services_stop",
                tool_schema(
                    vec![("id", prop_str("Identifier of the running service to stop."))],
                    &["id"],
                ),
            )
            .with_description("Stop a supervised background service by ID."),
            ChiefToolKind::ServicesRestart => ToolSpec::new(
                "services_restart",
                tool_schema(
                    vec![("id", prop_str("Identifier of the service to restart."))],
                    &["id"],
                ),
            )
            .with_description("Restart a supervised background service by ID."),
            ChiefToolKind::ReviewsList => ToolSpec::new(
                "reviews_list",
                tool_schema(
                    vec![("folder", prop_str("Optional git repository root path (defaults to the active folder)."))],
                    &[],
                ),
            )
            .with_description("List open git review worktrees."),
            ChiefToolKind::ReviewsDiff => ToolSpec::new(
                "reviews_diff",
                tool_schema(
                    vec![
                        ("id", prop_str("Identifier of the review worktree to inspect.")),
                        ("folder", prop_str("Optional git repository root path (defaults to the active folder).")),
                    ],
                    &["id"],
                ),
            )
            .with_description("Read the git diff for an open review worktree."),
            ChiefToolKind::PlansRead => ToolSpec::new("plans_read", tool_schema(vec![], &[]))
                .with_description("Read the plan saved on this chief thread."),
            ChiefToolKind::PlansSave => ToolSpec::new(
                "plans_save",
                tool_schema(
                    vec![
                        ("title", prop_str("Short plan title.")),
                        (
                            "body",
                            prop_str("Markdown plan. The thread shows this document."),
                        ),
                        (
                            "steps",
                            json!({
                                "type": "array",
                                "description": "Checklist for the plan. Each item has content, and may set priority to high, medium, or low, and status to pending, in_progress, or completed.",
                                "items": {
                                    "type": "object",
                                    "additionalProperties": false,
                                    "properties": {
                                        "content": { "type": "string" },
                                        "priority": { "type": "string", "enum": ["high", "medium", "low"] },
                                        "status": { "type": "string", "enum": ["pending", "in_progress", "completed"] }
                                    },
                                    "required": ["content"]
                                }
                            }),
                        ),
                    ],
                    &["body"],
                ),
            )
            .with_description(
                "Replace the plan on this chief thread. Pass a markdown body and the steps. The thread shows this plan.",
            ),
            ChiefToolKind::Research => ToolSpec::new(
                "research",
                tool_schema(
                    vec![
                        (
                            "query",
                            prop_str(
                                "The user's question plus the context they gave you. Charlotte returns a cited report.",
                            ),
                        ),
                        (
                            "level",
                            prop_str_enum(
                                &["brief", "standard", "deep", "max"],
                                "How far search and read may go. brief is a short check. standard is the default. deep reads more sources. max does not cap turns or the report. Omit this for standard.",
                            ),
                        ),
                    ],
                    &["query"],
                ),
            )
            .with_description(
                "Research a current public-web question. Pass the user's question and the context they gave you. Set level to brief, standard, deep, or max.",
            ),
            ChiefToolKind::IdeasStart => ToolSpec::new(
                "ideas_start",
                tool_schema(
                    vec![
                        (
                            "topic",
                            prop_str(
                                "Topic or problem statement to generate novel ideas for. Omit when background=true to select a saved or proposed topic.",
                            ),
                        ),
                        (
                            "background",
                            json!({
                                "type": "boolean",
                                "description": "When true and topic is omitted, pick the longest-waiting saved topic or propose one from recent and contested memories."
                            }),
                        ),
                    ],
                    &[],
                ),
            )
            .with_description(
                "Start a deep background ideas generation run and return its run_id immediately.",
            ),
            ChiefToolKind::IdeasRead => ToolSpec::new(
                "ideas_read",
                tool_schema(
                    vec![
                        (
                            "run_id",
                            prop_str("UUID of an ideas run to inspect. Omit to list recent runs."),
                        ),
                        (
                            "limit",
                            json!({
                                "type": "integer",
                                "minimum": 1,
                                "maximum": 50,
                                "description": "Maximum number of runs to return when run_id is omitted (default 10)."
                            }),
                        ),
                    ],
                    &[],
                ),
            )
            .with_description(
                "Read progress and selected ideas for one ideas run, or list recent ideas runs.",
            ),
            ChiefToolKind::IdeasOutcome => ToolSpec::new(
                "ideas_outcome",
                tool_schema(
                    vec![
                        ("idea_id", prop_str("UUID of the generated idea to update.")),
                        (
                            "outcome",
                            prop_str_enum(
                                &["confirmed", "dismissed", "tested_ok", "tested_failed"],
                                "User feedback or confirmation status for the idea.",
                            ),
                        ),
                        ("note", prop_str("Optional note explaining the outcome.")),
                    ],
                    &["idea_id", "outcome"],
                ),
            )
            .with_description("Record user outcome or confirmation for a generated idea."),
            ChiefToolKind::IdeasTopicsList => {
                ToolSpec::new("ideas_topics_list", tool_schema(vec![], &[]))
                    .with_description("List saved idea topics stored as Porque goals, oldest first.")
            }
            ChiefToolKind::IdeasTopicsSave => ToolSpec::new(
                "ideas_topics_save",
                tool_schema(
                    vec![
                        ("topic", prop_str("Idea topic statement to save or archive.")),
                        (
                            "active",
                            json!({
                                "type": "boolean",
                                "description": "True (default) to save or keep active; false to archive the saved topic."
                            }),
                        ),
                    ],
                    &["topic"],
                ),
            )
            .with_description("Save or archive an idea topic as a Porque goal."),
        }
    }

    fn context_policy(&self) -> ToolContextPolicy {
        ToolContextPolicy::Inline
    }

    fn call<'life0, 'async_trait>(
        &'life0 self,
        arguments: Value,
    ) -> Pin<Box<dyn Future<Output = Result<Value, ToolInvokeError>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            if self.kind == ChiefToolKind::SessionsDelegate
                && let Ok(key) = delegate_key(&arguments)
                && let Some(result) = self
                    .reads
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner())
                    .cached_delegation(&key)
            {
                return Ok(repeated_delegate_response(result));
            }
            let outcome = match self.kind {
                ChiefToolKind::BotsList => exec_bots_list(&self.ctx).await,
                ChiefToolKind::BotsStatus => exec_bots_status(&self.ctx, &arguments).await,
                ChiefToolKind::BotsCreate => exec_bots_create(&self.ctx, &arguments).await,
                ChiefToolKind::BotsDelegate => exec_bots_delegate(&self.ctx, &arguments).await,
                ChiefToolKind::BotsWake => exec_bots_wake(&self.ctx, &arguments).await,
                ChiefToolKind::BotsPause => exec_bots_pause(&self.ctx, &arguments).await,
                ChiefToolKind::AgentsList => self.ctx.sessions.list_agents().await,
                ChiefToolKind::SessionsList => self.ctx.sessions.list_threads().await,
                ChiefToolKind::SessionsRead => exec_sessions_read(&self.ctx, &arguments).await,
                ChiefToolKind::SessionsDelegate => {
                    exec_sessions_delegate(&self.ctx, &arguments).await
                }
                ChiefToolKind::AutomationsList => self.ctx.jobs.run(&self.ctx.lua, JobOp::List),
                ChiefToolKind::AutomationsSave => {
                    exec_automations_save(&self.ctx, &arguments).await
                }
                ChiefToolKind::AutomationsPause => {
                    exec_automations_pause(&self.ctx, &arguments).await
                }
                ChiefToolKind::AutomationsResume => {
                    exec_automations_resume(&self.ctx, &arguments).await
                }
                ChiefToolKind::ServicesList => {
                    services::run(&self.ctx.services, &self.ctx.lua, ServiceOp::List)
                }
                ChiefToolKind::ServicesStart => exec_services_start(&self.ctx, &arguments).await,
                ChiefToolKind::ServicesStop => exec_services_stop(&self.ctx, &arguments).await,
                ChiefToolKind::ServicesRestart => {
                    exec_services_restart(&self.ctx, &arguments).await
                }
                ChiefToolKind::ReviewsList => exec_reviews_list(&self.ctx, &arguments),
                ChiefToolKind::ReviewsDiff => exec_reviews_diff(&self.ctx, &arguments),
                ChiefToolKind::PlansRead => exec_plans_read(&self.ctx),
                ChiefToolKind::PlansSave => exec_plans_save(&self.ctx, &arguments),
                ChiefToolKind::Research => research::exec_research(&self.ctx, &arguments).await,
                ChiefToolKind::IdeasStart => exec_ideas_start(&self.ctx, &arguments).await,
                ChiefToolKind::IdeasRead => exec_ideas_read(&self.ctx, &arguments).await,
                ChiefToolKind::IdeasOutcome => exec_ideas_outcome(&self.ctx, &arguments).await,
                ChiefToolKind::IdeasTopicsList => exec_ideas_topics_list(&self.ctx).await,
                ChiefToolKind::IdeasTopicsSave => {
                    exec_ideas_topics_save(&self.ctx, &arguments).await
                }
            };
            let value = outcome.map_err(|msg| {
                ToolInvokeError::handler(msg, Some("chief_tool_error".to_owned()))
            })?;
            let mut guard = self.reads.lock().unwrap_or_else(|p| p.into_inner());
            if self.kind == ChiefToolKind::SessionsDelegate
                && let Ok(key) = delegate_key(&arguments)
            {
                guard.remember_delegation(key, value.clone());
            }
            if !self.kind.is_read_only() {
                guard.clear();
                return Ok(value);
            }
            if guard.note_read(self.kind, &arguments, &value) {
                return Ok(repeated_read_response(self.kind.name(), value));
            }
            Ok(value)
        })
    }
}

pub(super) async fn require_chief_approval(
    ctx: &ChiefToolContext,
    action: &str,
    title: &str,
    folder: &Path,
    input: &Value,
) -> Result<(), String> {
    let spec = ApprovalSpec {
        source: RequestSource::Chief {
            thread_id: ctx.thread_id.clone(),
        },
        kind: ToolKind::Execute,
        title: title.to_string(),
        command: Some(action.to_string()),
        path: None,
        project: Some(folder.display().to_string()),
        resource: None,
        input: serde_json::to_string(input).unwrap_or_default(),
        requires_human: false,
    };
    match evaluate_approval_async(&ctx.lua, &ctx.hub, folder, spec).await {
        Decision::Allow | Decision::AllowAlways => Ok(()),
        Decision::Deny => Err("permission required".to_string()),
    }
}

fn shell_not_denied(lua: &Runtime, project: &Path, run: &str) -> Result<(), String> {
    let _ = lua.reload_if_changed();
    match lua
        .decide_query(mancer_lua::DecideQuery {
            kind: ToolKind::Execute,
            command: Some(run.to_string()),
            paths: Vec::new(),
            project: project.to_path_buf(),
            agent: None,
            bot_id: None,
            source: mancer_lua::PermissionSource::Chief,
            tool: None,
        })
        .map_err(|err| err.to_string())?
    {
        Outcome::Deny => Err("permission required".to_string()),
        Outcome::Allow | Outcome::Ask => Ok(()),
    }
}

fn parse_bot_id(args: &Value) -> Result<BotId, String> {
    let raw = req_str(
        args,
        "bot_id",
        "lowercase slug of 1-32 chars [a-z0-9-], excluding chief/owner/mine",
    )?;
    BotId::new(raw).map_err(|err| {
        format!(
            "invalid `bot_id`: {err} (expected 1-32 chars of lowercase a-z, 0-9, and '-', excluding chief/owner/mine)"
        )
    })
}

async fn exec_bots_list(ctx: &ChiefToolContext) -> Result<Value, String> {
    let list = ctx.bots.list_bots().await?;
    serde_json::to_value(list).map_err(|err| err.to_string())
}

async fn exec_bots_status(ctx: &ChiefToolContext, args: &Value) -> Result<Value, String> {
    let id = parse_bot_id(args)?;
    let summary = ctx.bots.get_bot_summary(&id).await?;
    serde_json::to_value(summary).map_err(|err| err.to_string())
}

async fn exec_bots_create(ctx: &ChiefToolContext, args: &Value) -> Result<Value, String> {
    let id = parse_bot_id(args)?;
    let name = req_str(args, "name", "non-empty display name string")?;
    let vm_mode = match opt_str(args, "vm_mode").as_deref().unwrap_or("coding") {
        "coding" => BotVmMode::Coding,
        "browser" => BotVmMode::Browser,
        "hybrid" => BotVmMode::Hybrid,
        other => {
            return Err(format!(
                "invalid `vm_mode` '{other}': expected one of 'coding', 'browser', or 'hybrid'"
            ));
        }
    };
    let project = opt_str(args, "project");
    if let Some(proj) = project.as_deref()
        && !valid_host_folder(proj)
    {
        return Err(format!(
            "invalid `project` folder '{proj}': expected an existing non-root directory path"
        ));
    }
    require_chief_approval(
        ctx,
        "chief.bots.create",
        &format!("chief.bots.create: {}", id.as_str()),
        &ctx.folder,
        args,
    )
    .await?;
    let cfg = BotConfig {
        id: id.clone(),
        name,
        role_prompt: opt_str(args, "role_prompt").unwrap_or_default(),
        vm_mode,
        model: String::new(),
        thinking: String::new(),
        profile_id: None,
        credential_aliases: Vec::new(),
        project,
    };
    let res = ctx.bots.save_bot(cfg).await;
    let _ = ctx
        .jobs
        .audit("chief.bots.create", id.as_str(), res.is_ok());
    serde_json::to_value(res?).map_err(|err| err.to_string())
}

async fn exec_bots_delegate(ctx: &ChiefToolContext, args: &Value) -> Result<Value, String> {
    let id = parse_bot_id(args)?;
    let prompt = req_body(args, "prompt")?;
    require_chief_approval(
        ctx,
        "chief.bots.delegate",
        &format!("chief.bots.delegate: {}", id.as_str()),
        &ctx.folder,
        args,
    )
    .await?;
    let res = ctx.bots.wake_bot(&id, Some(prompt)).await;
    let _ = ctx
        .jobs
        .audit("chief.bots.delegate", id.as_str(), res.is_ok());
    serde_json::to_value(res?).map_err(|err| err.to_string())
}

async fn exec_bots_wake(ctx: &ChiefToolContext, args: &Value) -> Result<Value, String> {
    let id = parse_bot_id(args)?;
    let prompt = opt_body(args, "prompt")?;
    require_chief_approval(
        ctx,
        "chief.bots.wake",
        &format!("chief.bots.wake: {}", id.as_str()),
        &ctx.folder,
        args,
    )
    .await?;
    let res = ctx.bots.wake_bot(&id, prompt).await;
    let _ = ctx.jobs.audit("chief.bots.wake", id.as_str(), res.is_ok());
    serde_json::to_value(res?).map_err(|err| err.to_string())
}

async fn exec_bots_pause(ctx: &ChiefToolContext, args: &Value) -> Result<Value, String> {
    let id = parse_bot_id(args)?;
    require_chief_approval(
        ctx,
        "chief.bots.pause",
        &format!("chief.bots.pause: {}", id.as_str()),
        &ctx.folder,
        args,
    )
    .await?;
    let res = ctx.bots.pause_bot(&id).await;
    let _ = ctx.jobs.audit("chief.bots.pause", id.as_str(), res.is_ok());
    serde_json::to_value(res?).map_err(|err| err.to_string())
}

fn delegate_key(args: &Value) -> Result<DelegateKey, String> {
    let prompt = req_body(args, "prompt")?;
    let thread_id = match args.get("thread_id") {
        None | Some(Value::Null) => None,
        Some(Value::String(value)) => {
            let trimmed = value.trim();
            if trimmed.is_empty() || trimmed.contains(['\n', '\r', '\0']) {
                return Err("invalid `thread_id`".to_string());
            }
            Some(trimmed.to_string())
        }
        Some(_) => return Err("invalid `thread_id` (expected string)".to_string()),
    };
    let agent = match args.get("agent") {
        None | Some(Value::Null) => None,
        Some(Value::String(value)) => {
            let name = value.trim();
            if !mancer_protocol::valid_agent_name(name)
                || matches!(name, "owner" | "chief" | "mine")
            {
                return Err("invalid `agent`".to_string());
            }
            Some(name.to_string())
        }
        Some(_) => return Err("invalid `agent`".to_string()),
    };
    let worktree = opt_bool(args, "worktree")?;
    if thread_id.is_some() && worktree {
        return Err("worktree applies only to a new thread".to_string());
    }
    if thread_id.is_some() && agent.is_some() {
        return Err("agent applies only to a new thread".to_string());
    }
    Ok(DelegateKey {
        prompt,
        agent,
        thread_id,
        worktree,
    })
}

async fn exec_sessions_read(ctx: &ChiefToolContext, args: &Value) -> Result<Value, String> {
    let thread_id = req_str(args, "thread_id", "non-empty agent thread id")?;
    let agent = opt_str(args, "agent");
    ctx.sessions.read_thread(thread_id, agent).await
}

async fn exec_sessions_delegate(ctx: &ChiefToolContext, args: &Value) -> Result<Value, String> {
    let key = delegate_key(args)?;
    let prompt = key.prompt;
    let agent = key.agent;
    let thread_id = key.thread_id;
    let worktree = key.worktree;
    require_chief_approval(
        ctx,
        "chief.sessions.delegate",
        "chief.sessions.delegate",
        &ctx.folder,
        args,
    )
    .await?;
    let res = ctx
        .sessions
        .prompt_on(
            &prompt,
            thread_id.is_none(),
            worktree,
            thread_id.as_deref(),
            agent.as_deref(),
        )
        .await;
    let _ = ctx
        .jobs
        .audit("chief.sessions.delegate", "session", res.is_ok());
    res
}

async fn exec_automations_save(ctx: &ChiefToolContext, args: &Value) -> Result<Value, String> {
    let name = req_str(args, "name", "non-empty automation name string")?;
    let when = req_str(args, "when", "non-empty schedule expression or timestamp")?;
    let prompt = req_body(args, "prompt")?;
    let worktree = opt_bool(args, "worktree")?;
    require_chief_approval(
        ctx,
        "chief.automations.save",
        "chief.automations.save",
        &ctx.folder,
        args,
    )
    .await?;
    let project = opt_str(args, "project").unwrap_or_else(|| ctx.folder.display().to_string());
    ctx.jobs.save_agent(
        &ctx.lua,
        &AgentDraft {
            name,
            kind: opt_str(args, "kind").unwrap_or_else(|| "schedule".to_string()),
            when,
            prompt,
            project,
            agent: "chief".to_string(),
            target_agent: opt_str(args, "target").unwrap_or_else(|| "mine".to_string()),
            reason: opt_str(args, "reason").unwrap_or_else(|| "chief".to_string()),
            worktree,
        },
    )?;
    Ok(json!({ "ok": true }))
}

async fn exec_automations_pause(ctx: &ChiefToolContext, args: &Value) -> Result<Value, String> {
    require_chief_approval(
        ctx,
        "chief.automations.pause",
        "chief.automations.pause",
        &ctx.folder,
        args,
    )
    .await?;
    ctx.jobs.pause_all();
    ctx.jobs.audit("chief.automations.pause", "all", true)?;
    Ok(json!({ "ok": true }))
}

async fn exec_automations_resume(ctx: &ChiefToolContext, args: &Value) -> Result<Value, String> {
    require_chief_approval(
        ctx,
        "chief.automations.resume",
        "chief.automations.resume",
        &ctx.folder,
        args,
    )
    .await?;
    ctx.jobs.resume_all();
    ctx.jobs.audit("chief.automations.resume", "all", true)?;
    Ok(json!({ "ok": true }))
}

async fn exec_services_start(ctx: &ChiefToolContext, args: &Value) -> Result<Value, String> {
    let name = req_str(args, "name", "non-empty service name string")?;
    let project = opt_str(args, "project").unwrap_or_else(|| ctx.folder.display().to_string());
    let run = req_str(args, "run", "non-empty command string")?;
    let project_path = PathBuf::from(&project);
    shell_not_denied(&ctx.lua, &project_path, &run)?;
    require_chief_approval(
        ctx,
        "chief.services.start",
        &format!("chief.services.start: {run}"),
        &project_path,
        args,
    )
    .await?;
    let res = services::run(
        &ctx.services,
        &ctx.lua,
        ServiceOp::Start {
            session_id: "chief".to_string(),
            name: name.clone(),
            project,
            run,
        },
    );
    ctx.jobs.audit("chief.services.start", &name, res.is_ok())?;
    res
}

async fn exec_services_stop(ctx: &ChiefToolContext, args: &Value) -> Result<Value, String> {
    let id = req_str(args, "id", "non-empty service ID string")?;
    require_chief_approval(
        ctx,
        "chief.services.stop",
        &format!("chief.services.stop: {id}"),
        &ctx.folder,
        args,
    )
    .await?;
    let res = services::run(&ctx.services, &ctx.lua, ServiceOp::Stop(id.clone()));
    ctx.jobs.audit("chief.services.stop", &id, res.is_ok())?;
    res
}

async fn exec_services_restart(ctx: &ChiefToolContext, args: &Value) -> Result<Value, String> {
    let id = req_str(args, "id", "non-empty service ID string")?;
    require_chief_approval(
        ctx,
        "chief.services.restart",
        &format!("chief.services.restart: {id}"),
        &ctx.folder,
        args,
    )
    .await?;
    let res = services::run(&ctx.services, &ctx.lua, ServiceOp::Restart(id.clone()));
    ctx.jobs.audit("chief.services.restart", &id, res.is_ok())?;
    res
}

fn review_root(ctx: &ChiefToolContext, args: &Value) -> Result<PathBuf, String> {
    match opt_str(args, "folder") {
        Some(raw) if valid_host_folder(&raw) => Ok(PathBuf::from(raw)),
        Some(raw) => Err(format!(
            "invalid `folder` '{raw}': expected an existing non-root directory path"
        )),
        None => Ok(ctx.folder.clone()),
    }
}

fn exec_reviews_list(ctx: &ChiefToolContext, args: &Value) -> Result<Value, String> {
    let root = review_root(ctx, args)?;
    review::run(&root, ReviewOp::List)
}

fn exec_plans_read(ctx: &ChiefToolContext) -> Result<Value, String> {
    let guard = ctx
        .state
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    let entry = guard.threads.get(&ctx.thread_id);
    Ok(json!({
        "title": entry.map(|row| row.plan_title.clone()).unwrap_or_default(),
        "body": entry.map(|row| row.plan_body.clone()).unwrap_or_default(),
        "steps": entry.map(|row| row.plan.clone()).unwrap_or_default(),
    }))
}

fn exec_plans_save(ctx: &ChiefToolContext, args: &Value) -> Result<Value, String> {
    let title = plan_text(args, "title", mancer_protocol::MAX_PLAN_TITLE)?;
    let body = plan_text(args, "body", mancer_protocol::MAX_PLAN_BODY)?;
    let steps = plan_steps(args)?;
    if body.is_empty() && steps.is_empty() {
        return Err("plan is empty".to_string());
    }
    {
        let mut guard = ctx
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let entry = guard
            .threads
            .entry(ctx.thread_id.clone())
            .or_insert_with(|| {
                super::new_chief_thread(
                    ctx.thread_id.clone(),
                    Some(ctx.folder.display().to_string()),
                )
            });
        entry.plan_title = title.clone();
        entry.plan_body = body.clone();
        entry.plan = steps.clone();
        entry.updated_at = crate::agents::utc_stamp();
        super::save_state(&ctx.state_path, &guard);
    }
    ctx.hub.send_event(ServerNotice::Plan {
        source: TurnSource::Chief {
            thread_id: ctx.thread_id.clone(),
        },
        entries: steps.clone(),
        title: title.clone(),
        body: body.clone(),
        replace_body: true,
        replace_steps: true,
    });
    Ok(json!({
        "title": title,
        "body": body,
        "steps": steps,
    }))
}

fn plan_text(args: &Value, key: &str, max: usize) -> Result<String, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(value)) if !value.contains('\0') => {
            Ok(mancer_protocol::clip_plan_text(value, max))
        }
        Some(_) => Err("plan text is invalid".to_string()),
    }
}

fn plan_steps(args: &Value) -> Result<Vec<PlanStep>, String> {
    let Some(raw) = args.get("steps") else {
        return Ok(Vec::new());
    };
    if raw.is_null() {
        return Ok(Vec::new());
    }
    let Some(items) = raw.as_array() else {
        return Err("plan text is invalid".to_string());
    };
    let mut steps = Vec::new();
    for item in items {
        let Some(content) = item.get("content").and_then(Value::as_str) else {
            return Err("plan text is invalid".to_string());
        };
        let content = content.trim();
        if content.is_empty() {
            continue;
        }
        let priority = item.get("priority").and_then(Value::as_str).unwrap_or("");
        let status = item.get("status").and_then(Value::as_str).unwrap_or("");
        if content.contains('\0') || priority.contains('\0') || status.contains('\0') {
            return Err("plan text is invalid".to_string());
        }
        steps.push(PlanStep {
            content: content.to_string(),
            priority: priority.to_string(),
            status: status.to_string(),
        });
    }
    Ok(PlanStep::bound(steps))
}

fn exec_reviews_diff(ctx: &ChiefToolContext, args: &Value) -> Result<Value, String> {
    if !ctx.services.reviews_enabled() {
        return Err("reviews are off".to_string());
    }
    let root = review_root(ctx, args)?;
    let id = req_str(args, "id", "non-empty review worktree ID string")?;
    review::run(&root, ReviewOp::Diff(id))
}

pub(super) fn req_str(args: &Value, key: &str, expected: &str) -> Result<String, String> {
    let Some(val) = args.get(key).and_then(Value::as_str) else {
        return Err(format!(
            "missing required string field `{key}` ({expected})"
        ));
    };
    if val.is_empty() || val.contains(['\n', '\r', '\0']) {
        return Err(format!("invalid `{key}` ({expected})"));
    }
    Ok(val.to_string())
}

pub(super) fn opt_str(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|val| !val.is_empty() && !val.contains(['\n', '\r', '\0']))
        .map(str::to_string)
}

fn req_body(args: &Value, key: &str) -> Result<String, String> {
    let Some(val) = args.get(key).and_then(Value::as_str) else {
        return Err(format!("missing required string field `{key}`"));
    };
    if val.is_empty() || val.len() > 8_192 || val.contains('\0') {
        return Err(format!("invalid `{key}` (must be 1-8192 non-null bytes)"));
    }
    Ok(val.to_string())
}

fn opt_body(args: &Value, key: &str) -> Result<Option<String>, String> {
    let Some(raw) = args.get(key) else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    let Some(val) = raw.as_str() else {
        return Err(format!("invalid `{key}` (expected string)"));
    };
    if val.len() > 8_192 || val.contains('\0') {
        return Err(format!(
            "invalid `{key}` (must be at most 8192 non-null bytes)"
        ));
    }
    let trimmed = val.trim();
    if trimmed.is_empty() {
        Ok(None)
    } else {
        Ok(Some(trimmed.to_string()))
    }
}

pub(super) fn opt_bool(args: &Value, key: &str) -> Result<bool, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(val)) => Ok(*val),
        Some(_) => Err(format!("invalid `{key}` (expected boolean)")),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use mancer_lua::{InMemoryStore, Runtime};
    use mancer_protocol::TurnSource;
    use tokio_util::sync::CancellationToken;

    use super::*;
    use crate::Settings;
    use crate::jobs::JobHost;
    use crate::mcp::{BoxDeskFuture, SessionDesk};
    use crate::services::{ServiceHost, open as open_services};
    use crate::titles::Titles;

    struct DummyDesk;

    impl SessionDesk for DummyDesk {
        fn list_threads(&self) -> BoxDeskFuture<'_, Result<Value, String>> {
            Box::pin(async { Ok(json!([])) })
        }

        fn open_thread(&self, _id: Option<String>) -> BoxDeskFuture<'_, Result<Value, String>> {
            Box::pin(async { Ok(json!({})) })
        }

        fn prompt<'a>(
            &'a self,
            _text: &'a str,
            _fresh: bool,
            _worktree: bool,
            _thread_id: Option<&'a str>,
        ) -> BoxDeskFuture<'a, Result<Value, String>> {
            Box::pin(async { Ok(json!({})) })
        }

        fn notify_review(&self, _id: &str) {}

        fn ask_permission(&self, _ask: mancer_acp::PermissionAsk) -> BoxDeskFuture<'_, Decision> {
            Box::pin(async { Decision::Deny })
        }
    }

    async fn test_context(dir: &Path) -> Result<ChiefToolContext, Box<dyn std::error::Error>> {
        test_context_in(dir, None).await
    }

    async fn test_context_in(
        dir: &Path,
        config_dir: Option<&Path>,
    ) -> Result<ChiefToolContext, Box<dyn std::error::Error>> {
        let lua = Arc::new(Runtime::open(
            config_dir.map(Path::to_path_buf),
            Arc::new(InMemoryStore::default()),
        )?);
        let hub = Arc::new(Hub::new(dir.to_path_buf(), Arc::new(Titles::open(None))));
        let settings = Settings::new(dir.to_path_buf(), dir.join("mancer.sock"))
            .with_config_dir(Some(dir.to_path_buf()));
        let bots = BotHost::open(
            &settings,
            Arc::clone(&lua),
            Arc::clone(&hub),
            None,
            CancellationToken::new(),
        )
        .await?;
        let jobs = Arc::new(JobHost::open(&lua, None)?);
        let supervisor = open_services(&lua, true)?;
        let services = ServiceHost::new(supervisor, None);
        let research_feed = ResearchFeed::open(
            Arc::clone(&hub),
            TurnSource::Chief {
                thread_id: "main".to_owned(),
            },
        );
        Ok(ChiefToolContext {
            thread_id: "main".to_owned(),
            folder: dir.to_path_buf(),
            hub,
            lua,
            bots,
            jobs,
            services,
            sessions: Arc::new(DummyDesk),
            state: Arc::new(std::sync::Mutex::new(
                super::super::PersistedChiefState::default(),
            )),
            state_path: dir.join("chief-state.json"),
            research: ResearchSession::inert(),
            research_feed,
            porque: None,
        })
    }

    #[tokio::test]
    async fn chief_tools_use_skip_policy_and_declare_required_schemas()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::tempdir()?;
        let ctx = test_context(tmp.path()).await?;
        let registry = ToolRegistry::new();
        register_chief_tools(&registry, None, ctx).await?;

        let specs = registry.list_specs().await;
        let mut by_name: BTreeMap<String, ToolSpec> = specs
            .into_iter()
            .map(|spec| (spec.name.clone(), spec))
            .collect();

        assert_eq!(by_name.len(), CHIEF_TOOL_NAMES.len());
        for &name in CHIEF_TOOL_NAMES {
            assert!(by_name.contains_key(name), "missing chief tool {name}");
            let policy = registry.policy_for(name).await;
            assert_eq!(
                policy.on_error,
                OnToolError::Skip,
                "chief tool {name} must return errors to Chief via OnToolError::Skip"
            );
        }

        let expected_required: &[(&str, &[&str])] = &[
            ("bots_list", &[]),
            ("bots_status", &["bot_id"]),
            ("bots_create", &["bot_id", "name"]),
            ("bots_delegate", &["bot_id", "prompt"]),
            ("bots_wake", &["bot_id"]),
            ("bots_pause", &["bot_id"]),
            ("agents_list", &[]),
            ("sessions_list", &[]),
            ("sessions_read", &["thread_id"]),
            ("sessions_delegate", &["prompt"]),
            ("automations_list", &[]),
            ("automations_save", &["name", "when", "prompt"]),
            ("automations_pause", &[]),
            ("automations_resume", &[]),
            ("services_list", &[]),
            ("services_start", &["name", "run"]),
            ("services_stop", &["id"]),
            ("services_restart", &["id"]),
            ("reviews_list", &[]),
            ("reviews_diff", &["id"]),
            ("plans_read", &[]),
            ("plans_save", &["body"]),
            ("research", &["query"]),
            ("ideas_start", &[]),
            ("ideas_read", &[]),
            ("ideas_outcome", &["idea_id", "outcome"]),
            ("ideas_topics_list", &[]),
            ("ideas_topics_save", &["topic"]),
        ];

        let delegate = by_name
            .get("sessions_delegate")
            .ok_or("missing sessions_delegate")?;
        let voice = delegate.description.as_deref().unwrap_or("");
        assert!(
            voice.contains("as the user"),
            "sessions_delegate must tell the chief to write as the user"
        );
        let prompt_field = &delegate.parameters_schema["properties"]["prompt"]["description"];
        assert!(
            prompt_field
                .as_str()
                .unwrap_or("")
                .contains("written as the user"),
            "the delegate prompt field must tell the chief to write as the user"
        );

        for &(name, req) in expected_required {
            let spec = by_name.remove(name).ok_or("missing tool spec")?;
            let schema = &spec.parameters_schema;
            assert_eq!(schema["additionalProperties"], false, "{name}");
            let actual_req: Vec<&str> = schema["required"]
                .as_array()
                .ok_or("missing required array")?
                .iter()
                .filter_map(Value::as_str)
                .collect();
            assert_eq!(actual_req, req, "required fields mismatch for {name}");

            let props = schema["properties"]
                .as_object()
                .ok_or("missing properties object")?;
            for (prop_name, prop_schema) in props {
                let desc = prop_schema["description"]
                    .as_str()
                    .unwrap_or_default()
                    .trim();
                assert!(
                    !desc.is_empty(),
                    "property {name}.{prop_name} must have a non-empty description"
                );
            }
        }

        // Invoking bots_create without bot_id returns a descriptive error naming bot_id.
        let err = registry
            .invoke(
                "bots_create",
                json!({ "name": "hello-world", "vm_mode": "coding" }),
            )
            .await
            .err()
            .ok_or("expected missing bot_id error")?;
        assert!(err.to_string().contains("bot_id"));
        let _ = TurnSource::Chief {
            thread_id: "main".to_owned(),
        };

        let missing = registry
            .invoke("sessions_read", json!({}))
            .await
            .map_or_else(|error| error, |_| panic!("thread_id is required"));
        assert!(missing.to_string().contains("thread_id"));
        Ok(())
    }

    struct ReadingDesk {
        body: Value,
        seen: Mutex<(String, Option<String>)>,
    }

    impl SessionDesk for ReadingDesk {
        fn list_threads(&self) -> BoxDeskFuture<'_, Result<Value, String>> {
            Box::pin(async { Ok(json!({ "threads": [] })) })
        }

        fn open_thread(&self, _id: Option<String>) -> BoxDeskFuture<'_, Result<Value, String>> {
            Box::pin(async { Ok(json!({})) })
        }

        fn read_thread(
            &self,
            thread_id: String,
            agent: Option<String>,
        ) -> BoxDeskFuture<'_, Result<Value, String>> {
            *self
                .seen
                .lock()
                .unwrap_or_else(|poison| poison.into_inner()) = (thread_id, agent);
            let body = self.body.clone();
            Box::pin(async move { Ok(body) })
        }

        fn prompt<'a>(
            &'a self,
            _text: &'a str,
            _fresh: bool,
            _worktree: bool,
            _thread_id: Option<&'a str>,
        ) -> BoxDeskFuture<'a, Result<Value, String>> {
            Box::pin(async { Ok(json!({})) })
        }

        fn notify_review(&self, _id: &str) {}

        fn ask_permission(&self, _ask: mancer_acp::PermissionAsk) -> BoxDeskFuture<'_, Decision> {
            Box::pin(async { Decision::Allow })
        }
    }

    #[tokio::test]
    async fn sessions_read_returns_one_thread_conversation()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::tempdir()?;
        let body = json!({
            "agent": "harn",
            "thread_id": "t1",
            "title": "Whats this project?",
            "lines": [
                {"role": "user", "text": "Whats this project?"},
                {"role": "assistant", "text": "It is Mancer."}
            ]
        });
        let desk = Arc::new(ReadingDesk {
            body: body.clone(),
            seen: Mutex::new((String::new(), None)),
        });
        let mut ctx = test_context(tmp.path()).await?;
        ctx.sessions = Arc::clone(&desk) as Arc<dyn SessionDesk>;
        let registry = ToolRegistry::new();
        register_chief_tools(&registry, None, ctx).await?;
        let read = registry
            .invoke(
                "sessions_read",
                json!({ "thread_id": "t1", "agent": "harn" }),
            )
            .await?;
        assert_eq!(read, body);
        assert_eq!(
            desk.seen
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .clone(),
            ("t1".to_string(), Some("harn".to_string()))
        );
        Ok(())
    }

    struct FlippingDesk {
        threads: Mutex<Value>,
    }

    impl SessionDesk for FlippingDesk {
        fn list_threads(&self) -> BoxDeskFuture<'_, Result<Value, String>> {
            let value = self
                .threads
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone();
            Box::pin(async move { Ok(value) })
        }

        fn open_thread(&self, _id: Option<String>) -> BoxDeskFuture<'_, Result<Value, String>> {
            Box::pin(async { Ok(json!({})) })
        }

        fn prompt<'a>(
            &'a self,
            _text: &'a str,
            _fresh: bool,
            _worktree: bool,
            _thread_id: Option<&'a str>,
        ) -> BoxDeskFuture<'a, Result<Value, String>> {
            Box::pin(async { Ok(json!({ "thread": "t1", "text": "ok" })) })
        }

        fn notify_review(&self, _id: &str) {}

        fn ask_permission(&self, _ask: mancer_acp::PermissionAsk) -> BoxDeskFuture<'_, Decision> {
            Box::pin(async { Decision::Allow })
        }
    }

    #[tokio::test]
    async fn unchanged_repeated_read_closes_tools_while_changes_and_other_reads_continue()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::tempdir()?;
        let desk = Arc::new(FlippingDesk {
            threads: Mutex::new(json!({ "threads": [] })),
        });
        let mut ctx = test_context(tmp.path()).await?;
        ctx.sessions = Arc::clone(&desk) as Arc<dyn SessionDesk>;
        let registry = ToolRegistry::new();
        register_chief_tools(&registry, None, ctx).await?;

        // First read returns the raw payload.
        let first = registry.invoke("sessions_list", json!({})).await?;
        assert_eq!(first, json!({ "threads": [] }));
        assert!(first.get("close_tools").is_none());

        // A different read tool does not trigger the repeat guard.
        let bots = registry.invoke("bots_list", json!({})).await?;
        assert!(bots.get("close_tools").is_none());

        // Repeating the same read with an identical result closes tools for the next round.
        let repeat = registry.invoke("sessions_list", json!({})).await?;
        assert_eq!(repeat["repeated"], json!(true));
        assert_eq!(repeat["close_tools"], json!(true));
        assert_eq!(repeat["tool"], json!("sessions_list"));
        assert_eq!(repeat["result"], json!({ "threads": [] }));

        // If desk state changes, the next read returns the updated payload without closing tools.
        *desk.threads.lock().unwrap_or_else(|p| p.into_inner()) =
            json!({ "threads": [{ "thread_id": "t1" }] });
        let changed = registry.invoke("sessions_list", json!({})).await?;
        assert_eq!(changed, json!({ "threads": [{ "thread_id": "t1" }] }));
        assert!(changed.get("close_tools").is_none());
        Ok(())
    }

    #[test]
    fn mutation_clears_read_loop_guard_snapshots() {
        let mut guard = ReadLoopGuard::default();
        assert!(!guard.note_read(
            ChiefToolKind::SessionsList,
            &json!({}),
            &json!({ "threads": [] })
        ));
        assert!(guard.note_read(
            ChiefToolKind::SessionsList,
            &json!({}),
            &json!({ "threads": [] })
        ));

        guard.clear();

        assert!(!guard.note_read(
            ChiefToolKind::SessionsList,
            &json!({}),
            &json!({ "threads": [] })
        ));
    }

    struct CountingDesk {
        prompts: Mutex<Vec<Value>>,
    }

    impl SessionDesk for CountingDesk {
        fn list_threads(&self) -> BoxDeskFuture<'_, Result<Value, String>> {
            Box::pin(async { Ok(json!({ "threads": [] })) })
        }

        fn open_thread(&self, _id: Option<String>) -> BoxDeskFuture<'_, Result<Value, String>> {
            Box::pin(async { Ok(json!({})) })
        }

        fn list_agents(&self) -> BoxDeskFuture<'_, Result<Value, String>> {
            Box::pin(async {
                Ok(json!({
                    "agents": [
                        { "name": "cursor", "state": "running" },
                        { "name": "harn", "state": "failed" }
                    ]
                }))
            })
        }

        fn prompt<'a>(
            &'a self,
            text: &'a str,
            fresh: bool,
            worktree: bool,
            thread_id: Option<&'a str>,
        ) -> BoxDeskFuture<'a, Result<Value, String>> {
            self.prompt_on(text, fresh, worktree, thread_id, None)
        }

        fn prompt_on<'a>(
            &'a self,
            text: &'a str,
            fresh: bool,
            worktree: bool,
            thread_id: Option<&'a str>,
            agent: Option<&'a str>,
        ) -> BoxDeskFuture<'a, Result<Value, String>> {
            let mut prompts = self.prompts.lock().unwrap_or_else(|p| p.into_inner());
            prompts.push(json!({
                "text": text,
                "fresh": fresh,
                "worktree": worktree,
                "thread_id": thread_id,
                "agent": agent,
            }));
            let id = format!("t{}", prompts.len());
            Box::pin(async move { Ok(json!({ "thread": id, "text": "ok" })) })
        }

        fn notify_review(&self, _id: &str) {}

        fn ask_permission(&self, _ask: mancer_acp::PermissionAsk) -> BoxDeskFuture<'_, Decision> {
            Box::pin(async { Decision::Allow })
        }
    }

    #[tokio::test]
    async fn repeated_sessions_delegate_runs_once_and_a_different_prompt_runs_again()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::tempdir()?;
        std::fs::write(
            tmp.path().join("config.lua"),
            "mancer.permissions({ preset = \"trusting\" })\n",
        )?;
        let desk = Arc::new(CountingDesk {
            prompts: Mutex::new(Vec::new()),
        });
        let mut ctx = test_context_in(tmp.path(), Some(tmp.path())).await?;
        ctx.sessions = Arc::clone(&desk) as Arc<dyn SessionDesk>;
        let registry = ToolRegistry::new();
        register_chief_tools(&registry, None, ctx).await?;

        let first = registry
            .invoke(
                "sessions_delegate",
                json!({ "prompt": "Hi What can I help you with?" }),
            )
            .await?;
        assert_eq!(first["thread"], json!("t1"));
        assert!(first.get("close_tools").is_none());

        let listed = registry.invoke("sessions_list", json!({})).await?;
        assert_eq!(listed, json!({ "threads": [] }));
        assert!(listed.get("close_tools").is_none());

        let repeat = registry
            .invoke(
                "sessions_delegate",
                json!({ "prompt": "Hi What can I help you with?" }),
            )
            .await?;
        assert_eq!(repeat["repeated"], json!(true));
        assert_eq!(repeat["close_tools"], json!(true));
        assert_eq!(repeat["tool"], json!("sessions_delegate"));
        assert_eq!(repeat["result"]["thread"], json!("t1"));

        let continued = registry
            .invoke(
                "sessions_delegate",
                json!({
                    "prompt": "Hi What can I help you with?",
                    "thread_id": "t1"
                }),
            )
            .await?;
        assert_eq!(continued["thread"], json!("t2"));
        assert!(continued.get("close_tools").is_none());

        let other = registry
            .invoke("sessions_delegate", json!({ "prompt": "A different task" }))
            .await?;
        assert_eq!(other["thread"], json!("t3"));
        assert!(other.get("close_tools").is_none());

        let prompts = desk.prompts.lock().unwrap_or_else(|p| p.into_inner());
        assert_eq!(prompts.len(), 3);
        assert_eq!(prompts[0]["fresh"], json!(true));
        assert_eq!(prompts[1]["fresh"], json!(false));
        assert_eq!(prompts[1]["thread_id"], json!("t1"));
        assert_eq!(prompts[2]["text"], json!("A different task"));
        assert_eq!(prompts[0]["agent"], Value::Null);
        Ok(())
    }

    #[tokio::test]
    async fn sessions_delegate_opens_a_new_thread_on_a_named_harness()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::tempdir()?;
        std::fs::write(
            tmp.path().join("config.lua"),
            "mancer.permissions({ preset = \"trusting\" })\n",
        )?;
        let desk = Arc::new(CountingDesk {
            prompts: Mutex::new(Vec::new()),
        });
        let mut ctx = test_context_in(tmp.path(), Some(tmp.path())).await?;
        ctx.sessions = Arc::clone(&desk) as Arc<dyn SessionDesk>;
        let registry = ToolRegistry::new();
        register_chief_tools(&registry, None, ctx).await?;

        let listed = registry.invoke("agents_list", json!({})).await?;
        assert_eq!(listed["agents"][0]["name"], json!("cursor"));
        assert_eq!(listed["agents"][0]["state"], json!("running"));

        let opened = registry
            .invoke(
                "sessions_delegate",
                json!({ "prompt": "Read the logs", "agent": "cursor" }),
            )
            .await?;
        assert_eq!(opened["thread"], json!("t1"));
        {
            let prompts = desk.prompts.lock().unwrap_or_else(|p| p.into_inner());
            assert_eq!(prompts.len(), 1);
            assert_eq!(prompts[0]["agent"], json!("cursor"));
            assert_eq!(prompts[0]["fresh"], json!(true));
        }

        let both = registry
            .invoke(
                "sessions_delegate",
                json!({ "prompt": "Read the logs", "agent": "cursor", "thread_id": "t1" }),
            )
            .await;
        let Err(error) = both else {
            return Err("agent and thread_id were both accepted".into());
        };
        assert!(
            error
                .to_string()
                .contains("agent applies only to a new thread")
        );

        let bad = registry
            .invoke(
                "sessions_delegate",
                json!({ "prompt": "Read the logs", "agent": "Chief" }),
            )
            .await;
        let Err(error) = bad else {
            return Err("an invalid harness name was accepted".into());
        };
        assert!(error.to_string().contains("invalid `agent`"));
        Ok(())
    }

    #[tokio::test]
    async fn plans_save_replaces_the_chief_plan() -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::tempdir()?;
        let ctx = test_context(tmp.path()).await?;
        let registry = ToolRegistry::new();
        register_chief_tools(&registry, None, ctx).await?;

        let empty = registry
            .invoke("plans_save", json!({ "body": "   ", "steps": [] }))
            .await;
        let Err(error) = empty else {
            return Err("an empty plan was stored".into());
        };
        assert!(error.to_string().contains("plan is empty"));

        let saved = registry
            .invoke(
                "plans_save",
                json!({
                    "title": "Ship the route",
                    "body": "# Ship the route\n\nAdd the handler.",
                    "steps": [
                        { "content": "Add the handler", "priority": "high", "status": "pending" },
                        { "content": "   " }
                    ]
                }),
            )
            .await?;
        assert_eq!(saved["title"], json!("Ship the route"));
        assert_eq!(saved["steps"].as_array().map(Vec::len), Some(1));
        assert_eq!(saved["steps"][0]["status"], json!("pending"));

        let read = registry.invoke("plans_read", json!({})).await?;
        assert_eq!(read["body"], saved["body"]);
        assert_eq!(read["steps"], saved["steps"]);
        Ok(())
    }

    fn deny_fetch(dir: &Path) -> std::io::Result<()> {
        std::fs::write(
            dir.join("config.lua"),
            "mancer.permissions({ rules = { { kind = \"fetch\", decide = \"deny\" } } })\n",
        )
    }

    async fn research_message(
        dir: &Path,
        args: Value,
    ) -> Result<String, Box<dyn std::error::Error>> {
        deny_fetch(dir)?;
        let ctx = test_context_in(dir, Some(dir)).await?;
        let registry = ToolRegistry::new();
        register_chief_tools(&registry, None, ctx).await?;
        match registry.invoke("research", args).await {
            Ok(value) => Err(format!("research returned {value}").into()),
            Err(error) => Ok(error.to_string()),
        }
    }

    #[tokio::test]
    async fn research_rejects_an_empty_query_before_approval()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::tempdir()?;
        let message = research_message(tmp.path(), json!({ "query": "" })).await?;
        assert!(
            message.contains("invalid `query`"),
            "empty query should fail validation, got {message}"
        );
        assert!(
            !message.contains("permission required"),
            "empty query must fail before approval, got {message}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn research_rejects_an_unknown_level_before_approval()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::tempdir()?;
        let message = research_message(
            tmp.path(),
            json!({ "query": "What is the Rust release cadence?", "level": "ultra" }),
        )
        .await?;
        assert!(
            message.contains("invalid `level`"),
            "an unknown level should fail validation, got {message}"
        );
        assert!(
            !message.contains("permission required"),
            "an unknown level must fail before approval, got {message}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn research_rejects_an_oversized_query_before_approval()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::tempdir()?;
        let query = "a".repeat(8_001);
        let message = research_message(tmp.path(), json!({ "query": query })).await?;
        assert!(
            message.contains("query exceeds 8000 characters"),
            "oversized query should fail validation, got {message}"
        );
        assert!(
            !message.contains("permission required"),
            "oversized query must fail before approval, got {message}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn research_stops_when_fetch_is_denied() -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::tempdir()?;
        let message = research_message(
            tmp.path(),
            json!({ "query": "What is the Rust release cadence?" }),
        )
        .await?;
        assert!(
            message.contains("permission required"),
            "a denied fetch must stop research, got {message}"
        );
        assert!(
            !message.contains("OPENAI_API_KEY"),
            "a deny must not reach the graph, got {message}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn background_ideas_start_requires_saved_lua_rule()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::tempdir()?;
        let mut ctx = test_context(tmp.path()).await?;
        ctx.thread_id = "job-42".to_string();
        let registry = ToolRegistry::new();
        register_chief_tools(&registry, None, ctx).await?;

        let Err(err) = registry
            .invoke("ideas_start", json!({ "background": true }))
            .await
        else {
            return Err("background ideas_start without saved rule must stop".into());
        };
        assert!(
            err.to_string().contains("saved approval rule"),
            "unexpected error: {err}"
        );

        let dir_with_rule = tempfile::tempdir()?;
        std::fs::write(
            dir_with_rule.path().join("config.lua"),
            "mancer.permissions({ preset = \"balanced\" })\nmancer.permissions.for_source(\"schedule\", {\n  rules = { { kind = \"execute\", command = \"^chief%.ideas%.start$\", decide = \"allow\" } },\n})\n",
        )?;
        let mut ctx_allowed = test_context_in(tmp.path(), Some(dir_with_rule.path())).await?;
        ctx_allowed.thread_id = "job-42".to_string();
        let registry_allowed = ToolRegistry::new();
        register_chief_tools(&registry_allowed, None, ctx_allowed).await?;

        let Err(err) = registry_allowed
            .invoke("ideas_start", json!({ "background": true }))
            .await
        else {
            return Err("porque is None so it reaches porque availability check".into());
        };
        assert!(
            err.to_string().contains("porque"),
            "saved rule should allow past approval gate into porque check, got: {err}"
        );
        Ok(())
    }
}
