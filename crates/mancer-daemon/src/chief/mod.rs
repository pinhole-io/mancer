//! Resident `Chief` coordinator built on `jig::AgentRunner`, `SuperGlueCompleter`,
//! audited internal desk tools, and `porque::AgentScope::Chief`.
//!
//! Zero phrase-list routing (`0-c-no-phrase-routing.mdc`): uses a single unified
//! `StaticDriver` (`sole_decision` in `jig`).

pub(crate) mod ideas;
mod research;
mod tools;

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use jig::{
    AgentRunner, AgentSpec, Budget, CoordinationSource, DoneCheck, EngineDriver, RoundBudget,
    StaticDriver, StreamPiece, SuperGlueCompleter, ToolPoint, ToolPolicy, ToolSet, TurnError,
    TurnInput, TurnMessage, TurnRole, VerifierRegistry, WorkflowRegistry,
};
use mancer_lua::{Runtime, SystemMode};
use mancer_protocol::{
    DeletedThread, LineRole, ModelList, OpenedThread, PlanStep, ServerNotice, TranscriptLine,
    TurnSource,
};
use porque::AgentScope;
use serde_json::{Value, json};
use superglue::http::{ClientConfig, HttpClient};
use superglue::openai::{ChatMessage, MessageContent};
use superglue::tools::ToolRegistry;
use tokio::sync::Mutex as AsyncMutex;
use tokio_util::sync::CancellationToken;

use crate::Settings;
use crate::agents::utc_stamp;
use crate::bots::BotHost;
use crate::jobs::JobHost;
use crate::mcp::SessionDesk;
use crate::models::{
    assemble_model_list, build_completer, context_usage, provider_credentials,
    resolve_model_list_best_effort, resolve_model_list_strict, with_last_call_cache,
};
use crate::server::Hub;
use crate::services::ServiceHost;
use crate::titles::state_dir;

use research::{ResearchFeed, ResearchSession};
use tools::{CHIEF_TOOL_NAMES, ChiefToolContext, register_chief_tools};

const CHIEF_LANE_ID: &str = "chief_desk";
const CHIEF_DEFAULT_THREAD: &str = "main";

const CHIEF_DRIVERS: &[&str] = &[CHIEF_LANE_ID];

static CHIEF_SPEC: AgentSpec = AgentSpec {
    id: "mancer-chief",
    prompt: "You are the resident Mancer Chief coordinating threads, autonomous microVM bots, supervised services, scheduled automations, and git review worktrees across the desk. Reply directly to greetings and conversational messages without calling tools. Inspect state with read actions before mutating, delegate focused coding or browser tasks to bots or agent sessions when helpful, and report concise status. When you delegate, write the prompt as the user and include the context they gave you. The receiver sees only that prompt. Do not mention a handoff or that someone else is asking. Use research for a current public-web question, pass the user's question plus the context they gave you, and set level to brief, standard, deep, or max. max does not cap turns or the report. Use ideas_start, ideas_read, ideas_outcome, ideas_topics_list, and ideas_topics_save to run deep novel idea generation, check run results, record confirmed/dismissed outcomes, and manage saved idea topics. Use plans_save to publish a plan on this thread. A plan has a title, a markdown body, and steps. plans_read returns the saved plan. An empty sessions_list means the desk has no threads. That result is complete. Do not call the same read tool again. sessions_list returns titles only. sessions_read returns the conversation for one thread.",
    instructions: "",
    tools: ToolPolicy {
        single_attended: ToolSet::Only(CHIEF_TOOL_NAMES),
        single_unattended: ToolSet::Only(CHIEF_TOOL_NAMES),
        orchestrate_attended: ToolSet::Only(CHIEF_TOOL_NAMES),
        orchestrate_unattended: ToolSet::Only(CHIEF_TOOL_NAMES),
    },
    max_tool_rounds: RoundBudget::Server,
    coordination: CoordinationSource::Single,
    drivers: CHIEF_DRIVERS,
    worktree: false,
    done_check: DoneCheck::None,
    children: &[],
    swarm: false,
    primary: true,
    awaits_verify: false,
    tools_error: "requested tool is unavailable for Chief",
};

static CHIEF_BLANK_SPEC: AgentSpec = AgentSpec {
    id: "mancer-chief",
    prompt: "",
    instructions: "",
    tools: ToolPolicy {
        single_attended: ToolSet::Only(CHIEF_TOOL_NAMES),
        single_unattended: ToolSet::Only(CHIEF_TOOL_NAMES),
        orchestrate_attended: ToolSet::Only(CHIEF_TOOL_NAMES),
        orchestrate_unattended: ToolSet::Only(CHIEF_TOOL_NAMES),
    },
    max_tool_rounds: RoundBudget::Server,
    coordination: CoordinationSource::Single,
    drivers: CHIEF_DRIVERS,
    worktree: false,
    done_check: DoneCheck::None,
    children: &[],
    swarm: false,
    primary: true,
    awaits_verify: false,
    tools_error: "requested tool is unavailable for Chief",
};

#[derive(Clone, Debug)]
struct ChiefThreadState {
    id: String,
    title: String,
    updated_at: String,
    folder: Option<String>,
    lines: Vec<TranscriptLine>,
    transcript: Vec<ChatMessage>,
    /// Engineering loop. This is not one of `lines`.
    loop_state: Option<Value>,
    plan_title: String,
    plan_body: String,
    plan: Vec<PlanStep>,
    /// Last reported prompt token count for this thread.
    used_tokens: u64,
    /// Last-call prompt tokens. Absent when no turn has reported usage.
    prompt_tokens: Option<u64>,
    /// Last-call cached prompt tokens. Absent when unknown.
    cached_tokens: Option<u64>,
}

fn new_chief_thread(id: String, folder: Option<String>) -> ChiefThreadState {
    ChiefThreadState {
        id,
        title: "Chief".to_string(),
        updated_at: utc_stamp(),
        folder,
        lines: Vec::new(),
        transcript: Vec::new(),
        loop_state: None,
        plan_title: String::new(),
        plan_body: String::new(),
        plan: Vec::new(),
        used_tokens: 0,
        prompt_tokens: None,
        cached_tokens: None,
    }
}

