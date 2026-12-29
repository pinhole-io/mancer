use super::*;

impl BotHost {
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

    pub(super) fn record_thread_activity(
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
