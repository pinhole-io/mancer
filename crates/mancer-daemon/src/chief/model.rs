use super::*;

impl ChiefHost {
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
}

pub(super) fn save_state(path: &Path, state: &PersistedChiefState) {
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
