use super::*;

impl Client {
    pub fn services(&self, session: &SessionId) -> Result<Vec<ServiceStatus>, ProtocolError> {
        let value = self.call(
            METHOD_SERVICE_LIST,
            json!({ "session_id": session.as_str() }),
        )?;
        let list: ServiceList = serde_json::from_value(value)
            .map_err(|source| ProtocolError::Json(source.to_string()))?;
        Ok(list.services)
    }

    pub fn service_logs(
        &self,
        session: &SessionId,
        service_id: &str,
    ) -> Result<String, ProtocolError> {
        let value = self.call(
            METHOD_SERVICE_LOGS,
            json!({ "session_id": session.as_str(), "service_id": service_id }),
        )?;
        let logs: ServiceLogs = serde_json::from_value(value)
            .map_err(|source| ProtocolError::Json(source.to_string()))?;
        Ok(logs.text)
    }

    pub fn service_start(
        &self,
        session: &SessionId,
        name: &str,
        project: &str,
        run: &str,
    ) -> Result<ServiceStatus, ProtocolError> {
        let value = self.call(
            METHOD_SERVICE_START,
            json!({
                "session_id": session.as_str(),
                "name": name,
                "project": project,
                "run": run,
            }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub fn service_stop(&self, session: &SessionId, service_id: &str) -> Result<(), ProtocolError> {
        self.call(
            METHOD_SERVICE_STOP,
            json!({ "session_id": session.as_str(), "service_id": service_id }),
        )?;
        Ok(())
    }

    pub fn service_restart(
        &self,
        session: &SessionId,
        service_id: &str,
    ) -> Result<(), ProtocolError> {
        self.call(
            METHOD_SERVICE_RESTART,
            json!({ "session_id": session.as_str(), "service_id": service_id }),
        )?;
        Ok(())
    }

    pub fn service_persist(
        &self,
        session: &SessionId,
        service_id: &str,
    ) -> Result<(), ProtocolError> {
        self.call(
            METHOD_SERVICE_PERSIST,
            json!({ "session_id": session.as_str(), "service_id": service_id }),
        )?;
        Ok(())
    }

    /// Change the crash-restart policy of one service.
    pub fn service_set(
        &self,
        session: &SessionId,
        service_id: &str,
        restart: ServiceRestart,
    ) -> Result<ServiceStatus, ProtocolError> {
        let value = self.call(
            METHOD_SERVICE_SET,
            json!({
                "session_id": session.as_str(),
                "service_id": service_id,
                "restart": restart,
            }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub fn reviews(
        &self,
        session: &SessionId,
        folder: &str,
    ) -> Result<Vec<ReviewRow>, ProtocolError> {
        let value = self.call(
            METHOD_REVIEW_LIST,
            json!({ "session_id": session.as_str(), "folder": folder }),
        )?;
        let list: ReviewList = serde_json::from_value(value)
            .map_err(|source| ProtocolError::Json(source.to_string()))?;
        Ok(list.reviews)
    }

    pub fn review_diff(
        &self,
        session: &SessionId,
        folder: &str,
        id: &str,
    ) -> Result<String, ProtocolError> {
        let value = self.call(
            METHOD_REVIEW_DIFF,
            json!({ "session_id": session.as_str(), "folder": folder, "id": id }),
        )?;
        let diff: ReviewDiff = serde_json::from_value(value)
            .map_err(|source| ProtocolError::Json(source.to_string()))?;
        Ok(diff.diff)
    }

    pub fn review_accept(
        &self,
        session: &SessionId,
        folder: &str,
        id: &str,
    ) -> Result<String, ProtocolError> {
        let value = self.call(
            METHOD_REVIEW_ACCEPT,
            json!({ "session_id": session.as_str(), "folder": folder, "id": id }),
        )?;
        Ok(value
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string())
    }

    pub fn worktree_config(&self, session: &SessionId) -> Result<WorktreeConfig, ProtocolError> {
        let value = self.call(
            METHOD_WORKTREE_GET,
            json!({ "session_id": session.as_str() }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub fn worktree_cleanup(&self, session: &SessionId) -> Result<u32, ProtocolError> {
        let value = self.call(
            METHOD_WORKTREE_CLEANUP,
            json!({ "session_id": session.as_str() }),
        )?;
        Ok(value.get("removed").and_then(Value::as_u64).unwrap_or(0) as u32)
    }

    pub fn review_toss(
        &self,
        session: &SessionId,
        folder: &str,
        id: &str,
    ) -> Result<(), ProtocolError> {
        self.call(
            METHOD_REVIEW_TOSS,
            json!({ "session_id": session.as_str(), "folder": folder, "id": id }),
        )?;
        Ok(())
    }

    pub fn job_run(&self, session: &SessionId, id: &str) -> Result<(), ProtocolError> {
        self.call(
            METHOD_JOB_RUN,
            json!({ "session_id": session.as_str(), "id": id }),
        )?;
        Ok(())
    }

    pub fn job_pause(&self, session: &SessionId, id: &str) -> Result<(), ProtocolError> {
        self.call(
            METHOD_JOB_PAUSE,
            json!({ "session_id": session.as_str(), "id": id }),
        )?;
        Ok(())
    }

    pub fn job_resume(&self, session: &SessionId, id: &str) -> Result<(), ProtocolError> {
        self.call(
            METHOD_JOB_RESUME,
            json!({ "session_id": session.as_str(), "id": id }),
        )?;
        Ok(())
    }

    pub fn job_save(&self, session: &SessionId, draft: &JobSave) -> Result<(), ProtocolError> {
        self.call(
            METHOD_JOB_SAVE,
            json!({
                "session_id": session.as_str(),
                "name": draft.name,
                "when": draft.when,
                "catch_up": draft.catch_up,
                "overlap": draft.overlap,
                "rate": draft.rate,
                "prompt": draft.prompt,
                "project": draft.project,
                "agent": draft.agent,
                "worktree": draft.worktree,
                "previous": draft.previous,
            }),
        )?;
        Ok(())
    }

    pub fn job_remove(&self, session: &SessionId, id: &str) -> Result<(), ProtocolError> {
        self.call(
            METHOD_JOB_REMOVE,
            json!({ "session_id": session.as_str(), "id": id }),
        )?;
        Ok(())
    }

    pub fn bots(&self, session: &SessionId) -> Result<Vec<BotSummary>, ProtocolError> {
        let value = self.call(METHOD_BOT_LIST, json!({ "session_id": session.as_str() }))?;
        let list: BotList = serde_json::from_value(value)
            .map_err(|source| ProtocolError::Json(source.to_string()))?;
        Ok(list.bots)
    }

    pub fn bot_save(
        &self,
        session: &SessionId,
        bot: &BotConfig,
    ) -> Result<BotSummary, ProtocolError> {
        let value = self.call(
            METHOD_BOT_SAVE,
            json!({ "session_id": session.as_str(), "bot": bot }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub fn bot_delete(&self, session: &SessionId, bot_id: &BotId) -> Result<(), ProtocolError> {
        self.call(
            METHOD_BOT_DELETE,
            json!({ "session_id": session.as_str(), "bot_id": bot_id }),
        )?;
        Ok(())
    }

    pub fn bot_wake(
        &self,
        session: &SessionId,
        bot_id: &BotId,
        prompt: Option<&str>,
    ) -> Result<(), ProtocolError> {
        let mut params = json!({
            "session_id": session.as_str(),
            "bot_id": bot_id,
        });
        if let Some(prompt) = prompt.filter(|prompt| !prompt.is_empty()) {
            params["prompt"] = json!(prompt);
        }
        self.call(METHOD_BOT_WAKE, params)?;
        Ok(())
    }

    pub fn bot_pause(&self, session: &SessionId, bot_id: &BotId) -> Result<(), ProtocolError> {
        self.call(
            METHOD_BOT_PAUSE,
            json!({ "session_id": session.as_str(), "bot_id": bot_id }),
        )?;
        Ok(())
    }

    pub fn bot_live_view(
        &self,
        session: &SessionId,
        bot_id: &BotId,
        interactive: bool,
    ) -> Result<LiveViewOpened, ProtocolError> {
        let value = self.call(
            METHOD_BOT_LIVE_VIEW,
            json!({
                "session_id": session.as_str(),
                "bot_id": bot_id,
                "interactive": interactive,
            }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub fn bot_release_takeover(
        &self,
        session: &SessionId,
        bot_id: &BotId,
    ) -> Result<(), ProtocolError> {
        self.call(
            METHOD_BOT_RELEASE_TAKEOVER,
            json!({ "session_id": session.as_str(), "bot_id": bot_id }),
        )?;
        Ok(())
    }

    /// List one directory under `folder`.
    pub fn fs_list(
        &self,
        session: &SessionId,
        folder: &str,
        path: &str,
    ) -> Result<FsListing, ProtocolError> {
        let value = self.call(
            METHOD_FS_LIST,
            json!({
                "session_id": session.as_str(),
                "folder": folder,
                "path": path,
            }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    /// Read one text file under `folder`.
    pub fn fs_read(
        &self,
        session: &SessionId,
        folder: &str,
        path: &str,
    ) -> Result<FsFile, ProtocolError> {
        let value = self.call(
            METHOD_FS_READ,
            json!({
                "session_id": session.as_str(),
                "folder": folder,
                "path": path,
            }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    /// Write one text file under `folder`. `expected_version` rejects a stale editor.
    pub fn fs_write(
        &self,
        session: &SessionId,
        folder: &str,
        path: &str,
        text: &str,
        expected_version: Option<&str>,
    ) -> Result<FsWritten, ProtocolError> {
        let mut params = json!({
            "session_id": session.as_str(),
            "folder": folder,
            "path": path,
            "text": text,
        });
        if let Some(version) = expected_version {
            params["expected_version"] = json!(version);
        }
        let value = self.call(METHOD_FS_WRITE, params)?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }
}
