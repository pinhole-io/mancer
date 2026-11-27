//! Resident `Chief` coordinator built on `jig::AgentRunner`, `SuperGlueCompleter`,
//! audited internal desk tools, and `porque::AgentScope::Chief`.
//!
//! Zero phrase-list routing (`0-c-no-phrase-routing.mdc`): uses a single unified
//! `StaticDriver` (`sole_decision` in `jig`).

mod tools;

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use jig::{
    AgentRunner, AgentSpec, ApiMode, Budget, CoordinationSource, DoneCheck, EngineDriver,
    RoundBudget, StaticDriver, StreamPiece, SuperGlueCompleter, ToolPoint, ToolPolicy, ToolSet,
    TurnError, TurnInput, TurnMessage, TurnRole, VerifierRegistry, WorkflowRegistry,
};
use mancer_lua::Runtime;
use mancer_protocol::{
    DeletedThread, LineRole, ModelList, OpenedThread, ServerNotice, ThreadRow, TranscriptLine,
    TurnSource,
};
use porque::AgentScope;
use serde_json::{Value, json};
use superglue::http::{ClientConfig, HttpClient};
use superglue::openai::{ChatMessage, MessageContent};
use superglue::tools::ToolRegistry;
use tokio_util::sync::CancellationToken;

use crate::Settings;
use crate::agents::utc_stamp;
use crate::bots::{BotHost, resolve_credentials, resolve_model_base_url};
use crate::jobs::JobHost;
use crate::mcp::SessionDesk;
use crate::server::Hub;
use crate::services::ServiceHost;
use crate::titles::state_dir;

use tools::{CHIEF_TOOL_NAMES, ChiefToolContext, register_chief_tools};

const CHIEF_LANE_ID: &str = "chief_desk";
const CHIEF_DEFAULT_THREAD: &str = "main";
const CHIEF_MAX_ROUNDS: u32 = 16;
const CHIEF_MODELS: &[&str] = &[
    "gpt-5.4-mini",
    "gpt-5.4",
    "claude-sonnet-4-6",
    "claude-opus-4-6",
];
const CHIEF_LEVELS: &[&str] = &["none", "low", "medium", "high"];
const DEFAULT_CHIEF_MODEL: &str = "gpt-5.4-mini";
const DEFAULT_CHIEF_THINKING: &str = "none";

const CHIEF_DRIVERS: &[&str] = &[CHIEF_LANE_ID];

static CHIEF_SPEC: AgentSpec = AgentSpec {
    id: "mancer-chief",
    prompt: "You are the resident Mancer Chief coordinating threads, autonomous microVM bots, supervised services, scheduled automations, and git review worktrees across the desk. Inspect state with read actions before mutating, delegate focused coding or browser tasks to bots or agent sessions when helpful, and report concise status.",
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
}

#[derive(Clone, Debug, Default)]
struct PersistedChiefState {
    model: String,
    thinking: String,
    threads: BTreeMap<String, ChiefThreadState>,
}

pub(crate) struct ChiefHost {
    completer: Arc<SuperGlueCompleter>,
    state_path: PathBuf,
    state: Mutex<PersistedChiefState>,
    next_thread: AtomicU64,
    project: PathBuf,
    hub: Arc<Hub>,
    lua: Arc<Runtime>,
    bots: Arc<BotHost>,
    jobs: Arc<JobHost>,
    services: Arc<ServiceHost>,
    sessions: Arc<dyn SessionDesk>,
    porque: Option<Arc<porque::AppState>>,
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
        let mut persisted = load_state(&state_path);
        if persisted.model.trim().is_empty() {
            persisted.model = DEFAULT_CHIEF_MODEL.to_string();
        }
        if persisted.thinking.trim().is_empty() {
            persisted.thinking = DEFAULT_CHIEF_THINKING.to_string();
        }

        let http = HttpClient::new(ClientConfig::default()).map_err(|err| err.to_string())?;
        let base_url = resolve_model_base_url(settings);
        let creds = resolve_credentials(settings, &base_url);
        let completer = SuperGlueCompleter::from_client(http)
            .with_mode(ApiMode::ChatCompletions)
            .with_base_url(base_url);
        completer.set_credentials(creds);