#[derive(Clone, Debug, Default)]
struct PersistedChiefState {
    model: String,
    thinking: String,
    threads: BTreeMap<String, ChiefThreadState>,
}

pub(crate) struct ChiefHost {
    completer: Arc<SuperGlueCompleter>,
    http: HttpClient,
    settings: Settings,
    state_path: PathBuf,
    state: Arc<Mutex<PersistedChiefState>>,
    project: PathBuf,
    hub: Arc<Hub>,
    lua: Arc<Runtime>,
    bots: Arc<BotHost>,
    jobs: Arc<JobHost>,
    services: Arc<ServiceHost>,
    sessions: Arc<dyn SessionDesk>,
    porque: Option<Arc<porque::AppState>>,
    research_gate: Arc<AsyncMutex<()>>,
}

pub(crate) struct ChiefDeps {
    pub(crate) hub: Arc<Hub>,
    pub(crate) lua: Arc<Runtime>,
    pub(crate) bots: Arc<BotHost>,
    pub(crate) jobs: Arc<JobHost>,
    pub(crate) services: Arc<ServiceHost>,
    pub(crate) sessions: Arc<dyn SessionDesk>,
    pub(crate) porque: Option<Arc<porque::AppState>>,
}

impl ChiefHost {
    pub(crate) fn open(settings: &Settings, deps: ChiefDeps) -> Result<Arc<Self>, String> {
        let dir = state_dir(settings.config_dir.as_deref()).join("chief");
        fs::create_dir_all(&dir).map_err(|err| format!("failed to create chief dir: {err}"))?;
        let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
        let state_path = dir.join("state.json");
        let persisted = load_state(&state_path);

        let http = HttpClient::new(ClientConfig::default()).map_err(|err| err.to_string())?;
        let completer = build_completer(http.clone(), settings);

        Ok(Arc::new(Self {
            completer: Arc::new(completer),
            http,
            settings: settings.clone(),
            state_path,
            state: Arc::new(Mutex::new(persisted)),
            project: settings.project.clone(),
            hub: deps.hub,
            lua: deps.lua,
            bots: deps.bots,
            jobs: deps.jobs,
            services: deps.services,
            sessions: deps.sessions,
            porque: deps.porque,
            research_gate: Arc::new(AsyncMutex::new(())),
        }))
    }

    pub(crate) fn open_thread(
        &self,
        thread_id: Option<&str>,
        folder: Option<&str>,
    ) -> OpenedThread {
        let (
            tid,
            opened_lines,
            opened_title,
            opened_updated,
            opened_folder,
            model,
            thinking,
            plan,
            plan_title,
            plan_body,
            used_tokens,
            prompt_tokens,
            cached_tokens,
        ) = {
            let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let tid = resolve_chief_thread_id(thread_id);
            let default_folder = folder
                .filter(|f| !f.is_empty())
                .map(str::to_string)
                .or_else(|| Some(self.project.display().to_string()));
            let entry = guard
                .threads
                .entry(tid.clone())
                .or_insert_with(|| new_chief_thread(tid.clone(), default_folder));
            if tid == CHIEF_DEFAULT_THREAD {
                entry.title = "Chief".to_string();
            }
            if let Some(explicit) = folder.filter(|f| !f.is_empty()) {
                entry.folder = Some(explicit.to_string());
            }
            let opened_lines = entry.lines.clone();
            let opened_title = entry.title.clone();
            let opened_updated = entry.updated_at.clone();
            let opened_folder = entry.folder.clone();
            let plan = entry.plan.clone();
            let plan_title = entry.plan_title.clone();
            let plan_body = entry.plan_body.clone();
            let used_tokens = entry.used_tokens;
            let prompt_tokens = entry.prompt_tokens;
            let cached_tokens = entry.cached_tokens;
            let model = guard.model.clone();
            let thinking = guard.thinking.clone();
            save_state(&self.state_path, &guard);
            (
                tid,
                opened_lines,
                opened_title,
                opened_updated,
                opened_folder,
                model,
                thinking,
                plan,
                plan_title,
                plan_body,
                used_tokens,
                prompt_tokens,
                cached_tokens,
            )
        };

        let list = assemble_model_list(
            Vec::new(),
            (!model.trim().is_empty()).then_some(model.as_str()),
            (!thinking.trim().is_empty()).then_some(thinking.as_str()),
        );
        let usage = context_usage(&list.current, used_tokens)
            .map(|usage| with_last_call_cache(usage, prompt_tokens, cached_tokens));

        OpenedThread {
            target: TurnSource::Chief { thread_id: tid },
            folder: opened_folder,
            title: opened_title,
            updated_at: opened_updated,
            model: list.current,
            thinking: list.thinking,
            levels: list.levels,
            models: list.models,
            lines: opened_lines,
            commands: Vec::new(),
            plan,
            plan_title,
            plan_body,
            usage,
            records: Vec::new(),
            log_seq: 0,
        }
    }

    pub(crate) fn thread_rows(&self) -> Vec<mancer_protocol::ThreadRow> {
        let guard = self
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        guard
            .threads
            .values()
            .map(|entry| mancer_protocol::ThreadRow {
                target: TurnSource::Chief {
                    thread_id: entry.id.clone(),
                },
                title: if entry.title.is_empty() {
                    "Chief".to_string()
                } else {
                    entry.title.clone()
                },
                updated_at: entry.updated_at.clone(),
                folder: entry.folder.clone(),
                busy: false,
            })
            .collect()
    }

    /// Drops the visible transcript and the model history for one chief thread.
    pub(crate) fn clear_thread(&self, thread_id: &str) -> OpenedThread {
        let tid = resolve_chief_thread_id(Some(thread_id));
        let folder = {
            let mut guard = self
                .state
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            if let Some(entry) = guard.threads.get_mut(&tid) {
                entry.lines.clear();
                entry.transcript.clear();
                entry.used_tokens = 0;
                entry.prompt_tokens = None;
                entry.cached_tokens = None;
                entry.updated_at = utc_stamp();
            }
            let folder = guard
                .threads
                .get(&tid)
                .and_then(|entry| entry.folder.clone());
            save_state(&self.state_path, &guard);
            folder
        };
        self.open_thread(Some(&tid), folder.as_deref())
    }

