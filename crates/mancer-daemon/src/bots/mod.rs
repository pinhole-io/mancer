//! Autonomous microVM bot roster host backed by `coven::BotStore` and `coven::BotRoster`.

mod bridge;

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use coven::{
    BotRoster, BotRosterConfig, BotStore, BotTurnRequest, DEFAULT_THREAD_ID, VmLeaseManager,
};
use mancer_lua::Runtime;
use mancer_protocol::{
    BotConfig, BotId, BotList, BotSummary, DeletedThread, LiveViewOpened, ModelList, OpenedThread,
    ServerNotice, ThreadRow, TurnSource,
};
use serde_json::{Value, json};
use superglue::http::{ClientConfig, HttpClient};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::Settings;
use crate::agents::utc_stamp;
use crate::models::{
    context_usage, default_model_and_thinking, gateway_or_openai_base_url, provider_credentials,
    resolve_model_list_best_effort, resolve_model_list_strict, with_last_call_cache,
};
use crate::server::Hub;
use crate::titles::state_dir;

use bridge::{
    BotApprovalBridge, BotCallbacksBridge, from_coven_summary, lua_bot_spec, map_entries_to_lines,
    spawn_event_forwarder, to_coven_id, to_coven_spec,
};

#[derive(Clone, Debug)]
struct StoredBotThread {
    bot_id: String,
    thread_id: String,
    title: String,
    updated_at: String,
    folder: Option<String>,
    used_tokens: u64,
    prompt_tokens: Option<u64>,
    cached_tokens: Option<u64>,
}

pub(crate) struct BotHost {
    store: BotStore,
    roster: Mutex<Option<Arc<BotRoster>>>,
    http: HttpClient,
    threads_path: PathBuf,
    threads: StdMutex<BTreeMap<(String, String), StoredBotThread>>,
    active_threads: Arc<StdMutex<HashMap<String, (BotId, String)>>>,
    settings: Settings,
    lua: Arc<Runtime>,
    hub: Arc<Hub>,
    porque: Option<Arc<porque::AppState>>,
    cancel: CancellationToken,
    wakes: AtomicBool,
    wake_prompts: StdMutex<HashMap<String, String>>,
    lua_fingerprint: StdMutex<String>,
}

impl BotHost {
    pub(crate) async fn open(
        settings: &Settings,
        lua: Arc<Runtime>,
        hub: Arc<Hub>,
        porque: Option<Arc<porque::AppState>>,
        cancel: CancellationToken,
    ) -> Result<Arc<Self>, String> {
        let base_dir = state_dir(settings.config_dir.as_deref()).join("bots");
        fs::create_dir_all(&base_dir).map_err(|err| format!("failed to create bot dir: {err}"))?;
        let _ = fs::set_permissions(&base_dir, fs::Permissions::from_mode(0o700));

        let db_path = base_dir.join("coven.db");
        let store = BotStore::open(&db_path)
            .await
            .map_err(|err| format!("failed to open bot store: {err}"))?;
        if let Err(err) = store.reset_stale_presences().await {
            eprintln!("mancerd: failed to reset stale bot presences: {err}");
        }

        let http = HttpClient::new(ClientConfig::default()).map_err(|err| err.to_string())?;
        let threads_path = base_dir.join("threads.json");
        let threads = load_threads(&threads_path);

        let host = Arc::new(Self {
            store,
            roster: Mutex::new(None),
            http,
            threads_path,
            threads: StdMutex::new(threads),
            active_threads: Arc::new(StdMutex::new(HashMap::new())),
            settings: settings.clone(),
            lua,
            hub,
            porque,
            cancel,
            wakes: AtomicBool::new(true),
            wake_prompts: StdMutex::new(HashMap::new()),
            lua_fingerprint: StdMutex::new(String::new()),
        });
        let _ = host.reconcile_lua().await;

        // Try connecting eagerly when `kevin_client` or `kevin_socket` is configured so wake timers run immediately.
        let eager = Arc::clone(&host);
        tokio::spawn(async move {
            let _ = eager.ensure_roster().await;
        });

        Ok(host)
    }

