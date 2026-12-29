use super::*;

impl BotHost {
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

    pub(super) fn build_turn_bridges(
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
}