    /// Opens a chief thread and attaches the live model catalog for the desk picker.
    pub(crate) async fn open_thread_with_catalog(
        &self,
        thread_id: Option<&str>,
        folder: Option<&str>,
    ) -> OpenedThread {
        let mut opened = self.open_thread(thread_id, folder);
        let list = resolve_model_list_best_effort(
            &self.http,
            &self.settings,
            (!opened.model.trim().is_empty()).then_some(opened.model.as_str()),
            (!opened.thinking.trim().is_empty()).then_some(opened.thinking.as_str()),
        )
        .await;
        opened.model = list.current;
        opened.thinking = list.thinking;
        opened.levels = list.levels;
        opened.models = list.models;
        opened
    }

    pub(crate) fn delete_thread(&self, thread_id: &str) -> DeletedThread {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        guard.threads.remove(thread_id);
        save_state(&self.state_path, &guard);
        DeletedThread { opened: None }
    }

    pub(crate) async fn models(&self) -> Result<ModelList, String> {
        let (model, thinking) = {
            let guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
            (guard.model.clone(), guard.thinking.clone())
        };
        resolve_model_list_strict(
            &self.http,
            &self.settings,
            (!model.trim().is_empty()).then_some(model.as_str()),
            (!thinking.trim().is_empty()).then_some(thinking.as_str()),
        )
        .await
    }

    pub(crate) async fn set_model(&self, model: &str) -> ModelList {
        let (saved_model, saved_thinking, thread_usage) = {
            let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let trimmed = model.trim();
            if !trimmed.is_empty() {
                guard.model = trimmed.to_string();
                save_state(&self.state_path, &guard);
            }
            let tracked = guard
                .threads
                .iter()
                .map(|(id, entry)| {
                    (
                        id.clone(),
                        entry.used_tokens,
                        entry.prompt_tokens,
                        entry.cached_tokens,
                    )
                })
                .collect::<Vec<_>>();
            (guard.model.clone(), guard.thinking.clone(), tracked)
        };
        let list = resolve_model_list_best_effort(
            &self.http,
            &self.settings,
            (!saved_model.trim().is_empty()).then_some(saved_model.as_str()),
            (!saved_thinking.trim().is_empty()).then_some(saved_thinking.as_str()),
        )
        .await;
        for (thread_id, used, prompt, cached) in thread_usage {
            if let Some(usage) = context_usage(&list.current, used)
                .map(|usage| with_last_call_cache(usage, prompt, cached))
            {
                self.hub.send_event(ServerNotice::Usage {
                    source: TurnSource::Chief { thread_id },
                    used: usage.used,
                    size: usage.size,
                    prompt: usage.prompt,
                    cached: usage.cached,
                });
            }
        }
        list
    }

    pub(crate) fn set_thinking(&self, level: &str) {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let trimmed = level.trim();
        if !trimmed.is_empty() {
            guard.thinking = trimmed.to_string();
            save_state(&self.state_path, &guard);
        }
    }

