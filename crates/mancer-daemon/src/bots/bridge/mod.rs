//! Protocol mapping, approval/takeover bridges, and real-time event forwarding for Coven bots.

use std::collections::HashMap;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex as StdMutex};

use coven::{BotStore, BotTurnEvent, TranscriptEntry, TranscriptRole, VmMode};
use coven_tools::{
    ApprovalDecision, ApprovalSink, BotHostCallbacks, TakeoverNotice, ToolApprovalRequest,
};
use mancer_lua::Runtime;
use mancer_protocol::{
    BotConfig, BotId, BotPresence, BotSummary, BotVmMode, Decision, LineRole, RequestSource,
    ServerNotice, ToolKind, TranscriptLine, TurnSource, cap,
};
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

use crate::server::Hub;
use crate::server::approvals::{ApprovalSpec, DEFAULT_APPROVAL_TTL, evaluate_approval_async};

mod event;

use event::clip_chars;
pub(super) use event::spawn_event_forwarder;

pub(super) fn to_coven_mode(mode: BotVmMode) -> VmMode {
    match mode {
        BotVmMode::Coding => VmMode::Coding,
        BotVmMode::Browser => VmMode::Browser,
        BotVmMode::Hybrid => VmMode::Hybrid,
    }
}

pub(super) fn from_coven_mode(mode: VmMode) -> BotVmMode {
    match mode {
        VmMode::Coding => BotVmMode::Coding,
        VmMode::Browser => BotVmMode::Browser,
        VmMode::Hybrid => BotVmMode::Hybrid,
    }
}

pub(super) fn to_coven_id(id: &BotId) -> Result<coven::BotId, String> {
    coven::BotId::new(id.as_str()).map_err(|err| err.to_string())
}

pub(super) fn from_coven_id(id: &coven::BotId) -> Option<BotId> {
    BotId::new(id.as_str()).ok()
}

pub(super) fn to_coven_spec(cfg: &BotConfig) -> Result<coven::BotSpec, String> {
    let id = to_coven_id(&cfg.id)?;
    let mut spec = coven::BotSpec::new(id, cfg.name.trim(), to_coven_mode(cfg.vm_mode));
    if !cfg.role_prompt.trim().is_empty() {
        spec = spec.with_system_prompt(cfg.role_prompt.trim());
    }
    if !cfg.model.trim().is_empty() {
        spec = spec.with_model(cfg.model.trim());
    }
    if !cfg.thinking.trim().is_empty() {
        spec.thinking = Some(cfg.thinking.trim().to_string());
    }
    if let Some(profile_id) = cfg
        .profile_id
        .as_deref()
        .map(str::trim)
        .filter(|val| !val.is_empty())
    {
        spec = spec.with_profile_id(profile_id);
    }
    if !cfg.credential_aliases.is_empty() {
        spec = spec.with_credential_aliases(cfg.credential_aliases.clone());
    }
    if let Some(project) = cfg
        .project
        .as_deref()
        .map(str::trim)
        .filter(|val| !val.is_empty())
    {
        spec = spec.with_worktree_path(PathBuf::from(project));
    }
    Ok(spec)
}

pub(super) fn lua_bot_spec(spec: &mancer_lua::BotSpec) -> Result<coven::BotSpec, String> {
    let cfg = BotConfig {
        id: BotId::new(spec.id.clone()).map_err(|_| "invalid bot id".to_string())?,
        name: spec.name.clone(),
        role_prompt: spec.role_prompt.clone(),
        vm_mode: spec.vm_mode,
        model: spec.model.clone(),
        thinking: spec.thinking.clone(),
        profile_id: spec.profile_id.clone(),
        credential_aliases: spec.credentials.clone(),
        project: spec.project.clone(),
    };
    to_coven_spec(&cfg)
}

pub(super) fn from_coven_presence(presence: &coven::BotPresence) -> BotPresence {
    match presence {
        coven::BotPresence::Idle => BotPresence::Idle,
        coven::BotPresence::Working => BotPresence::Working,
        coven::BotPresence::WaitingApproval => BotPresence::WaitingApproval,
        coven::BotPresence::HumanTakeover {
            reason, view_url, ..
        } => BotPresence::HumanTakeover {
            view_url: view_url.clone(),
            reason: reason.clone(),
        },
        coven::BotPresence::Sleeping { wake_unix, note } => BotPresence::Sleeping {
            wake_unix: *wake_unix,
            note: note.clone(),
        },
        coven::BotPresence::Errored { message } => BotPresence::Failed {
            error: message.clone(),
        },
    }
}

pub(super) fn from_coven_summary(summary: &coven::BotSummary) -> Option<BotSummary> {
    let id = from_coven_id(&summary.spec.id)?;
    let config = BotConfig {
        id,
        name: summary.spec.name.clone(),
        role_prompt: summary.spec.system_prompt.clone(),
        vm_mode: from_coven_mode(summary.spec.vm_mode),
        model: summary.spec.model.clone().unwrap_or_default(),
        thinking: summary.spec.thinking.clone().unwrap_or_default(),
        profile_id: summary.spec.profile_id.clone(),
        credential_aliases: summary.spec.credential_aliases.clone(),
        project: summary
            .spec
            .worktree_path
            .as_ref()
            .map(|p| p.display().to_string()),
    };
    Some(BotSummary {
        config,
        presence: from_coven_presence(&summary.presence),
    })
}

