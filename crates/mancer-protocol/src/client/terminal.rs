use super::*;

impl Client {
    /// Start a shell in `folder`.
    pub fn terminal_open(
        &self,
        session: &SessionId,
        folder: &str,
        cols: u16,
        rows: u16,
    ) -> Result<TerminalOpened, ProtocolError> {
        let value = self.call(
            METHOD_TERMINAL_OPEN,
            json!({
                "session_id": session.as_str(),
                "folder": folder,
                "cols": cols,
                "rows": rows,
            }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    /// Send bytes to a live terminal. The frame carries base64.
    pub fn terminal_write(
        &self,
        session: &SessionId,
        terminal_id: &str,
        data: &[u8],
    ) -> Result<(), ProtocolError> {
        let encoded = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, data);
        self.call(
            METHOD_TERMINAL_WRITE,
            json!({
                "session_id": session.as_str(),
                "terminal_id": terminal_id,
                "data": encoded,
            }),
        )?;
        Ok(())
    }

    /// Resize a live terminal.
    pub fn terminal_resize(
        &self,
        session: &SessionId,
        terminal_id: &str,
        cols: u16,
        rows: u16,
    ) -> Result<(), ProtocolError> {
        self.call(
            METHOD_TERMINAL_RESIZE,
            json!({
                "session_id": session.as_str(),
                "terminal_id": terminal_id,
                "cols": cols,
                "rows": rows,
            }),
        )?;
        Ok(())
    }

    /// Stop a live terminal.
    pub fn terminal_close(
        &self,
        session: &SessionId,
        terminal_id: &str,
    ) -> Result<(), ProtocolError> {
        self.call(
            METHOD_TERMINAL_CLOSE,
            json!({ "session_id": session.as_str(), "terminal_id": terminal_id }),
        )?;
        Ok(())
    }

    pub fn wait_event(&self, timeout: Duration) -> Result<Option<ServerNotice>, ProtocolError> {
        let guard = lock(&self.shared.events);
        let (mut guard, _) = self
            .shared
            .event_cv
            .wait_timeout_while(guard, timeout, |queue| {
                queue.is_empty() && self.shared.alive.load(Ordering::Relaxed)
            })
            .unwrap_or_else(|poison| poison.into_inner());
        if let Some(event) = guard.pop_front() {
            return Ok(Some(event));
        }
        if !self.shared.alive.load(Ordering::Relaxed) {
            return Err(ProtocolError::Disconnected);
        }
        Ok(None)
    }

    pub(super) fn call(&self, method: &str, params: Value) -> Result<Value, ProtocolError> {
        let id = self.shared.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        lock(&self.shared.pending).insert(id, tx);
        let bytes = encode_request(id, method, params)?;
        {
            let mut writer = lock(&self.shared.writer);
            write_frame(&mut *writer, &bytes)?;
        }
        match rx.recv() {
            Ok(Pending::Ready(value)) => Ok(value),
            Ok(Pending::Failed(message)) => Err(ProtocolError::Message(message)),
            Err(_) => Err(ProtocolError::Disconnected),
        }
    }
}