        Ok(Arc::new(Self {
            completer: Arc::new(completer),
            state_path,
            state: Mutex::new(persisted),
            next_thread: AtomicU64::new(1),
            project: settings.project.clone(),
            hub: deps.hub,
            lua: deps.lua,
            bots: deps.bots,
            jobs: deps.jobs,
            services: deps.services,
            sessions: deps.sessions,
            porque: deps.porque,
        }))
    }

    pub(crate) fn open_thread(
        &self,
        thread_id: Option<&str>,
        folder: Option<&str>,
    ) -> OpenedThread {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let tid = match thread_id.filter(|id| !id.is_empty()) {
            Some(id) => id.to_string(),
            None => {
                if guard.threads.is_empty() {
                    CHIEF_DEFAULT_THREAD.to_string()
                } else {
                    format!("ct{}", self.next_thread.fetch_add(1, Ordering::Relaxed))
                }
            }
        };
        let default_folder = folder
            .filter(|f| !f.is_empty())
            .map(str::to_string)
            .or_else(|| Some(self.project.display().to_string()));
        let entry = guard
            .threads
            .entry(tid.clone())
            .or_insert_with(|| ChiefThreadState {
                id: tid.clone(),
                title: "Chief".to_string(),
                updated_at: utc_stamp(),
                folder: default_folder,
                lines: Vec::new(),
                transcript: Vec::new(),
            });
        if let Some(explicit) = folder.filter(|f| !f.is_empty()) {
            entry.folder = Some(explicit.to_string());
        }
        let opened_lines = entry.lines.clone();
        let opened_title = entry.title.clone();
        let opened_updated = entry.updated_at.clone();
        let opened_folder = entry.folder.clone();
        let (current, thinking, models, levels) = model_fields(&guard);
        save_state(&self.state_path, &guard);

        OpenedThread {
            target: TurnSource::Chief { thread_id: tid },
            folder: opened_folder,
            title: opened_title,
            updated_at: opened_updated,
            model: current,
            thinking,
            levels,
            models,
            lines: opened_lines,
        }
    }

    pub(crate) fn thread_rows(&self) -> Vec<ThreadRow> {
        let guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        guard
            .threads
            .values()
            .map(|entry| ThreadRow {
                target: TurnSource::Chief {
                    thread_id: entry.id.clone(),
                },
                title: entry.title.clone(),
                updated_at: entry.updated_at.clone(),
                folder: entry.folder.clone(),
            })
            .collect()
    }

    pub(crate) fn delete_thread(&self, thread_id: &str) -> DeletedThread {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        guard.threads.remove(thread_id);
        save_state(&self.state_path, &guard);
        DeletedThread { opened: None }
    }

    pub(crate) fn models(&self) -> ModelList {
        let guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let (current, thinking, models, levels) = model_fields(&guard);
        ModelList {
            current,
            thinking,
            models,
            levels,
        }
    }

    pub(crate) fn set_model(&self, model: &str) -> ModelList {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let trimmed = model.trim();
        if !trimmed.is_empty() {
            guard.model = trimmed.to_string();
            save_state(&self.state_path, &guard);
        }
        let (current, thinking, models, levels) = model_fields(&guard);
        ModelList {
            current,
            thinking,
            models,
            levels,
        }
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
        cancel: CancellationToken,
    ) -> Result<String, String> {
        let (prior_transcript, model, thinking, resolved_folder) = {
            let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let entry = guard
                .threads
                .entry(thread_id.to_string())
                .or_insert_with(|| ChiefThreadState {
                    id: thread_id.to_string(),
                    title: "Chief".to_string(),
                    updated_at: utc_stamp(),
                    folder: Some(self.project.display().to_string()),
                    lines: Vec::new(),
                    transcript: Vec::new(),
                });
            let folder = folder_override
                .map(Path::to_path_buf)
                .or_else(|| entry.folder.as_deref().map(PathBuf::from))
                .unwrap_or_else(|| self.project.clone());
            (
                entry.transcript.clone(),
                guard.model.clone(),
                guard.thinking.clone(),
                folder,
            )
        };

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
        let mut volatile = Vec::new();
        if let Some(pkt) = &porque_packet
            && !pkt.dynamic_prompt_md.trim().is_empty()
        {
            volatile.push(pkt.dynamic_prompt_md.trim().to_string());
        }

        let tools = ToolRegistry::new();
        register_chief_tools(
            &tools,
            ChiefToolContext {
                thread_id: thread_id.to_string(),
                folder: resolved_folder,
                hub: Arc::clone(&self.hub),
                lua: Arc::clone(&self.lua),
                bots: Arc::clone(&self.bots),
                jobs: Arc::clone(&self.jobs),
                services: Arc::clone(&self.services),
                sessions: Arc::clone(&self.sessions),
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
            rounds: Some(CHIEF_MAX_ROUNDS),
            deny_tools: false,
        })];
        let workflows = WorkflowRegistry::with_chat(CHIEF_MAX_ROUNDS);
        let verifiers = VerifierRegistry::with_builtins();

        let mut new_lines = vec![TranscriptLine {
            role: LineRole::User,
            text: user_text.to_string(),
        }];
        let stream_hub = Arc::clone(&self.hub);
        let stream_source = source.clone();

        let outcome = AgentRunner::run(
            &self.completer,
            TurnInput {
                spec: &CHIEF_SPEC,
                drivers: &drivers,
                workflows: &workflows,
                verifiers: &verifiers,
                tools: &tools,
                history: &prior_history,
                transcript: &prior_transcript,
                user_text,
                volatile: &volatile,
                cancel,
                single: true,
                unattended,
                server_rounds: CHIEF_MAX_ROUNDS,
                swarm_steps: CHIEF_MAX_ROUNDS,
                model: &model,
                thinking: &thinking,
                temperature: None,
                steering: None,
            },
            |piece| match piece {
                StreamPiece::Text(delta) => {
                    if !delta.is_empty() {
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
                        stream_hub.send_event(ServerNotice::Tool {
                            source: stream_source.clone(),
                            id: String::new(),
                            text: tool_piece.name.chars().take(500).collect(),
                            input: tool_piece.arguments,
                            output: String::new(),
                        });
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
                            id: String::new(),
                            text: tool_piece.name.chars().take(500).collect(),
                            input: String::new(),
                            output,
                        });
                    }
                },
            },
        )
        .await
        .map_err(|err| match err {
            TurnError::Cancelled => "the turn was cancelled".to_string(),
            TurnError::Prompt(reason) => reason.to_string(),
            TurnError::Failed(reason) => reason,
        })?;

        new_lines.push(TranscriptLine {
            role: LineRole::Assistant,
            text: outcome.reply.clone(),
        });

        {
            let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(entry) = guard.threads.get_mut(thread_id) {
                entry.lines.extend(new_lines);
                entry.transcript = outcome.transcript;
                entry.updated_at = utc_stamp();
                if entry.title == "Chief"
                    && let Some(first_line) = user_text.lines().find(|l| !l.trim().is_empty())
                {
                    entry.title = first_line.trim().chars().take(72).collect();
                }
            }
            save_state(&self.state_path, &guard);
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

fn model_fields(state: &PersistedChiefState) -> (String, String, Vec<String>, Vec<String>) {
    let current = if state.model.trim().is_empty() {
        DEFAULT_CHIEF_MODEL.to_string()
    } else {
        state.model.clone()
    };
    let thinking = if state.thinking.trim().is_empty() {
        DEFAULT_CHIEF_THINKING.to_string()
    } else {
        state.thinking.clone()
    };
    let mut models: Vec<String> = CHIEF_MODELS.iter().map(|m| (*m).to_string()).collect();
    if !models.contains(&current) {
        models.insert(0, current.clone());
    }
    let levels = CHIEF_LEVELS.iter().map(|l| (*l).to_string()).collect();
    (current, thinking, models, levels)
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