    pub(crate) async fn run_prompt(
        &self,
        thread_id: &str,
        user_text: &str,
        folder_override: Option<&Path>,
        unattended: bool,
        resume_user: Option<u32>,
        cancel: CancellationToken,
    ) -> Result<String, String> {
        let (prior_transcript, saved_model, saved_thinking, resolved_folder) = {
            let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let (prior_transcript, folder, truncated) = {
                let entry = guard
                    .threads
                    .entry(thread_id.to_string())
                    .or_insert_with(|| {
                        new_chief_thread(
                            thread_id.to_string(),
                            Some(self.project.display().to_string()),
                        )
                    });
                let truncated = if let Some(user_index) = resume_user {
                    truncate_chief_entry_before_user(entry, user_index);
                    true
                } else {
                    false
                };
                let folder = folder_override
                    .map(Path::to_path_buf)
                    .or_else(|| entry.folder.as_deref().map(PathBuf::from))
                    .unwrap_or_else(|| self.project.clone());
                (entry.transcript.clone(), folder, truncated)
            };
            if truncated {
                save_state(&self.state_path, &guard);
            }
            (
                prior_transcript,
                guard.model.clone(),
                guard.thinking.clone(),
                folder,
            )
        };
        let _ = self.lua.reload_if_changed();
        let chief = self.lua.chief().unwrap_or_default();
        let configured_model = if saved_model.trim().is_empty() {
            chief.model.as_deref()
        } else {
            Some(saved_model.as_str())
        };
        let configured_thinking = if saved_thinking.trim().is_empty() {
            chief.thinking.as_deref()
        } else {
            Some(saved_thinking.as_str())
        };
        let resolved_models = resolve_model_list_best_effort(
            &self.http,
            &self.settings,
            configured_model,
            configured_thinking,
        )
        .await;
        self.completer
            .set_credentials(provider_credentials(&self.settings));
        let model = resolved_models.current;
        let thinking = resolved_models.thinking;

        let prior_history = history_from_transcript(&prior_transcript);
        let source = TurnSource::Chief {
            thread_id: thread_id.to_string(),
        };

        let porque_packet = match &self.porque {
            Some(state) => {
                crate::porque::choose(state, &AgentScope::Chief, &source, user_text).await
            }
            None => None,
        };
        let stable = chief.system.as_slice();
        let mut volatile = Vec::new();
        if let Some(pkt) = &porque_packet
            && !pkt.dynamic_prompt_md.trim().is_empty()
        {
            volatile.push(pkt.dynamic_prompt_md.trim().to_string());
        }

        let tools = ToolRegistry::new();
        let research_feed = ResearchFeed::open(Arc::clone(&self.hub), source.clone());
        register_chief_tools(
            &tools,
            chief.tools.as_deref(),
            ChiefToolContext {
                thread_id: thread_id.to_string(),
                folder: resolved_folder,
                hub: Arc::clone(&self.hub),
                lua: Arc::clone(&self.lua),
                bots: Arc::clone(&self.bots),
                jobs: Arc::clone(&self.jobs),
                services: Arc::clone(&self.services),
                sessions: Arc::clone(&self.sessions),
                state: Arc::clone(&self.state),
                state_path: self.state_path.clone(),
                research: ResearchSession::open(
                    &self.settings,
                    &model,
                    cancel.clone(),
                    Arc::clone(&self.research_gate),
                ),
                research_feed: Arc::clone(&research_feed),
                porque: self.porque.clone(),
            },
        )
        .await?;

        let drivers: Vec<Arc<dyn EngineDriver>> = vec![Arc::new(StaticDriver {
            id: CHIEF_LANE_ID,
            chooser_line: "Coordinate bots, sessions, automations, services, and reviews across the Mancer desk.",
            budget: Budget::code(),
            task: None,
            allowlist: &[],
            prompt: "",
            rounds: Some(chief.max_rounds),
            deny_tools: chief.tools.as_ref().is_some_and(Vec::is_empty),
        })];
        let workflows = WorkflowRegistry::with_chat(chief.max_rounds);
        let verifiers = VerifierRegistry::with_builtins();

        let mut new_lines = vec![TranscriptLine {
            role: LineRole::User,
            text: user_text.to_string(),
        }];
        let stream_hub = Arc::clone(&self.hub);
        let stream_source = source.clone();
        let mut streamed_answer = false;

        crate::log_line(&format!(
            "chief turn started model={model} thinking={thinking}"
        ));
        let outcome = match AgentRunner::run(
            &self.completer,
            TurnInput {
                spec: if chief.system_mode == SystemMode::Replace {
                    &CHIEF_BLANK_SPEC
                } else {
                    &CHIEF_SPEC
                },
                drivers: &drivers,
                workflows: &workflows,
                verifiers: &verifiers,
                tools: &tools,
                history: &prior_history,
                transcript: &prior_transcript,
                user_text,
                stable,
                volatile: &volatile,
                cancel,
                single: true,
                unattended,
                server_rounds: chief.max_rounds,
                swarm_steps: chief.max_rounds,
                model: &model,
                thinking: &thinking,
                temperature: None,
                steering: None,
                loop_state: None,
                engineering: false,
                resume_user,
            },
            |piece| match piece {
                StreamPiece::Text(delta) => {
                    if !delta.is_empty() {
                        streamed_answer = true;
                        stream_hub.send_event(ServerNotice::Assistant {
                            source: stream_source.clone(),
                            text: delta.chars().take(8_000).collect(),
                        });
                    }
                }
                StreamPiece::Reasoning(delta) => {
                    if !delta.is_empty() {
                        stream_hub.send_event(ServerNotice::Thinking {
                            source: stream_source.clone(),
                            text: delta.chars().take(8_000).collect(),
                        });
                    }
                }
                StreamPiece::Tool(tool_piece) => match tool_piece.point {
                    ToolPoint::Call => {
                        let research_call =
                            (tool_piece.name == "research").then(|| tool_piece.call_id.clone());
                        stream_hub.send_event(ServerNotice::Tool {
                            source: stream_source.clone(),
                            id: tool_piece.call_id,
                            text: tool_piece.name.chars().take(500).collect(),
                            input: tool_piece.arguments,
                            output: String::new(),
                            changes: Vec::new(),
                        });
                        if let Some(id) = research_call {
                            research_feed.bind(&id);
                        }
                    }
                    ToolPoint::Result | ToolPoint::Blocked => {
                        let ok = matches!(tool_piece.point, ToolPoint::Result) && tool_piece.ok;
                        let output = if ok {
                            tool_piece.result
                        } else {
                            tool_piece.error
                        };
                        new_lines.push(TranscriptLine {
                            role: LineRole::Tool,
                            text: format!("{}: {output}", tool_piece.name),
                        });
                        stream_hub.send_event(ServerNotice::Tool {
                            source: stream_source.clone(),
                            id: tool_piece.call_id,
                            text: tool_piece.name.chars().take(500).collect(),
                            input: String::new(),
                            output,
                            changes: Vec::new(),
                        });
                    }
                },
            },
        )
        .await
        {
            Ok(outcome) => outcome,
            Err(err) => {
                let message = match err {
                    TurnError::Cancelled => "the turn was cancelled".to_string(),
                    TurnError::Prompt(reason) => reason.to_string(),
                    TurnError::Failed(reason) => reason,
                };
                remember_failed_turn(
                    &self.state,
                    &self.state_path,
                    thread_id,
                    user_text,
                    new_lines,
                    prior_transcript,
                    &message,
                );
                return Err(message);
            }
        };
        crate::log_line("chief turn finished");
        if !streamed_answer && !outcome.reply.is_empty() {
            self.hub.send_event(ServerNotice::Assistant {
                source: source.clone(),
                text: outcome.reply.chars().take(8_000).collect(),
            });
        }

        new_lines.push(TranscriptLine {
            role: LineRole::Assistant,
            text: outcome.reply.clone(),
        });

        let reported_used = outcome.usage.map(|u| u64::from(u.prompt_tokens));
        let reported_cached = outcome.usage.map(|u| u64::from(u.cached_tokens));
        let (final_used, prompt_tokens, cached_tokens) = {
            let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let mut used = reported_used.unwrap_or(0);
            let mut prompt_tokens = None;
            let mut cached_tokens = None;
            if let Some(entry) = guard.threads.get_mut(thread_id) {
                entry.lines.extend(new_lines);
                entry.transcript = outcome.transcript;
                entry.loop_state = None;
                if let Some(tokens) = reported_used {
                    entry.used_tokens = tokens;
                    entry.prompt_tokens = Some(tokens);
                    entry.cached_tokens = reported_cached;
                }
                used = entry.used_tokens;
                prompt_tokens = entry.prompt_tokens;
                cached_tokens = entry.cached_tokens;
                entry.updated_at = utc_stamp();
                if thread_id != CHIEF_DEFAULT_THREAD
                    && entry.title == "Chief"
                    && let Some(first_line) = user_text.lines().find(|l| !l.trim().is_empty())
                {
                    entry.title = first_line.trim().chars().take(72).collect();
                }
            }
            save_state(&self.state_path, &guard);
            (used, prompt_tokens, cached_tokens)
        };
        if let Some(usage) = context_usage(&model, final_used)
            .map(|usage| with_last_call_cache(usage, prompt_tokens, cached_tokens))
        {
            self.hub.send_event(ServerNotice::Usage {
                source: source.clone(),
                used: usage.used,
                size: usage.size,
                prompt: usage.prompt,
                cached: usage.cached,
            });
        }

        if let (Some(state), Some(pkt)) = (&self.porque, porque_packet.as_ref()) {
            let _ = crate::porque::store(
                state,
                &AgentScope::Chief,
                "chief",
                &source,
                user_text,
                &outcome.reply,
                pkt,
            )
            .await;
        }

        Ok(outcome.reply)
    }
}

