//! Audited internal desk tools registered for the resident `Chief`.

use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use mancer_lua::{Outcome, Runtime};
use mancer_protocol::{
    BotConfig, BotId, BotVmMode, Decision, RequestSource, ToolKind, valid_host_folder,
};
use serde_json::{Value, json};
use superglue::tools::{Tool, ToolContextPolicy, ToolInvokeError, ToolRegistry, ToolSpec};

use crate::bots::BotHost;
use crate::jobs::{AgentDraft, JobHost, JobOp};
use crate::mcp::SessionDesk;
use crate::review::{self, ReviewOp};
use crate::server::Hub;
use crate::server::approvals::{ApprovalSpec, evaluate_approval_async};
use crate::services::{self, ServiceHost, ServiceOp};

pub(super) const CHIEF_TOOL_NAMES: &[&str] =
    &["bots", "sessions", "automations", "services", "reviews"];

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
}

pub(super) async fn register_chief_tools(
    registry: &ToolRegistry,
    ctx: ChiefToolContext,
) -> Result<(), String> {
    for kind in [
        ChiefToolKind::Bots,
        ChiefToolKind::Sessions,
        ChiefToolKind::Automations,
        ChiefToolKind::Services,
        ChiefToolKind::Reviews,
    ] {
        registry
            .register(Arc::new(ChiefTool {
                kind,
                ctx: ctx.clone(),
            }))
            .await
            .map_err(|err| err.to_string())?;
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum ChiefToolKind {
    Bots,
    Sessions,
    Automations,
    Services,
    Reviews,
}

struct ChiefTool {
    kind: ChiefToolKind,
    ctx: ChiefToolContext,
}

impl Tool for ChiefTool {
    fn spec(&self) -> ToolSpec {
        match self.kind {
            ChiefToolKind::Bots => ToolSpec::new(
                "bots",
                json!({
                    "type": "object",
                    "properties": {
                        "action": {
                            "type": "string",
                            "enum": ["list", "create", "delegate", "wake", "pause", "status"]
                        },
                        "bot_id": { "type": "string" },
                        "name": { "type": "string" },
                        "vm_mode": { "type": "string", "enum": ["coding", "browser", "hybrid"] },
                        "role_prompt": { "type": "string" },
                        "project": { "type": "string" },
                        "prompt": { "type": "string" }
                    },
                    "required": ["action"],
                    "additionalProperties": false
                }),
            )
            .with_description(
                "Inspect or manage Coven microVM bots (list, status, create, delegate, wake, pause).",
            ),
            ChiefToolKind::Sessions => ToolSpec::new(
                "sessions",
                json!({
                    "type": "object",
                    "properties": {
                        "action": { "type": "string", "enum": ["list", "delegate"] },
                        "prompt": { "type": "string" },
                        "worktree": { "type": "boolean" }
                    },
                    "required": ["action"],
                    "additionalProperties": false
                }),
            )
            .with_description(
                "List threads across agents, bots, and chief, or delegate a prompt to an agent thread.",
            ),
            ChiefToolKind::Automations => ToolSpec::new(
                "automations",
                json!({
                    "type": "object",
                    "properties": {
                        "action": { "type": "string", "enum": ["list", "save", "pause", "resume"] },
                        "name": { "type": "string" },
                        "kind": { "type": "string" },
                        "when": { "type": "string" },
                        "prompt": { "type": "string" },
                        "project": { "type": "string" },
                        "target": { "type": "string" },
                        "reason": { "type": "string" },
                        "worktree": { "type": "boolean" }
                    },
                    "required": ["action"],
                    "additionalProperties": false
                }),
            )
            .with_description(
                "Inspect, save, pause, or resume scheduled automations across agents, bots, and chief.",
            ),
            ChiefToolKind::Services => ToolSpec::new(
                "services",
                json!({
                    "type": "object",
                    "properties": {
                        "action": { "type": "string", "enum": ["list", "start", "stop", "restart"] },
                        "id": { "type": "string" },
                        "name": { "type": "string" },
                        "project": { "type": "string" },
                        "run": { "type": "string" }
                    },
                    "required": ["action"],
                    "additionalProperties": false
                }),
            )
            .with_description("List, start, stop, or restart supervised background services."),
            ChiefToolKind::Reviews => ToolSpec::new(
                "reviews",
                json!({
                    "type": "object",
                    "properties": {
                        "action": { "type": "string", "enum": ["list", "diff"] },
                        "id": { "type": "string" },
                        "folder": { "type": "string" }
                    },
                    "required": ["action"],
                    "additionalProperties": false
                }),
            )
            .with_description("List open git review worktrees or read a review branch diff."),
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
            let outcome = match self.kind {
                ChiefToolKind::Bots => exec_bots(&self.ctx, &arguments).await,
                ChiefToolKind::Sessions => exec_sessions(&self.ctx, &arguments).await,
                ChiefToolKind::Automations => exec_automations(&self.ctx, &arguments).await,
                ChiefToolKind::Services => exec_services(&self.ctx, &arguments).await,
                ChiefToolKind::Reviews => exec_reviews(&self.ctx, &arguments),
            };
            outcome
                .map_err(|msg| ToolInvokeError::handler(msg, Some("chief_tool_error".to_owned())))
        })
    }
}

async fn require_chief_approval(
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
        .decide(ToolKind::Execute, Some(run), &[], project)
        .map_err(|err| err.to_string())?
    {
        Outcome::Deny => Err("permission required".to_string()),
        Outcome::Allow | Outcome::Ask => Ok(()),
    }
}

async fn exec_bots(ctx: &ChiefToolContext, args: &Value) -> Result<Value, String> {
    match req_str(args, "action")?.as_str() {
        "list" => {
            let list = ctx.bots.list_bots().await?;
            serde_json::to_value(list).map_err(|err| err.to_string())
        }
        "status" => {
            let id = BotId::new(req_str(args, "bot_id")?).map_err(|err| err.to_string())?;
            let summary = ctx.bots.get_bot_summary(&id).await?;
            serde_json::to_value(summary).map_err(|err| err.to_string())
        }
        "create" => {
            let id = BotId::new(req_str(args, "bot_id")?).map_err(|err| err.to_string())?;
            let name = req_str(args, "name")?;
            let vm_mode = match opt_str(args, "vm_mode").as_deref().unwrap_or("coding") {
                "coding" => BotVmMode::Coding,
                "browser" => BotVmMode::Browser,
                "hybrid" => BotVmMode::Hybrid,
                other => return Err(format!("invalid vm_mode {other}")),
            };
            let project = opt_str(args, "project");
            if let Some(proj) = project.as_deref()
                && !valid_host_folder(proj)
            {
                return Err("invalid project folder".to_string());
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
        "delegate" => {
            let id = BotId::new(req_str(args, "bot_id")?).map_err(|err| err.to_string())?;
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
        "wake" => {
            let id = BotId::new(req_str(args, "bot_id")?).map_err(|err| err.to_string())?;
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
        "pause" => {
            let id = BotId::new(req_str(args, "bot_id")?).map_err(|err| err.to_string())?;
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
        other => Err(format!("unknown bots action {other}")),
    }
}

async fn exec_sessions(ctx: &ChiefToolContext, args: &Value) -> Result<Value, String> {
    match req_str(args, "action")?.as_str() {
        "list" => ctx.sessions.list_threads().await,
        "delegate" => {
            let prompt = req_body(args, "prompt")?;
            let worktree = opt_bool(args, "worktree")?;
            require_chief_approval(
                ctx,
                "chief.sessions.delegate",
                "chief.sessions.delegate",
                &ctx.folder,
                args,
            )
            .await?;
            let res = ctx.sessions.prompt(&prompt, true, worktree).await;
            let _ = ctx
                .jobs
                .audit("chief.sessions.delegate", "session", res.is_ok());
            res
        }
        other => Err(format!("unknown sessions action {other}")),
    }
}

async fn exec_automations(ctx: &ChiefToolContext, args: &Value) -> Result<Value, String> {
    match req_str(args, "action")?.as_str() {
        "list" => ctx.jobs.run(&ctx.lua, JobOp::List),
        "save" => {
            require_chief_approval(
                ctx,
                "chief.automations.save",
                "chief.automations.save",
                &ctx.folder,
                args,
            )
            .await?;
            let project =
                opt_str(args, "project").unwrap_or_else(|| ctx.folder.display().to_string());
            ctx.jobs.save_agent(
                &ctx.lua,
                &AgentDraft {
                    name: req_str(args, "name")?,
                    kind: opt_str(args, "kind").unwrap_or_else(|| "schedule".to_string()),
                    when: req_str(args, "when")?,
                    prompt: req_body(args, "prompt")?,
                    project,
                    agent: "chief".to_string(),
                    target_agent: opt_str(args, "target").unwrap_or_else(|| "mine".to_string()),
                    reason: opt_str(args, "reason").unwrap_or_else(|| "chief".to_string()),
                    worktree: opt_bool(args, "worktree")?,
                },
            )?;
            Ok(json!({ "ok": true }))
        }
        "pause" => {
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
        "resume" => {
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
        other => Err(format!("unknown automations action {other}")),
    }
}

async fn exec_services(ctx: &ChiefToolContext, args: &Value) -> Result<Value, String> {
    match req_str(args, "action")?.as_str() {
        "list" => services::run(&ctx.services, &ctx.lua, ServiceOp::List),
        "start" => {
            let name = req_str(args, "name")?;
            let project =
                opt_str(args, "project").unwrap_or_else(|| ctx.folder.display().to_string());
            let run = req_str(args, "run")?;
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
        "stop" => {
            let id = req_str(args, "id")?;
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
        "restart" => {
            let id = req_str(args, "id")?;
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
        other => Err(format!("unknown services action {other}")),
    }
}

fn exec_reviews(ctx: &ChiefToolContext, args: &Value) -> Result<Value, String> {
    let root = match opt_str(args, "folder") {
        Some(raw) if valid_host_folder(&raw) => PathBuf::from(raw),
        Some(_) => return Err("invalid review folder".to_string()),
        None => ctx.folder.clone(),
    };
    match req_str(args, "action")?.as_str() {
        "list" => review::run(&root, ReviewOp::List),
        "diff" => review::run(&root, ReviewOp::Diff(req_str(args, "id")?)),
        other => Err(format!("unknown reviews action {other}")),
    }
}

fn req_str(args: &Value, key: &str) -> Result<String, String> {
    let Some(val) = args.get(key).and_then(Value::as_str) else {
        return Err(format!("missing {key}"));
    };
    if val.is_empty() || val.contains(['\n', '\r', '\0']) {
        return Err(format!("invalid {key}"));
    }
    Ok(val.to_string())
}

fn opt_str(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|val| !val.is_empty() && !val.contains(['\n', '\r', '\0']))
        .map(str::to_string)
}

fn req_body(args: &Value, key: &str) -> Result<String, String> {
    let Some(val) = args.get(key).and_then(Value::as_str) else {
        return Err(format!("missing {key}"));
    };
    if val.is_empty() || val.len() > 8_192 || val.contains('\0') {
        return Err(format!("invalid {key}"));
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
        return Err(format!("invalid {key}"));
    };
    if val.len() > 8_192 || val.contains('\0') {
        return Err(format!("invalid {key}"));
    }
    let trimmed = val.trim();
    if trimmed.is_empty() {
        Ok(None)
    } else {
        Ok(Some(trimmed.to_string()))
    }
}

fn opt_bool(args: &Value, key: &str) -> Result<bool, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(val)) => Ok(*val),
        Some(_) => Err(format!("invalid {key}")),
    }
}
