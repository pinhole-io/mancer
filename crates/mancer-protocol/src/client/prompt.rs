use super::*;

impl Client {
    pub fn connect(path: &Path) -> Result<Self, ProtocolError> {
        let stream = UnixStream::connect(path).map_err(|source| ProtocolError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let reader_stream = stream.try_clone().map_err(|source| ProtocolError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let alive = Arc::new(AtomicBool::new(true));
        let shared = Arc::new(Shared {
            writer: Mutex::new(stream),
            events: Mutex::new(VecDeque::new()),
            event_cv: Condvar::new(),
            pending: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(1),
            alive: Arc::clone(&alive),
            reader: Mutex::new(None),
        });
        let thread_shared = Arc::clone(&shared);
        let handle = std::thread::Builder::new()
            .name("mancer-protocol".to_string())
            .spawn(move || read_loop(reader_stream, thread_shared, alive))
            .map_err(|source| ProtocolError::Io {
                path: path.to_path_buf(),
                source,
            })?;
        *lock(&shared.reader) = Some(handle);
        Ok(Self { shared })
    }

    pub fn session_start(&self) -> Result<SessionStarted, ProtocolError> {
        let value = self.call(METHOD_START, json!({}))?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub fn prompt(
        &self,
        session: &SessionId,
        target: &TurnSource,
        text: &str,
    ) -> Result<(), ProtocolError> {
        self.prompt_from(session, target, text, None)
    }

    pub fn prompt_from(
        &self,
        session: &SessionId,
        target: &TurnSource,
        text: &str,
        resume_user: Option<u32>,
    ) -> Result<(), ProtocolError> {
        let mut params = json!({
            "session_id": session.as_str(),
            "target": target,
            "text": text,
        });
        if let Some(index) = resume_user {
            params["resume_user"] = json!(index);
        }
        self.call(METHOD_PROMPT, params)?;
        Ok(())
    }

    pub fn cancel(&self, session: &SessionId, target: &TurnSource) -> Result<(), ProtocolError> {
        self.call(
            METHOD_CANCEL,
            json!({
                "session_id": session.as_str(),
                "target": target,
            }),
        )?;
        Ok(())
    }

    pub fn decide(
        &self,
        session: &SessionId,
        request: &RequestId,
        decision: Decision,
    ) -> Result<(), ProtocolError> {
        self.call(
            METHOD_DECIDE,
            json!({
                "session_id": session.as_str(),
                "request_id": request.as_str(),
                "decision": decision.as_str(),
            }),
        )?;
        Ok(())
    }

    pub fn approvals(&self, session: &SessionId) -> Result<Vec<PermissionRequest>, ProtocolError> {
        let value = self.call(
            METHOD_APPROVAL_LIST,
            json!({ "session_id": session.as_str() }),
        )?;
        let list: ApprovalList = serde_json::from_value(value)
            .map_err(|source| ProtocolError::Json(source.to_string()))?;
        Ok(list.approvals)
    }

    pub fn questions(&self, session: &SessionId) -> Result<Vec<QuestionRequest>, ProtocolError> {
        let value = self.call(
            METHOD_QUESTION_LIST,
            json!({ "session_id": session.as_str() }),
        )?;
        let list: QuestionList = serde_json::from_value(value)
            .map_err(|source| ProtocolError::Json(source.to_string()))?;
        Ok(list.questions)
    }

    pub fn answer(
        &self,
        session: &SessionId,
        request: &RequestId,
        answer: &QuestionAnswer,
    ) -> Result<(), ProtocolError> {
        let params = match answer {
            QuestionAnswer::Cancel => json!({
                "session_id": session.as_str(),
                "request_id": request.as_str(),
                "cancel": true,
            }),
            QuestionAnswer::Text(text) => json!({
                "session_id": session.as_str(),
                "request_id": request.as_str(),
                "text": text,
            }),
        };
        self.call(METHOD_ANSWER, params)?;
        Ok(())
    }

    pub fn setup_save_key(
        &self,
        session: &SessionId,
        key: &SetupKey,
    ) -> Result<SetupStatus, ProtocolError> {
        let provider = match key.provider {
            crate::message::SetupProvider::OpenAi => "openai",
            crate::message::SetupProvider::Gateway => "gateway",
        };
        let value = self.call(
            METHOD_SETUP_SAVE_KEY,
            json!({
                "session_id": session.as_str(),
                "provider": provider,
                "api_key": key.api_key,
                "base_url": key.base_url,
            }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub fn paths(
        &self,
        session: &SessionId,
        folder: &str,
        query: &str,
    ) -> Result<Vec<String>, ProtocolError> {
        let value = self.call(
            METHOD_PATHS,
            json!({
                "session_id": session.as_str(),
                "folder": folder,
                "query": query,
            }),
        )?;
        let list: PathList = serde_json::from_value(value)
            .map_err(|source| ProtocolError::Json(source.to_string()))?;
        Ok(list.paths)
    }
}