pub(super) fn map_entries_to_lines(entries: &[TranscriptEntry]) -> Vec<TranscriptLine> {
    entries
        .iter()
        .map(|entry| {
            let role = match entry.role {
                TranscriptRole::User => LineRole::User,
                TranscriptRole::Assistant => LineRole::Assistant,
                TranscriptRole::Tool => LineRole::Tool,
            };
            let text = match (&entry.tool_name, entry.role) {
                (Some(tool), TranscriptRole::Tool) => {
                    if entry.content.is_empty() {
                        tool.clone()
                    } else {
                        format!("{tool}: {}", entry.content)
                    }
                }
                _ => entry.content.clone(),
            };
            TranscriptLine { role, text }
        })
        .collect()
}

pub(super) fn tool_kind_for_bot(tool_name: &str) -> ToolKind {
    match tool_name {
        "vm_read" | "vm_ls" | "vm_grep" => ToolKind::Read,
        "vm_write" | "vm_apply_patch" => ToolKind::Edit,
        "web_search" | "fetch" | "agentic_crawl" => ToolKind::Fetch,
        _ => ToolKind::Execute,
    }
}

pub(super) struct BotApprovalBridge {
    pub(super) bot_id: Option<BotId>,
    pub(super) thread_id: String,
    pub(super) active_threads: Arc<StdMutex<HashMap<String, (BotId, String)>>>,
    pub(super) lua: Arc<Runtime>,
    pub(super) hub: Arc<Hub>,
    pub(super) folder: PathBuf,
}

impl ApprovalSink for BotApprovalBridge {
    fn request_approval<'life0, 'async_trait>(
        &'life0 self,
        req: ToolApprovalRequest,
    ) -> Pin<Box<dyn Future<Output = Result<ApprovalDecision, String>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            let source = if let Some(bot_id) = &self.bot_id {
                RequestSource::Bot {
                    bot_id: bot_id.clone(),
                    thread_id: self.thread_id.clone(),
                }
            } else {
                let fallback = self
                    .active_threads
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner())
                    .values()
                    .next()
                    .cloned();
                match fallback {
                    Some((bot_id, thread_id)) => RequestSource::Bot { bot_id, thread_id },
                    None => RequestSource::Mcp {
                        caller: "bot-wake".to_string(),
                    },
                }
            };
            let requires_human = req.requires_human
                || coven::is_allow_always_forbidden(&req.tool_name, &req.resource);
            let title = if req.title.trim().is_empty() {
                req.tool_name.clone()
            } else {
                req.title
            };
            let spec = ApprovalSpec {
                source,
                kind: tool_kind_for_bot(&req.tool_name),
                title,
                command: req.command,
                path: req.path,
                project: Some(self.folder.display().to_string()),
                resource: Some(req.resource),
                input: req.input_json,
                requires_human,
            };
            let decision = evaluate_approval_async(&self.lua, &self.hub, &self.folder, spec).await;
            match decision {
                Decision::Allow => Ok(ApprovalDecision::Allow),
                Decision::AllowAlways if !requires_human => Ok(ApprovalDecision::AllowAlways),
                Decision::AllowAlways => Ok(ApprovalDecision::Allow),
                Decision::Deny => Ok(ApprovalDecision::Deny),
            }
        })
    }
}

pub(super) struct BotCallbacksBridge {
    pub(super) bot_id: BotId,
    pub(super) thread_id: String,
    pub(super) hub: Arc<Hub>,
    pub(super) folder: PathBuf,
}

impl BotHostCallbacks for BotCallbacksBridge {
    fn on_takeover_requested<'life0, 'async_trait>(
        &'life0 self,
        _notice: TakeoverNotice,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        // `RosterHostCallbacks` already updates presence and broadcasts `BotTurnEvent::TakeoverRequested`,
        // which `spawn_event_forwarder` forwards to `Hub` as `ServerNotice::TakeoverRequested`.
        Box::pin(async {})
    }

    fn wait_takeover_released<'life0, 'async_trait>(
        &'life0 self,
        cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        // Wait only on `cancel` so `VmLeaseManager::wait_for_takeover_release` resolves on `bot/release_takeover`.
        Box::pin(async move {
            cancel.cancelled().await;
            Err("turn cancelled while waiting for human takeover release".to_string())
        })
    }

    fn ask_user<'life0, 'async_trait>(
        &'life0 self,
        question: String,
        options: Vec<String>,
    ) -> Pin<Box<dyn Future<Output = Result<String, String>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            let input = if options.is_empty() {
                question.clone()
            } else {
                format!("{question}\nOptions: {}", options.join(", "))
            };
            let spec = ApprovalSpec {
                source: RequestSource::Bot {
                    bot_id: self.bot_id.clone(),
                    thread_id: self.thread_id.clone(),
                },
                kind: ToolKind::Read,
                title: format!("Question: {}", clip_chars(&question, 400)),
                command: None,
                path: None,
                project: Some(self.folder.display().to_string()),
                resource: None,
                input,
                requires_human: true,
            };
            match self
                .hub
                .request_approval_async(spec, Some(DEFAULT_APPROVAL_TTL), Decision::Deny)
                .await
            {
                Decision::Allow | Decision::AllowAlways => Ok(options
                    .first()
                    .cloned()
                    .unwrap_or_else(|| "confirmed".to_string())),
                Decision::Deny => Err("declined by user".to_string()),
            }
        })
    }
}
