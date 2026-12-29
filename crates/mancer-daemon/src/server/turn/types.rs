use super::*;

#[derive(Clone)]
pub(super) struct TurnLog {
    pub(super) state: Arc<Mutex<TurnState>>,
}

impl TurnLog {
    pub(super) fn open(
        log: &crate::thread_log::ThreadLog,
        agent: &str,
        thread_id: &str,
        folder: &Path,
        prompt: &str,
    ) -> Self {
        let review_id = crate::review::worktree_id(folder).unwrap_or_default();
        let turn = Self {
            state: Arc::new(Mutex::new(TurnState {
                log: log.clone(),
                agent: agent.to_string(),
                thread_id: thread_id.to_string(),
                folder: folder.to_path_buf(),
                review_id,
                pending_kind: None,
                pending: String::new(),
                checkpoints: 0,
                finished: false,
            })),
        };
        turn.push(LogKind::User, &mancer_protocol::visible_user_text(prompt));
        turn
    }

    pub(super) fn push(&self, kind: LogKind, text: &str) {
        if text.is_empty() {
            return;
        }
        let mut state = lock(&self.state);
        if state.pending_kind == Some(kind) {
            state.pending.push_str(text);
            return;
        }
        state.flush();
        state.pending_kind = Some(kind);
        state.pending = text.to_string();
    }

    pub(super) fn tool(
        &self,
        title: &str,
        tool_id: &str,
        input: &str,
        output: &str,
        changes: &[FileChange],
    ) {
        let mut state = lock(&self.state);
        state.flush();
        let mut text = title.to_string();
        if !input.is_empty() {
            text.push('\n');
            text.push_str(input);
        }
        if !output.is_empty() {
            text.push('\n');
            text.push_str(output);
        }
        let _ = state.append_changes(LogKind::Tool, &text, tool_id, changes);
        state.checkpoint();
    }
}

impl Drop for TurnLog {
    fn drop(&mut self) {
        let mut state = lock(&self.state);
        if state.finished {
            return;
        }
        state.finished = true;
        state.flush();
        state.checkpoint();
    }
}

pub(super) struct TurnSourceGuard<'a> {
    pub(super) hub: &'a Hub,
    pub(super) source: TurnSource,
    pub(super) active: bool,
}

impl<'a> TurnSourceGuard<'a> {
    pub(super) fn new(hub: &'a Hub, source: TurnSource) -> Self {
        Self {
            hub,
            source,
            active: true,
        }
    }

    pub(super) fn release(&mut self) {
        if self.active {
            self.active = false;
            self.hub.end_turn_source(&self.source);
        }
    }
}

impl Drop for TurnSourceGuard<'_> {
    fn drop(&mut self) {
        self.release();
    }
}
