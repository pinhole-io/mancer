use super::*;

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
}
