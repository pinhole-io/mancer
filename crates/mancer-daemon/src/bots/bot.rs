use super::*;

impl BotHost {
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
}