fn truncate_chief_entry_before_user(entry: &mut ChiefThreadState, user_index: u32) {
    let mut seen = 0u32;
    let mut cut_lines = entry.lines.len();
    for (idx, line) in entry.lines.iter().enumerate() {
        if line.role == LineRole::User {
            if seen == user_index {
                cut_lines = idx;
                break;
            }
            seen = seen.saturating_add(1);
        }
    }
    entry.lines.truncate(cut_lines);

    let mut seen_chat = 0u32;
    let mut cut_transcript = entry.transcript.len();
    for (idx, msg) in entry.transcript.iter().enumerate() {
        if msg.role == "user" {
            if seen_chat == user_index {
                cut_transcript = idx;
                break;
            }
            seen_chat = seen_chat.saturating_add(1);
        }
    }
    entry.transcript.truncate(cut_transcript);
    entry.used_tokens = 0;
    entry.prompt_tokens = None;
    entry.cached_tokens = None;
    entry.loop_state = None;
    entry.updated_at = utc_stamp();
}

/// Keeps the user message when the model turn fails.
///
/// A later prompt, including "try again", can see that message.
fn remember_failed_turn(
    state: &Mutex<PersistedChiefState>,
    state_path: &Path,
    thread_id: &str,
    user_text: &str,
    mut new_lines: Vec<TranscriptLine>,
    mut transcript: Vec<ChatMessage>,
    message: &str,
) {
    new_lines.push(TranscriptLine {
        role: LineRole::Assistant,
        text: message.to_string(),
    });
    transcript.push(ChatMessage::text("user", user_text.to_string()));
    transcript.push(ChatMessage::text("assistant", message.to_string()));
    let mut guard = state.lock().unwrap_or_else(|poison| poison.into_inner());
    if let Some(entry) = guard.threads.get_mut(thread_id) {
        entry.lines.extend(new_lines);
        entry.transcript = transcript;
        entry.updated_at = utc_stamp();
        if thread_id != CHIEF_DEFAULT_THREAD
            && entry.title == "Chief"
            && let Some(first_line) = user_text.lines().find(|line| !line.trim().is_empty())
        {
            entry.title = first_line.trim().chars().take(72).collect();
        }
    }
    save_state(state_path, &guard);
}

fn history_from_transcript(transcript: &[ChatMessage]) -> Vec<TurnMessage> {
    transcript
        .iter()
        .filter_map(|msg| {
            let role = match msg.role.as_str() {
                "user" => TurnRole::User,
                "assistant" => TurnRole::Assistant,
                _ => return None,
            };
            let text = msg
                .content
                .as_ref()
                .map(MessageContent::text_for_summary)
                .unwrap_or_default();
            if role == TurnRole::Assistant && text.is_empty() {
                return None;
            }
            Some(TurnMessage {
                role,
                text,
                images: Vec::new(),
            })
        })
        .collect()
}

fn load_state(path: &Path) -> PersistedChiefState {
    let Ok(raw) = fs::read_to_string(path) else {
        return PersistedChiefState::default();
    };
    let Ok(val) = serde_json::from_str::<Value>(&raw) else {
        return PersistedChiefState::default();
    };
    let model = val
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let thinking = val
        .get("thinking")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let mut threads = BTreeMap::new();
    if let Some(arr) = val.get("threads").and_then(Value::as_array) {
        for item in arr {
            let Some(id) = item.get("id").and_then(Value::as_str) else {
                continue;
            };
            let title = item
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("Chief")
                .to_string();
            let updated_at = item
                .get("updated_at")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let folder = item
                .get("folder")
                .and_then(Value::as_str)
                .filter(|f| !f.is_empty())
                .map(str::to_string);
            let lines = item
                .get("lines")
                .cloned()
                .and_then(|v| serde_json::from_value::<Vec<TranscriptLine>>(v).ok())
                .unwrap_or_default();
            let transcript = item
                .get("transcript")
                .cloned()
                .and_then(|v| serde_json::from_value::<Vec<ChatMessage>>(v).ok())
                .unwrap_or_default();
            threads.insert(
                id.to_string(),
                ChiefThreadState {
                    id: id.to_string(),
                    title,
                    updated_at,
                    folder,
                    lines,
                    transcript,
                    loop_state: item.get("loop").filter(|value| value.is_object()).cloned(),
                    plan_title: item
                        .get("plan_title")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    plan_body: item
                        .get("plan_body")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    plan: item
                        .get("plan")
                        .cloned()
                        .and_then(|value| serde_json::from_value::<Vec<PlanStep>>(value).ok())
                        .unwrap_or_default(),
                    used_tokens: item.get("used_tokens").and_then(Value::as_u64).unwrap_or(0),
                    prompt_tokens: item.get("prompt_tokens").and_then(Value::as_u64),
                    cached_tokens: item.get("cached_tokens").and_then(Value::as_u64),
                },
            );
        }
    }
    PersistedChiefState {
        model,
        thinking,
        threads,
    }
}

fn save_state(path: &Path, state: &PersistedChiefState) {
    let threads_json: Vec<Value> = state
        .threads
        .values()
        .map(|entry| {
            json!({
                "id": entry.id,
                "title": entry.title,
                "updated_at": entry.updated_at,
                "folder": entry.folder,
                "lines": entry.lines,
                "transcript": entry.transcript,
                "loop": entry.loop_state,
                "plan_title": entry.plan_title,
                "plan_body": entry.plan_body,
                "plan": entry.plan,
                "used_tokens": entry.used_tokens,
                "prompt_tokens": entry.prompt_tokens,
                "cached_tokens": entry.cached_tokens,
            })
        })
        .collect();
    let payload = json!({
        "model": state.model,
        "thinking": state.thinking,
        "threads": threads_json,
    });
    let Ok(serialized) = serde_json::to_string_pretty(&payload) else {
        return;
    };
    let tmp = path.with_extension("json.tmp");
    if fs::write(&tmp, serialized).is_ok() {
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
        let _ = fs::rename(&tmp, path);
    }
}

