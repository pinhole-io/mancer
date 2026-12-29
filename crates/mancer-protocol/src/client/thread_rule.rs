use super::*;

impl Client {
    pub fn threads(&self, session: &SessionId) -> Result<Vec<ThreadRow>, ProtocolError> {
        let value = self.call(METHOD_THREADS, json!({ "session_id": session.as_str() }))?;
        let list: ThreadList = serde_json::from_value(value)
            .map_err(|source| ProtocolError::Json(source.to_string()))?;
        Ok(list.threads)
    }

    pub fn open_thread(
        &self,
        session: &SessionId,
        target: &OpenTarget,
        folder: Option<&str>,
    ) -> Result<OpenedThread, ProtocolError> {
        self.open_workspace(session, target, folder, None)
    }

    pub fn open_workspace(
        &self,
        session: &SessionId,
        target: &OpenTarget,
        folder: Option<&str>,
        workspace: Option<&WorkspacePlan>,
    ) -> Result<OpenedThread, ProtocolError> {
        let mut params = json!({
            "session_id": session.as_str(),
            "target": target,
        });
        if let Some(folder) = folder.filter(|folder| !folder.is_empty()) {
            params["folder"] = json!(folder);
        }
        if let Some(workspace) = workspace {
            params["workspace"] = serde_json::to_value(workspace)
                .map_err(|source| ProtocolError::Json(source.to_string()))?;
        }
        let value = self.call(METHOD_OPEN, params)?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub fn models(
        &self,
        session: &SessionId,
        target: &TurnSource,
    ) -> Result<ModelList, ProtocolError> {
        let value = self.call(
            METHOD_MODELS,
            json!({ "session_id": session.as_str(), "target": target }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub fn set_model(
        &self,
        session: &SessionId,
        target: &TurnSource,
        model: &str,
    ) -> Result<ModelList, ProtocolError> {
        let value = self.call(
            METHOD_MODEL,
            json!({
                "session_id": session.as_str(),
                "target": target,
                "model": model,
            }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub fn set_thinking(
        &self,
        session: &SessionId,
        target: &TurnSource,
        level: &str,
    ) -> Result<(), ProtocolError> {
        self.call(
            METHOD_THINKING,
            json!({
                "session_id": session.as_str(),
                "target": target,
                "level": level,
            }),
        )?;
        Ok(())
    }

    pub fn delete_thread(
        &self,
        session: &SessionId,
        target: &TurnSource,
    ) -> Result<Option<OpenedThread>, ProtocolError> {
        let value = self.call(
            METHOD_DELETE,
            json!({
                "session_id": session.as_str(),
                "target": target,
            }),
        )?;
        let deleted: DeletedThread = serde_json::from_value(value)
            .map_err(|source| ProtocolError::Json(source.to_string()))?;
        Ok(deleted.opened)
    }

    pub fn clear_thread(
        &self,
        session: &SessionId,
        target: &TurnSource,
    ) -> Result<OpenedThread, ProtocolError> {
        let value = self.call(
            METHOD_CLEAR,
            json!({
                "session_id": session.as_str(),
                "target": target,
            }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub fn config_get(&self, session: &SessionId) -> Result<AgentSection, ProtocolError> {
        let value = self.call(
            METHOD_CONFIG_GET,
            json!({ "session_id": session.as_str(), "section": "agents" }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub fn config_set(
        &self,
        session: &SessionId,
        agents: &[AgentConfig],
    ) -> Result<AgentSection, ProtocolError> {
        let rows = agents
            .iter()
            .map(|agent| json!({ "name": agent.name, "argv": agent.argv }))
            .collect::<Vec<_>>();
        let value = self.call(
            METHOD_CONFIG_SET,
            json!({
                "session_id": session.as_str(),
                "section": "agents",
                "agents": rows,
            }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub fn features_get(&self, session: &SessionId) -> Result<FeatureFlags, ProtocolError> {
        let value = self.call(
            METHOD_FEATURES_GET,
            json!({ "session_id": session.as_str() }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub fn features_set(
        &self,
        session: &SessionId,
        flags: FeatureFlags,
    ) -> Result<FeatureFlags, ProtocolError> {
        let value = self.call(
            METHOD_FEATURES_SET,
            json!({
                "session_id": session.as_str(),
                "services": flags.services,
                "reviews": flags.reviews,
                "jobs": flags.jobs,
                "bots": flags.bots,
            }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub fn permissions_get(&self, session: &SessionId) -> Result<AskMode, ProtocolError> {
        let value = self.call(
            METHOD_PERMISSIONS_GET,
            json!({ "session_id": session.as_str() }),
        )?;
        mode_from_value(value)
    }

    pub fn permissions_set(
        &self,
        session: &SessionId,
        mode: AskMode,
    ) -> Result<AskMode, ProtocolError> {
        let value = self.call(
            METHOD_PERMISSIONS_SET,
            json!({
                "session_id": session.as_str(),
                "mode": mode.as_str(),
            }),
        )?;
        mode_from_value(value)
    }

    pub fn rules_list(&self, session: &SessionId) -> Result<Vec<PromptRule>, ProtocolError> {
        let value = self.call(METHOD_RULES_LIST, json!({ "session_id": session.as_str() }))?;
        rules_from_value(value)
    }

    pub fn rules_put(
        &self,
        session: &SessionId,
        rule: &PromptRule,
        previous_id: Option<&str>,
    ) -> Result<Vec<PromptRule>, ProtocolError> {
        let value = self.call(
            METHOD_RULES_PUT,
            json!({
                "session_id": session.as_str(),
                "id": rule.id,
                "previous_id": previous_id,
                "mode": rule.mode.as_str(),
                "description": rule.description,
                "paths": rule.paths,
                "body": rule.body,
            }),
        )?;
        rules_from_value(value)
    }

    pub fn rules_delete(
        &self,
        session: &SessionId,
        id: &str,
    ) -> Result<Vec<PromptRule>, ProtocolError> {
        let value = self.call(
            METHOD_RULES_DELETE,
            json!({
                "session_id": session.as_str(),
                "id": id,
            }),
        )?;
        rules_from_value(value)
    }

    pub fn setup_status(&self, session: &SessionId) -> Result<SetupStatus, ProtocolError> {
        let value = self.call(
            METHOD_SETUP_STATUS,
            json!({ "session_id": session.as_str() }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub fn thread_log(
        &self,
        session: &SessionId,
        target: &TurnSource,
        after: u64,
        limit: u32,
    ) -> Result<ThreadLogPage, ProtocolError> {
        let value = self.call(
            METHOD_THREAD_LOG,
            json!({
                "session_id": session.as_str(),
                "target": target,
                "after": after,
                "limit": limit,
            }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub fn thread_rewind(
        &self,
        session: &SessionId,
        target: &TurnSource,
        seq: u64,
    ) -> Result<ThreadRewind, ProtocolError> {
        let value = self.call(
            METHOD_THREAD_REWIND,
            json!({
                "session_id": session.as_str(),
                "target": target,
                "seq": seq,
            }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub fn thread_comment(
        &self,
        session: &SessionId,
        target: &TurnSource,
        parent: u64,
        text: &str,
    ) -> Result<LogRecord, ProtocolError> {
        let value = self.call(
            METHOD_THREAD_COMMENT,
            json!({
                "session_id": session.as_str(),
                "target": target,
                "parent": parent,
                "text": text,
            }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub fn thread_mount(
        &self,
        session: &SessionId,
        target: &TurnSource,
    ) -> Result<ThreadMount, ProtocolError> {
        let value = self.call(
            METHOD_THREAD_MOUNT,
            json!({ "session_id": session.as_str(), "target": target }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }
}