    pub(crate) async fn reconcile_lua(&self) -> Result<(), String> {
        let bots = self.lua.bots().map_err(|error| error.to_string())?;
        let fingerprint = bots
            .iter()
            .map(|bot| {
                format!(
                    "{}|{}|{}|{}|{}|{}|{}|{}|{:?}|{}",
                    bot.id,
                    bot.name,
                    bot.vm_mode.as_str(),
                    bot.role_prompt,
                    bot.wake_prompt,
                    bot.model,
                    bot.thinking,
                    bot.project.as_deref().unwrap_or(""),
                    bot.profile_id,
                    bot.credentials.join(",")
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        if *self
            .lua_fingerprint
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            == fingerprint
        {
            return Ok(());
        }
        let mut prompts = HashMap::new();
        for spec in &bots {
            prompts.insert(spec.id.clone(), spec.wake_prompt.clone());
            let coven_spec = lua_bot_spec(spec)?;
            match self.store.get_bot(&coven_spec.id).await {
                Ok(_) => self
                    .store
                    .update_bot_spec(&coven_spec)
                    .await
                    .map_err(|error| error.to_string())?,
                Err(coven::CovenError::NotFound(_)) => {
                    self.store
                        .create_bot(&coven_spec)
                        .await
                        .map_err(|error| error.to_string())?;
                }
                Err(error) => return Err(error.to_string()),
            }
        }
        *self
            .wake_prompts
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = prompts;
        *self
            .lua_fingerprint
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = fingerprint;
        Ok(())
    }

    pub(crate) async fn ensure_roster(&self) -> Result<Arc<BotRoster>, String> {
        let mut guard = self.roster.lock().await;
        if let Some(existing) = guard.as_ref() {
            return Ok(Arc::clone(existing));
        }

        let client = match &self.settings.kevin_client {
            Some(preconnected) => preconnected.clone(),
            None => match &self.settings.kevin_socket {
                Some(sock) => kevin::Client::connect_unix(sock)
                    .await
                    .map_err(|err| format!("kevind is unavailable: {err}"))?,
                None => kevin::Client::connect_default()
                    .await
                    .map_err(|err| format!("kevind is unavailable: {err}"))?,
            },
        };

        let vm_manager = Arc::new(VmLeaseManager::new(client, self.store.clone()));
        let base_url = gateway_or_openai_base_url(&self.settings);
        let creds = provider_credentials(&self.settings);

        let default_approval = Arc::new(BotApprovalBridge {
            bot_id: None,
            thread_id: DEFAULT_THREAD_ID.to_string(),
            active_threads: Arc::clone(&self.active_threads),
            lua: Arc::clone(&self.lua),
            hub: Arc::clone(&self.hub),
            folder: self.settings.project.clone(),
        });

        let (default_model, default_thinking) = default_model_and_thinking();
        let roster_config = BotRosterConfig {
            default_model,
            default_thinking,
            ..BotRosterConfig::default()
        };
        let mut roster = BotRoster::new(self.store.clone(), vm_manager)
            .map_err(|err| err.to_string())?
            .with_config(roster_config)
            .with_base_url(base_url)
            .with_default_approval(default_approval);
        if let Some(porque) = &self.porque {
            roster = roster.with_porque(Arc::clone(porque));
        }
        roster.set_credentials(creds);

        let roster = Arc::new(roster);
        let _wake = roster.spawn_wake_loop(Duration::from_secs(1), self.cancel.clone());
        spawn_event_forwarder(
            roster.subscribe_events(),
            self.store.clone(),
            Arc::clone(&self.hub),
            Arc::clone(&self.active_threads),
            self.cancel.clone(),
        );

        *guard = Some(Arc::clone(&roster));
        Ok(roster)
    }

    pub(crate) async fn list_bots(&self) -> Result<BotList, String> {
        let rows = self
            .store
            .list_bots()
            .await
            .map_err(|err| err.to_string())?;
        let bots = rows
            .iter()
            .filter_map(from_coven_summary)
            .collect::<Vec<_>>();
        Ok(BotList { bots })
    }

    pub(crate) async fn get_bot_summary(&self, bot_id: &BotId) -> Result<BotSummary, String> {
        let coven_id = to_coven_id(bot_id)?;
        let summary = self
            .store
            .get_bot(&coven_id)
            .await
            .map_err(|err| err.to_string())?;
        from_coven_summary(&summary).ok_or_else(|| "invalid bot summary".to_string())
    }

    pub(crate) async fn save_bot(&self, config: BotConfig) -> Result<BotSummary, String> {
        let spec = to_coven_spec(&config)?;
        let exists = self.store.get_bot(&spec.id).await.is_ok();
        let summary = if exists {
            self.store
                .update_bot_spec(&spec)
                .await
                .map_err(|err| err.to_string())?;
            self.store
                .get_bot(&spec.id)
                .await
                .map_err(|err| err.to_string())?
        } else {
            self.store
                .create_bot(&spec)
                .await
                .map_err(|err| err.to_string())?
        };
        let proto = from_coven_summary(&summary).ok_or_else(|| "invalid bot id".to_string())?;
        self.hub
            .send_event(ServerNotice::BotChanged { bot: proto.clone() });
        Ok(proto)
    }

    pub(crate) async fn delete_bot(&self, bot_id: &BotId) -> Result<(), String> {
        let coven_id = to_coven_id(bot_id)?;
        let _ = self.store.cancel_wake(&coven_id).await;
        if let Some(roster) = self.roster.lock().await.clone() {
            roster
                .delete_bot(&coven_id)
                .await
                .map_err(|err| err.to_string())?;
        } else {
            self.store
                .delete_bot(&coven_id)
                .await
                .map_err(|err| err.to_string())?;
        }
        {
            let mut threads = self.threads.lock().unwrap_or_else(|p| p.into_inner());
            threads.retain(|(bid, _), _| bid != bot_id.as_str());
            save_threads(&self.threads_path, &threads);
        }
        Ok(())
    }

    pub(crate) fn set_wakes(&self, on: bool) {
        self.wakes.store(on, Ordering::Relaxed);
    }

    pub(crate) async fn wake_bot(
        self: &Arc<Self>,
        bot_id: &BotId,
        prompt: Option<String>,
    ) -> Result<BotSummary, String> {
        if !self.wakes.load(Ordering::Relaxed) {
            return Err("bots are off".to_string());
        }
        let coven_id = to_coven_id(bot_id)?;
        let existing = self
            .store
            .get_bot(&coven_id)
            .await
            .map_err(|err| err.to_string())?;
        self.store
            .cancel_wake(&coven_id)
            .await
            .map_err(|err| err.to_string())?;
        let text = prompt
            .map(|prompt| prompt.trim().to_string())
            .filter(|prompt| !prompt.is_empty())
            .or_else(|| {
                self.wake_prompts
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner())
                    .get(bot_id.as_str())
                    .cloned()
                    .filter(|prompt| !prompt.is_empty())
            })
            .unwrap_or_else(|| {
                let role = existing.spec.system_prompt.trim();
                if role.is_empty() {
                    "You are awake. Inspect your state and continue your role.".to_string()
                } else {
                    format!("You are awake. Carry out your role:\n\n{role}")
                }
            });
        let roster = self.ensure_roster().await?;
        roster.set_credentials(provider_credentials(&self.settings));
        self.store
            .set_presence(&coven_id, &coven::BotPresence::Working)
            .await
            .map_err(|err| err.to_string())?;
        let source = TurnSource::Bot {
            bot_id: bot_id.clone(),
            thread_id: DEFAULT_THREAD_ID.to_string(),
        };
        if let Err(err) = self.hub.try_begin_turn(source.clone(), None) {
            let _ = self
                .store
                .set_presence(&coven_id, &coven::BotPresence::Idle)
                .await;
            return Err(err.to_string());
        }
        self.hub.send_event(ServerNotice::TurnStarted {
            source: source.clone(),
            text: String::new(),
        });
        let host = Arc::clone(self);
        let bid = bot_id.clone();
        let cid = coven_id.clone();
        tokio::spawn(async move {
            let (approval, callbacks) = host.build_turn_bridges(&bid, DEFAULT_THREAD_ID, None);
            let outcome = roster
                .run_turn(BotTurnRequest {
                    bot_id: cid.clone(),
                    thread_id: DEFAULT_THREAD_ID.to_string(),
                    user_text: text.clone(),
                    unattended: false,
                    approval: Some(approval),
                    callbacks: Some(callbacks),
                    resume_user: None,
                })
                .await;
            match outcome {
                Err(err) => {
                    let message = err.to_string();
                    eprintln!("mancerd: bot wake turn failed: {message}");
                    let _ = host
                        .store
                        .set_presence(
                            &cid,
                            &coven::BotPresence::Errored {
                                message: message.clone(),
                            },
                        )
                        .await;
                    host.hub.send_event(ServerNotice::Error {
                        source: Some(source.clone()),
                        message,
                    });
                    if let Ok(summary) = host.get_bot_summary(&bid).await {
                        host.hub
                            .send_event(ServerNotice::BotChanged { bot: summary });
                    }
                }
                Ok(turn) => {
                    let reported_used = turn.usage.map(|u| u64::from(u.prompt_tokens));
                    let reported_cached = turn.usage.map(|u| u64::from(u.cached_tokens));
                    let (final_used, prompt_tokens, cached_tokens) = host.record_thread_activity(
                        &bid,
                        DEFAULT_THREAD_ID,
                        Some(&text),
                        None,
                        reported_used,
                        reported_cached,
                    );
                    let active_model = host
                        .store
                        .get_bot(&cid)
                        .await
                        .ok()
                        .and_then(|summary| summary.spec.model)
                        .filter(|m| !m.trim().is_empty())
                        .unwrap_or_else(|| coven::DEFAULT_MODEL.to_string());
                    if let Some(usage) = context_usage(&active_model, final_used)
                        .map(|usage| with_last_call_cache(usage, prompt_tokens, cached_tokens))
                    {
                        host.hub.send_event(ServerNotice::Usage {
                            source: source.clone(),
                            used: usage.used,
                            size: usage.size,
                            prompt: usage.prompt,
                            cached: usage.cached,
                        });
                    }
                }
            }
            host.hub.end_turn_source(&source);
            host.hub.send_event(ServerNotice::TurnEnded { source });
        });

        let summary = self.get_bot_summary(bot_id).await?;
        self.hub.send_event(ServerNotice::BotChanged {
            bot: summary.clone(),
        });
        Ok(summary)
    }

    pub(crate) async fn pause_bot(&self, bot_id: &BotId) -> Result<BotSummary, String> {
        let coven_id = to_coven_id(bot_id)?;
        let _ = self.store.cancel_wake(&coven_id).await;
        if let Some(roster) = self.roster.lock().await.clone() {
            let _ = roster.cancel_turn(&coven_id).await;
            let _ = roster.vm_manager().park_after_turn(&coven_id, false).await;
        }
        self.store
            .set_presence(&coven_id, &coven::BotPresence::Idle)
            .await
            .map_err(|err| err.to_string())?;
        let summary = self.get_bot_summary(bot_id).await?;
        self.hub.send_event(ServerNotice::BotChanged {
            bot: summary.clone(),
        });
        Ok(summary)
    }

    pub(crate) async fn cancel_turn(&self, bot_id: &BotId) -> bool {
        let Ok(coven_id) = to_coven_id(bot_id) else {
            return false;
        };
        let Some(roster) = self.roster.lock().await.clone() else {
            return false;
        };
        roster.cancel_turn(&coven_id).await
    }

    pub(crate) async fn open_live_view(
        &self,
        bot_id: &BotId,
        interactive: bool,
    ) -> Result<LiveViewOpened, String> {
        let coven_id = to_coven_id(bot_id)?;
        let roster = self.ensure_roster().await?;
        let view = roster
            .open_live_view(&coven_id, interactive)
            .await
            .map_err(|err| err.to_string())?;
        Ok(LiveViewOpened {
            ws_url: view.ws_url().to_string(),
            view_url: view.view_url().to_string(),
            width: 1280,
            height: 800,
            interactive: view.interactive(),
        })
    }

    pub(crate) async fn release_takeover(&self, bot_id: &BotId) -> Result<(), String> {
        let coven_id = to_coven_id(bot_id)?;
        let roster = self.ensure_roster().await?;
        roster
            .release_takeover(&coven_id)
            .await
            .map_err(|err| err.to_string())?;
        Ok(())
    }

    pub(crate) async fn open_thread(
        &self,
        bot_id: &BotId,
        thread_id: Option<&str>,
        folder: Option<&str>,
    ) -> Result<OpenedThread, String> {
        let coven_id = to_coven_id(bot_id)?;
        let summary = self
            .store
            .get_bot(&coven_id)
            .await
            .map_err(|err| err.to_string())?;
        let tid = resolve_bot_thread_id(thread_id);

        let entries = self
            .store
            .load_thread_entries(&coven_id, &tid)
            .await
            .map_err(|err| err.to_string())?;
        let lines = map_entries_to_lines(&entries);

        let default_folder = folder
            .filter(|f| !f.is_empty())
            .map(str::to_string)
            .or_else(|| {
                summary
                    .spec
                    .worktree_path
                    .as_ref()
                    .map(|p| p.display().to_string())
            });

        let (title, updated_at, resolved_folder, used_tokens, prompt_tokens, cached_tokens) = {
            let mut guard = self.threads.lock().unwrap_or_else(|p| p.into_inner());
            let key = (bot_id.as_str().to_string(), tid.clone());
            let entry = guard.entry(key).or_insert_with(|| StoredBotThread {
                bot_id: bot_id.as_str().to_string(),
                thread_id: tid.clone(),
                title: summary.spec.name.clone(),
                updated_at: utc_stamp(),
                folder: default_folder.clone(),
                used_tokens: 0,
                prompt_tokens: None,
                cached_tokens: None,
            });
            if tid == DEFAULT_THREAD_ID {
                entry.title = summary.spec.name.clone();
            }
            if let Some(explicit) = folder.filter(|f| !f.is_empty()) {
                entry.folder = Some(explicit.to_string());
            }
            let out = (
                entry.title.clone(),
                entry.updated_at.clone(),
                entry.folder.clone(),
                entry.used_tokens,
                entry.prompt_tokens,
                entry.cached_tokens,
            );
            save_threads(&self.threads_path, &guard);
            out
        };

        let list = resolve_model_list_best_effort(
            &self.http,
            &self.settings,
            summary.spec.model.as_deref(),
            summary.spec.thinking.as_deref(),
        )
        .await;
        let usage = context_usage(&list.current, used_tokens)
            .map(|usage| with_last_call_cache(usage, prompt_tokens, cached_tokens));
        Ok(OpenedThread {
            target: TurnSource::Bot {
                bot_id: bot_id.clone(),
                thread_id: tid,
            },
            folder: resolved_folder,
            title,
            updated_at,
            model: list.current,
            thinking: list.thinking,
            levels: list.levels,
            models: list.models,
            lines,
            commands: Vec::new(),
            plan: Vec::new(),
            plan_title: String::new(),
            plan_body: String::new(),
            usage,
            records: Vec::new(),
            log_seq: 0,
        })
    }

    pub(crate) fn thread_rows(&self) -> Vec<ThreadRow> {
        let guard = self
            .threads
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let mut rows = Vec::new();
        for entry in guard.values() {
            let Ok(bot_id) = BotId::new(entry.bot_id.clone()) else {
                continue;
            };
            rows.push(ThreadRow {
                target: TurnSource::Bot {
                    bot_id,
                    thread_id: entry.thread_id.clone(),
                },
                title: if entry.title.is_empty() {
                    entry.bot_id.clone()
                } else {
                    entry.title.clone()
                },
                updated_at: entry.updated_at.clone(),
                folder: entry.folder.clone(),
                busy: false,
            });
        }
        rows
    }

    pub(crate) async fn clear_thread(
        &self,
        bot_id: &BotId,
        thread_id: &str,
    ) -> Result<OpenedThread, String> {
        let coven_id = to_coven_id(bot_id)?;
        self.store
            .clear_thread(&coven_id, thread_id)
            .await
            .map_err(|err| err.to_string())?;
        {
            let mut guard = self.threads.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(entry) =
                guard.get_mut(&(bot_id.as_str().to_string(), thread_id.to_string()))
            {
                entry.used_tokens = 0;
                entry.prompt_tokens = None;
                entry.cached_tokens = None;
                save_threads(&self.threads_path, &guard);
            }
        }
        self.open_thread(bot_id, Some(thread_id), None).await
    }

    pub(crate) fn delete_thread(&self, bot_id: &BotId, thread_id: &str) -> DeletedThread {
        let mut guard = self.threads.lock().unwrap_or_else(|p| p.into_inner());
        guard.remove(&(bot_id.as_str().to_string(), thread_id.to_string()));
        save_threads(&self.threads_path, &guard);
        DeletedThread { opened: None }
    }

    pub(crate) async fn models(&self, bot_id: &BotId) -> Result<ModelList, String> {
        let coven_id = to_coven_id(bot_id)?;
        let summary = self
            .store
            .get_bot(&coven_id)
            .await
            .map_err(|err| err.to_string())?;
        resolve_model_list_strict(
            &self.http,
            &self.settings,
            summary.spec.model.as_deref(),
            summary.spec.thinking.as_deref(),
        )
        .await
    }

    pub(crate) async fn set_model(&self, bot_id: &BotId, model: &str) -> Result<ModelList, String> {
        let coven_id = to_coven_id(bot_id)?;
        let summary = self
            .store
            .get_bot(&coven_id)
            .await
            .map_err(|err| err.to_string())?;
        let mut spec = summary.spec;
        spec.model = Some(model.trim().to_string()).filter(|m| !m.is_empty());
        self.store
            .update_bot_spec(&spec)
            .await
            .map_err(|err| err.to_string())?;
        let list = resolve_model_list_best_effort(
            &self.http,
            &self.settings,
            spec.model.as_deref(),
            spec.thinking.as_deref(),
        )
        .await;
        let tracked = {
            let guard = self.threads.lock().unwrap_or_else(|p| p.into_inner());
            guard
                .values()
                .filter(|entry| entry.bot_id == bot_id.as_str())
                .map(|entry| {
                    (
                        entry.thread_id.clone(),
                        entry.used_tokens,
                        entry.prompt_tokens,
                        entry.cached_tokens,
                    )
                })
                .collect::<Vec<_>>()
        };
        for (thread_id, used, prompt, cached) in tracked {
            if let Some(usage) = context_usage(&list.current, used)
                .map(|usage| with_last_call_cache(usage, prompt, cached))
            {
                self.hub.send_event(ServerNotice::Usage {
                    source: TurnSource::Bot {
                        bot_id: bot_id.clone(),
                        thread_id,
                    },
                    used: usage.used,
                    size: usage.size,
                    prompt: usage.prompt,
                    cached: usage.cached,
                });
            }
        }
        Ok(list)
    }

    pub(crate) async fn set_thinking(&self, bot_id: &BotId, level: &str) -> Result<(), String> {
        let coven_id = to_coven_id(bot_id)?;
        let summary = self
            .store
            .get_bot(&coven_id)
            .await
            .map_err(|err| err.to_string())?;
        let mut spec = summary.spec;
        spec.thinking = Some(level.trim().to_string()).filter(|l| !l.is_empty());
        self.store
            .update_bot_spec(&spec)
            .await
            .map_err(|err| err.to_string())
    }

    pub(crate) async fn run_prompt(
        &self,
        bot_id: &BotId,
        thread_id: &str,
        prompt: &str,
        folder: Option<&Path>,
        unattended: bool,
        resume_user: Option<u32>,
    ) -> Result<String, String> {
        let coven_id = to_coven_id(bot_id)?;
        let summary = self
            .store
            .get_bot(&coven_id)
            .await
            .map_err(|err| err.to_string())?;
        let effective_folder = folder
            .map(Path::to_path_buf)
            .or_else(|| {
                self.threads
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .get(&(bot_id.as_str().to_string(), thread_id.to_string()))
                    .and_then(|entry| entry.folder.as_deref().map(PathBuf::from))
            })
            .or_else(|| summary.spec.worktree_path.clone());
        let roster = self.ensure_roster().await?;
        roster.set_credentials(provider_credentials(&self.settings));
        let (approval, callbacks) =
            self.build_turn_bridges(bot_id, thread_id, effective_folder.as_deref());
        let outcome = roster
            .run_turn(BotTurnRequest {
                bot_id: coven_id,
                thread_id: thread_id.to_string(),
                user_text: prompt.to_string(),
                unattended,
                approval: Some(approval),
                callbacks: Some(callbacks),
                resume_user,
            })
            .await
            .map_err(|err| err.to_string())?;
        let reported_used = outcome.usage.map(|u| u64::from(u.prompt_tokens));
        let reported_cached = outcome.usage.map(|u| u64::from(u.cached_tokens));
        let (final_used, prompt_tokens, cached_tokens) = self.record_thread_activity(
            bot_id,
            thread_id,
            Some(prompt),
            effective_folder.as_deref(),
            reported_used,
            reported_cached,
        );
        let active_model = summary
            .spec
            .model
            .as_deref()
            .filter(|m| !m.trim().is_empty())
            .unwrap_or(coven::DEFAULT_MODEL);
        if let Some(usage) = context_usage(active_model, final_used)
            .map(|usage| with_last_call_cache(usage, prompt_tokens, cached_tokens))
        {
            self.hub.send_event(ServerNotice::Usage {
                source: TurnSource::Bot {
                    bot_id: bot_id.clone(),
                    thread_id: thread_id.to_string(),
                },
                used: usage.used,
                size: usage.size,
                prompt: usage.prompt,
                cached: usage.cached,
            });
        }
        Ok(outcome.reply)
    }

    fn build_turn_bridges(
        &self,
        bot_id: &BotId,
        thread_id: &str,
        folder: Option<&Path>,
    ) -> (
        Arc<dyn coven_tools::ApprovalSink>,
        Arc<dyn coven_tools::BotHostCallbacks>,
    ) {
        let root = folder
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.settings.project.clone());
        let approval = Arc::new(BotApprovalBridge {
            bot_id: Some(bot_id.clone()),
            thread_id: thread_id.to_string(),
            active_threads: Arc::clone(&self.active_threads),
            lua: Arc::clone(&self.lua),
            hub: Arc::clone(&self.hub),
            folder: root.clone(),
        });
        let callbacks = Arc::new(BotCallbacksBridge {
            bot_id: bot_id.clone(),
            thread_id: thread_id.to_string(),
            hub: Arc::clone(&self.hub),
            folder: root,
        });
        (approval, callbacks)
    }

    fn record_thread_activity(
        &self,
        bot_id: &BotId,
        thread_id: &str,
        first_prompt: Option<&str>,
        folder: Option<&Path>,
        used_tokens: Option<u64>,
        cached_tokens: Option<u64>,
    ) -> (u64, Option<u64>, Option<u64>) {
        let mut guard = self.threads.lock().unwrap_or_else(|p| p.into_inner());
        let key = (bot_id.as_str().to_string(), thread_id.to_string());
        let fallback_title = first_prompt
            .and_then(|p| p.lines().find(|l| !l.trim().is_empty()))
            .map(|l| l.trim().chars().take(72).collect::<String>())
            .unwrap_or_else(|| bot_id.as_str().to_string());
        let entry = guard.entry(key).or_insert_with(|| StoredBotThread {
            bot_id: bot_id.as_str().to_string(),
            thread_id: thread_id.to_string(),
            title: fallback_title.clone(),
            updated_at: utc_stamp(),
            folder: folder.map(|p| p.display().to_string()),
            used_tokens: 0,
            prompt_tokens: None,
            cached_tokens: None,
        });
        entry.updated_at = utc_stamp();
        if let Some(tokens) = used_tokens {
            entry.used_tokens = tokens;
            entry.prompt_tokens = Some(tokens);
            entry.cached_tokens = cached_tokens;
        }
        if entry.title == bot_id.as_str() && !fallback_title.is_empty() {
            entry.title = fallback_title;
        }
        let final_used = entry.used_tokens;
        let prompt_tokens = entry.prompt_tokens;
        let cached_tokens = entry.cached_tokens;
        save_threads(&self.threads_path, &guard);
        (final_used, prompt_tokens, cached_tokens)
    }
}

fn load_threads(path: &Path) -> BTreeMap<(String, String), StoredBotThread> {
    let Ok(raw) = fs::read_to_string(path) else {
        return BTreeMap::new();
    };
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(&raw) else {
        return BTreeMap::new();
    };
    let mut map = BTreeMap::new();
    for item in items {
        let Some(bot_id) = item.get("bot_id").and_then(Value::as_str) else {
            continue;
        };
        let Some(thread_id) = item.get("thread_id").and_then(Value::as_str) else {
            continue;
        };
        let title = item
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or(bot_id)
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
        let used_tokens = item.get("used_tokens").and_then(Value::as_u64).unwrap_or(0);
        let prompt_tokens = item.get("prompt_tokens").and_then(Value::as_u64);
        let cached_tokens = item.get("cached_tokens").and_then(Value::as_u64);
        map.insert(
            (bot_id.to_string(), thread_id.to_string()),
            StoredBotThread {
                bot_id: bot_id.to_string(),
                thread_id: thread_id.to_string(),
                title,
                updated_at,
                folder,
                used_tokens,
                prompt_tokens,
                cached_tokens,
            },
        );
    }
    map
}

fn save_threads(path: &Path, map: &BTreeMap<(String, String), StoredBotThread>) {
    let items: Vec<Value> = map
        .values()
        .map(|item| {
            json!({
                "bot_id": item.bot_id,
                "thread_id": item.thread_id,
                "title": item.title,
                "updated_at": item.updated_at,
                "folder": item.folder,
                "used_tokens": item.used_tokens,
                "prompt_tokens": item.prompt_tokens,
                "cached_tokens": item.cached_tokens,
            })
        })
        .collect();
    let Ok(serialized) = serde_json::to_string_pretty(&items) else {
        return;
    };
    let tmp = path.with_extension("json.tmp");
    if fs::write(&tmp, serialized).is_ok() {
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
        let _ = fs::rename(&tmp, path);
    }
}

fn resolve_bot_thread_id(thread_id: Option<&str>) -> String {
    match thread_id.filter(|id| !id.is_empty()) {
        Some(id) if id.starts_with("job-") => id.to_string(),
        _ => DEFAULT_THREAD_ID.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use mancer_lua::InMemoryStore;
    use tokio_util::sync::CancellationToken;

    use super::{BotHost, Runtime, resolve_bot_thread_id};

    #[tokio::test]
    async fn lua_bots_are_upserted_and_a_ui_bot_stays() -> Result<(), String> {
        let dir = std::env::temp_dir().join(format!("mancer-bot-lua-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bots")).map_err(|error| error.to_string())?;
        std::fs::write(
            dir.join("config.lua"),
            "mancer.permissions({ preset = \"strict\" })\n",
        )
        .map_err(|error| error.to_string())?;
        std::fs::write(
            dir.join("bots/qa.lua"),
            "mancer.bot({ id = \"qa\", name = \"QA\", vm_mode = \"coding\", role_prompt = \"Find bugs\", wake_prompt = \"Check the build\" })\n",
        )
        .map_err(|error| error.to_string())?;
        let lua = Arc::new(
            Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()))
                .map_err(|error| error.to_string())?,
        );
        let mut settings = crate::Settings::new(dir.clone(), dir.join("sock"));
        settings.config_dir = Some(dir.clone());
        let hub = Arc::new(crate::server::Hub::new(
            dir.clone(),
            Arc::new(crate::titles::Titles::open(Some(&dir))),
        ));
        let host = BotHost::open(&settings, lua, hub, None, CancellationToken::new()).await?;
        let qa = coven::BotId::new("qa").map_err(|error| error.to_string())?;
        let summary = host
            .store
            .get_bot(&qa)
            .await
            .map_err(|error| error.to_string())?;
        assert_eq!(summary.spec.name, "QA");
        assert_eq!(summary.spec.system_prompt, "Find bugs");
        assert_eq!(
            host.wake_prompts
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .get("qa")
                .map(String::as_str),
            Some("Check the build")
        );
        let desk = coven::BotSpec::new(
            coven::BotId::new("desk").map_err(|error| error.to_string())?,
            "Desk",
            coven::VmMode::Coding,
        );
        host.store
            .create_bot(&desk)
            .await
            .map_err(|error| error.to_string())?;
        std::fs::write(
            dir.join("bots/qa.lua"),
            "mancer.bot({ id = \"qa\", name = \"QA2\", vm_mode = \"coding\", role_prompt = \"Find bugs\", wake_prompt = \"Check the build\" })\n",
        )
        .map_err(|error| error.to_string())?;
        host.lua
            .reload_if_changed()
            .map_err(|error| error.to_string())?;
        host.reconcile_lua().await?;
        let summary = host
            .store
            .get_bot(&qa)
            .await
            .map_err(|error| error.to_string())?;
        assert_eq!(summary.spec.name, "QA2");
        let desk_id = coven::BotId::new("desk").map_err(|error| error.to_string())?;
        let kept = host
            .store
            .get_bot(&desk_id)
            .await
            .map_err(|error| error.to_string())?;
        assert_eq!(kept.spec.name, "Desk");
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn bots_use_single_main_chat_unless_opening_job_run() {
        assert_eq!(resolve_bot_thread_id(None), "main");
        assert_eq!(resolve_bot_thread_id(Some("")), "main");
        assert_eq!(resolve_bot_thread_id(Some("bt1")), "main");
        assert_eq!(resolve_bot_thread_id(Some("main")), "main");
        assert_eq!(resolve_bot_thread_id(Some("job-12")), "job-12");
    }
}