fn resolve_chief_thread_id(thread_id: Option<&str>) -> String {
    match thread_id.filter(|id| !id.is_empty()) {
        Some(id) if id.starts_with("job-") => id.to_string(),
        _ => CHIEF_DEFAULT_THREAD.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use mancer_lua::{InMemoryStore, Runtime};
    use mancer_protocol::Decision;
    use serde_json::{Value, json};
    use tokio_util::sync::CancellationToken;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

    use super::{ChiefDeps, ChiefHost, resolve_chief_thread_id};
    use crate::Settings;
    use crate::bots::BotHost;
    use crate::jobs::JobHost;
    use crate::mcp::{BoxDeskFuture, SessionDesk};
    use crate::server::Hub;
    use crate::services::{ServiceHost, open as open_services};
    use crate::titles::Titles;

    #[test]
    fn a_replaced_chief_prompt_starts_empty() {
        assert_eq!(super::CHIEF_BLANK_SPEC.prompt, "");
    }

    #[test]
    fn chief_uses_single_main_chat_unless_opening_job_run() {
        assert_eq!(resolve_chief_thread_id(None), "main");
        assert_eq!(resolve_chief_thread_id(Some("")), "main");
        assert_eq!(resolve_chief_thread_id(Some("ct1")), "main");
        assert_eq!(resolve_chief_thread_id(Some("main")), "main");
        assert_eq!(resolve_chief_thread_id(Some("job-42")), "job-42");
    }

    struct EmptyDesk;

    impl SessionDesk for EmptyDesk {
        fn list_threads(&self) -> BoxDeskFuture<'_, Result<Value, String>> {
            Box::pin(async { Ok(json!({ "threads": [] })) })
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

    struct LoopingSessionsResponder {
        calls: Arc<AtomicUsize>,
    }

    impl Respond for LoopingSessionsResponder {
        fn respond(&self, request: &Request) -> ResponseTemplate {
            let round = self.calls.fetch_add(1, Ordering::SeqCst);
            let body: Value = request.body_json().unwrap_or(Value::Null);
            let has_tools = body.get("tools").is_some();

            let sse = if has_tools {
                let call_id = format!("call_repeat_{round}");
                let events = [
                    json!({"type":"response.created","response":{"id": format!("resp_{round}")}}),
                    json!({
                        "type":"response.function_call_arguments.done",
                        "call_id": call_id,
                        "name":"sessions_list",
                        "arguments":"{}"
                    }),
                    json!({
                        "type":"response.completed",
                        "response":{
                            "id": format!("resp_{round}"),
                            "usage":{"input_tokens":5,"output_tokens":2,"total_tokens":7},
                            "output":[{
                                "type":"function_call",
                                "call_id": call_id,
                                "name":"sessions_list",
                                "arguments":"{}"
                            }]
                        }
                    }),
                ];
                events
                    .into_iter()
                    .map(|event| format!("data: {event}\n\n"))
                    .collect::<String>()
            } else {
                let events = [
                    json!({"type":"response.created","response":{"id": format!("resp_{round}")}}),
                    json!({"type":"response.output_text.delta","delta":"Hey! What can I help you with?"}),
                    json!({
                        "type":"response.completed",
                        "response":{
                            "id": format!("resp_{round}"),
                            "usage":{"input_tokens":3,"output_tokens":8,"total_tokens":11},
                            "output":[{
                                "type":"message",
                                "role":"assistant",
                                "content":[{"type":"output_text","text":"Hey! What can I help you with?"}]
                            }]
                        }
                    }),
                ];
                events
                    .into_iter()
                    .map(|event| format!("data: {event}\n\n"))
                    .collect::<String>()
            };

            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse)
        }
    }

    #[tokio::test]
    async fn repeated_sessions_list_closes_tools_and_stops_loop()
    -> Result<(), Box<dyn std::error::Error>> {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [{ "id": "openai:gpt-6-luna" }]
            })))
            .mount(&server)
            .await;

        let calls = Arc::new(AtomicUsize::new(0));
        Mock::given(method("POST"))
            .and(path("/v1/responses"))
            .respond_with(LoopingSessionsResponder {
                calls: Arc::clone(&calls),
            })
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir()?;
        let lua = Arc::new(Runtime::open(None, Arc::new(InMemoryStore::default()))?);
        let hub = Arc::new(Hub::new(
            tmp.path().to_path_buf(),
            Arc::new(Titles::open(None)),
        ));
        let mut settings = Settings::new(tmp.path().to_path_buf(), tmp.path().join("mancer.sock"))
            .with_config_dir(Some(tmp.path().to_path_buf()));
        settings.model_base_url = Some(server.uri());
        settings.model_api_key = Some("test-key".to_string());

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

        let chief = ChiefHost::open(
            &settings,
            ChiefDeps {
                hub,
                lua,
                bots,
                jobs,
                services,
                sessions: Arc::new(EmptyDesk),
                porque: None,
            },
        )?;

        let reply = chief
            .run_prompt("main", "Hey", None, false, None, CancellationToken::new())
            .await?;

        assert_eq!(reply, "Hey! What can I help you with?");
        assert_eq!(
            calls.load(Ordering::SeqCst),
            3,
            "round 1 gets empty list, round 2 triggers close_tools, round 3 answers with no tools"
        );
        Ok(())
    }

    #[tokio::test]
    async fn open_thread_uses_saved_model_without_fetching_catalog()
    -> Result<(), Box<dyn std::error::Error>> {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [{ "id": "openai:gpt-6-luna" }]
            })))
            .expect(0)
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir()?;
        let lua = Arc::new(Runtime::open(None, Arc::new(InMemoryStore::default()))?);
        let hub = Arc::new(Hub::new(
            tmp.path().to_path_buf(),
            Arc::new(Titles::open(None)),
        ));
        let mut settings = Settings::new(tmp.path().to_path_buf(), tmp.path().join("mancer.sock"))
            .with_config_dir(Some(tmp.path().to_path_buf()));
        settings.model_base_url = Some(server.uri());
        settings.model_api_key = Some("test-key".to_string());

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

        let chief = ChiefHost::open(
            &settings,
            ChiefDeps {
                hub,
                lua,
                bots,
                jobs,
                services,
                sessions: Arc::new(EmptyDesk),
                porque: None,
            },
        )?;

        let opened = chief.open_thread(None, None);
        assert!(!opened.model.is_empty());
        assert_eq!(opened.models, vec![opened.model.clone()]);
        Ok(())
    }

    #[tokio::test]
    async fn saved_chief_chat_returns_after_reopen_and_clear_stays_empty()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::tempdir()?;
        let chief_dir = tmp.path().join("chief");
        std::fs::create_dir_all(&chief_dir)?;
        std::fs::write(
            chief_dir.join("state.json"),
            r#"{
  "model": "",
  "thinking": "",
  "threads": [{
    "id": "main",
    "title": "Chief",
    "updated_at": "2026-12-02T18:38:33Z",
    "folder": "/work",
    "lines": [
      {"role": "user", "text": "hi"},
      {"role": "assistant", "text": "Hi! How can I help?"}
    ],
    "transcript": [
      {"role": "user", "content": "hi"},
      {"role": "assistant", "content": "Hi! How can I help?"}
    ]
  }]
}"#,
        )?;
        let lua = Arc::new(Runtime::open(None, Arc::new(InMemoryStore::default()))?);
        let hub = Arc::new(Hub::new(
            tmp.path().to_path_buf(),
            Arc::new(Titles::open(None)),
        ));
        let settings = Settings::new(tmp.path().to_path_buf(), tmp.path().join("mancer.sock"))
            .with_config_dir(Some(tmp.path().to_path_buf()));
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
        let chief = ChiefHost::open(
            &settings,
            ChiefDeps {
                hub: Arc::clone(&hub),
                lua: Arc::clone(&lua),
                bots: Arc::clone(&bots),
                jobs: Arc::clone(&jobs),
                services,
                sessions: Arc::new(EmptyDesk),
                porque: None,
            },
        )?;
        let rows = chief.thread_rows();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title, "Chief");
        let opened = chief.open_thread(None, None);
        assert_eq!(opened.lines.len(), 2);
        assert_eq!(opened.lines[0].text, "hi");
        let cleared = chief.clear_thread("main");
        assert!(cleared.lines.is_empty());

        let supervisor = open_services(&lua, true)?;
        let services = ServiceHost::new(supervisor, None);
        let again = ChiefHost::open(
            &settings,
            ChiefDeps {
                hub,
                lua,
                bots,
                jobs,
                services,
                sessions: Arc::new(EmptyDesk),
                porque: None,
            },
        )?;
        let opened = again.open_thread(None, None);
        assert!(opened.lines.is_empty());
        assert_eq!(again.thread_rows().len(), 1);
        Ok(())
    }

    #[tokio::test]
    async fn a_failed_turn_keeps_the_user_message() -> Result<(), Box<dyn std::error::Error>> {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [{ "id": "openai:gpt-6-luna" }]
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/responses"))
            .respond_with(ResponseTemplate::new(400).set_body_string("rejected"))
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir()?;
        let lua = Arc::new(Runtime::open(None, Arc::new(InMemoryStore::default()))?);
        let hub = Arc::new(Hub::new(
            tmp.path().to_path_buf(),
            Arc::new(Titles::open(None)),
        ));
        let mut settings = Settings::new(tmp.path().to_path_buf(), tmp.path().join("mancer.sock"))
            .with_config_dir(Some(tmp.path().to_path_buf()));
        settings.model_base_url = Some(server.uri());
        settings.model_api_key = Some("test-key".to_string());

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
        let chief = ChiefHost::open(
            &settings,
            ChiefDeps {
                hub,
                lua,
                bots,
                jobs,
                services,
                sessions: Arc::new(EmptyDesk),
                porque: None,
            },
        )?;

        let prompt = "Do a deep search on arxiv";
        let err = chief
            .run_prompt("main", prompt, None, false, None, CancellationToken::new())
            .await
            .map_or_else(|error| error, |_| panic!("the model call must fail"));
        let opened = chief.open_thread(None, None);
        assert_eq!(opened.lines.len(), 2);
        assert_eq!(opened.lines[0].text, prompt);
        assert_eq!(opened.lines[1].text, err);

        let saved = std::fs::read_to_string(tmp.path().join("chief/state.json"))?;
        assert!(saved.contains(prompt));
        assert!(saved.contains(&err));
        Ok(())
    }

    #[tokio::test]
    async fn resume_user_saves_cut_transcript_before_the_model_call()
    -> Result<(), Box<dyn std::error::Error>> {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [{ "id": "openai:gpt-6-luna" }]
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/responses"))
            .respond_with(ResponseTemplate::new(400).set_body_string("rejected"))
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir()?;
        let lua = Arc::new(Runtime::open(None, Arc::new(InMemoryStore::default()))?);
        let hub = Arc::new(Hub::new(
            tmp.path().to_path_buf(),
            Arc::new(Titles::open(None)),
        ));
        let mut settings = Settings::new(tmp.path().to_path_buf(), tmp.path().join("mancer.sock"))
            .with_config_dir(Some(tmp.path().to_path_buf()));
        settings.model_base_url = Some(server.uri());
        settings.model_api_key = Some("test-key".to_string());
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
        let chief = ChiefHost::open(
            &settings,
            ChiefDeps {
                hub,
                lua,
                bots,
                jobs,
                services,
                sessions: Arc::new(EmptyDesk),
                porque: None,
            },
        )?;

        assert!(
            chief
                .run_prompt(
                    "main",
                    "first ask",
                    None,
                    false,
                    None,
                    CancellationToken::new(),
                )
                .await
                .is_err(),
            "turn 0 fails"
        );
        assert!(
            chief
                .run_prompt(
                    "main",
                    "try again",
                    None,
                    false,
                    None,
                    CancellationToken::new(),
                )
                .await
                .is_err(),
            "turn 1 fails"
        );
        assert_eq!(chief.open_thread(None, None).lines.len(), 4);

        assert!(
            chief
                .run_prompt(
                    "main",
                    "first ask",
                    None,
                    false,
                    Some(0),
                    CancellationToken::new(),
                )
                .await
                .is_err(),
            "retry also fails at model"
        );

        let opened = chief.open_thread(None, None);
        assert_eq!(opened.lines.len(), 2);
        assert_eq!(opened.lines[0].text, "first ask");

        let saved = std::fs::read_to_string(tmp.path().join("chief/state.json"))?;
        assert!(!saved.contains("try again"));
        Ok(())
    }

    #[test]
    fn chief_state_persists_used_tokens_and_resets_on_clear()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::tempdir()?;
        let state_path = tmp.path().join("state.json");
        let mut entry = super::new_chief_thread("main".to_string(), None);
        entry.used_tokens = 14_250;
        entry.prompt_tokens = Some(14_250);
        entry.cached_tokens = Some(12_000);
        let mut state = super::PersistedChiefState {
            model: "openai:gpt-6-luna".to_string(),
            thinking: "none".to_string(),
            threads: std::collections::BTreeMap::new(),
        };
        state.threads.insert("main".to_string(), entry);
        super::save_state(&state_path, &state);

        let loaded = super::load_state(&state_path);
        assert_eq!(
            loaded.threads.get("main").map(|t| t.used_tokens),
            Some(14_250)
        );
        assert_eq!(
            loaded.threads.get("main").and_then(|t| t.cached_tokens),
            Some(12_000)
        );
        let usage = super::context_usage(&loaded.model, 14_250);
        assert!(usage.is_some_and(|u| u.used == 14_250 && u.size > 14_250));

        let mut truncated = loaded
            .threads
            .get("main")
            .cloned()
            .ok_or("missing main thread")?;
        super::truncate_chief_entry_before_user(&mut truncated, 0);
        assert_eq!(truncated.used_tokens, 0);
        assert_eq!(truncated.cached_tokens, None);
        Ok(())
    }

    async fn cache_eval_chief(
        dir: &std::path::Path,
        base_url: Option<&str>,
    ) -> Result<Arc<ChiefHost>, Box<dyn std::error::Error>> {
        let lua = Arc::new(Runtime::open(None, Arc::new(InMemoryStore::default()))?);
        let hub = Arc::new(Hub::new(dir.to_path_buf(), Arc::new(Titles::open(None))));
        let mut settings = Settings::new(dir.to_path_buf(), dir.join("mancer.sock"))
            .with_config_dir(Some(dir.to_path_buf()));
        if let Some(url) = base_url {
            settings.model_base_url = Some(url.to_string());
            settings.model_api_key = Some("test-key".to_string());
        }
        let bots = BotHost::open(
            &settings,
            Arc::clone(&lua),
            Arc::clone(&hub),
            None,
            CancellationToken::new(),
        )
        .await?;
        let jobs = Arc::new(JobHost::open(&lua, None)?);
        let services = ServiceHost::new(open_services(&lua, true)?, None);
        let chief = ChiefHost::open(
            &settings,
            ChiefDeps {
                hub,
                lua,
                bots,
                jobs,
                services,
                sessions: Arc::new(EmptyDesk),
                porque: None,
            },
        )?;
        chief.state.lock().unwrap_or_else(|p| p.into_inner()).model =
            coven::DEFAULT_MODEL.to_string();
        Ok(chief)
    }

    fn chief_called(chief: &ChiefHost, tool: &str) -> bool {
        let state = chief.state.lock().unwrap_or_else(|p| p.into_inner());
        state.threads.get("main").is_some_and(|entry| {
            entry
                .transcript
                .iter()
                .flat_map(|message| message.tool_calls.iter().flatten())
                .any(|call| call.function.name == tool)
        })
    }

    #[tokio::test]
    async fn cache_eval_consecutive_chief_turns_reuse_the_prefix()
    -> Result<(), Box<dyn std::error::Error>> {
        use jig::cache_eval::{CaptureServer, Reply, check_turns};

        let server = CaptureServer::start(|_, call| {
            let start = call.current_user_index().unwrap_or(0);
            if call.has_tools() && !call.history[start..].iter().any(|s| s.tool_result) {
                Reply::tool("sessions_list", json!({}))
            } else {
                Reply::text("The desk has no threads.")
            }
        })
        .await?;
        let tmp = tempfile::tempdir()?;
        let chief = cache_eval_chief(tmp.path(), Some(server.url())).await?;
        let mut turns = Vec::new();
        for text in ["List the threads.", "List them again.", "Check once more."] {
            let reply = chief
                .run_prompt("main", text, None, false, None, CancellationToken::new())
                .await?;
            assert_eq!(reply, "The desk has no threads.");
            turns.push(server.take());
        }
        check_turns("mancer chief", &turns, 6)?;
        assert!(chief_called(&chief, "sessions_list"));
        assert!(!turns[2][0].earlier_history().is_empty());
        Ok(())
    }

    #[tokio::test]
    #[ignore = "calls live providers"]
    async fn cache_eval_live_chief_turns() -> Result<(), Box<dyn std::error::Error>> {
        use jig::cache_eval::{RECALL_FACT, UsageLog, check_context_followed, check_recall};

        let tmp = tempfile::tempdir()?;
        let chief = cache_eval_chief(tmp.path(), None).await?;
        let provider = superglue::providers::parse_model_ref(coven::DEFAULT_MODEL).provider;
        if !crate::models::provider_credentials(&chief.settings).has_key(provider) {
            return Err(format!("set {}", provider.env_var_for_key()).into());
        }
        let log = UsageLog::attach_live(&chief.completer);
        let prompts = [
            format!("Remember this dock code: {RECALL_FACT}. Reply briefly."),
            "What dock code did I give you? Include that code in a short reply.".to_string(),
            "Call the sessions_list tool and tell me what it returns.".to_string(),
            "Say goodbye.".to_string(),
        ];
        for (index, prompt) in prompts.iter().enumerate() {
            log.label(format!("turn {}", index + 1));
            let reply = chief
                .run_prompt("main", prompt, None, false, None, CancellationToken::new())
                .await?;
            if index == 1 {
                check_recall(&reply)?;
            }
            if index == 2 {
                assert!(chief_called(&chief, "sessions_list"), "{reply}");
            }
            check_context_followed(&reply)?;
        }
        log.finish("mancer chief")?;
        Ok(())
    }
}
