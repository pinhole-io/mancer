use super::*;

impl ChiefHost {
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
}

pub(super) fn resolve_chief_thread_id(thread_id: Option<&str>) -> String {
    match thread_id.filter(|id| !id.is_empty()) {
        Some(id) if id.starts_with("job-") => id.to_string(),
        _ => CHIEF_DEFAULT_THREAD.to_string(),
    }
}
