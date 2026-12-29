use super::*;

impl Desk {
    pub(super) fn replace_approvals(&mut self, list: Vec<PermissionRequest>) {
        self.turn_router().replace_approvals(list);
    }

    pub(super) fn resolve_approval(&mut self, request_id: &RequestId, decision: Decision) {
        self.turn_router().resolve_approval(request_id, decision);
    }

    pub(super) fn replace_questions(&mut self, list: Vec<QuestionRequest>) {
        self.questions.clear();
        for request in list {
            self.questions
                .insert(super::super::QuestionKey(request.id.clone()), request);
        }
        self.answering.retain(|id| {
            self.questions
                .contains_key(&super::super::QuestionKey(id.clone()))
        });
    }

    pub(super) fn resolve_question(&mut self, request_id: &RequestId) {
        self.answering.remove(request_id);
        self.questions
            .remove(&super::super::QuestionKey(request_id.clone()));
        if self.question_input_id.as_ref() == Some(request_id) {
            self.question_input_id = None;
        }
    }

    pub(super) fn on_bot_deleted(&mut self, bot_id: BotId, cx: &mut Context<Self>) {
        self.bots.retain(|bot| bot.config.id != bot_id);
        self.takeovers.remove(&bot_id);
        self.live_views.remove(&bot_id);
        self.runs.retain(
            |target, _| !matches!(target, TurnSource::Bot { bot_id: id, .. } if id == &bot_id),
        );
        self.thread.seen.retain(
            |target, _| !matches!(target, TurnSource::Bot { bot_id: id, .. } if id == &bot_id),
        );
        self.thread.threads.retain(
            |row| !matches!(&row.target, TurnSource::Bot { bot_id: id, .. } if id == &bot_id),
        );
        if self.bot_builder.selected_id.as_ref() == Some(&bot_id) {
            self.bot_builder.selected_id = None;
            self.bot_builder.vm_mode = mancer_protocol::BotVmMode::Coding;
            self.bot_builder.model.clear();
            self.bot_builder.thinking.clear();
            self.bot_builder.error.clear();
            self.bot_builder.saved_note = "Deleted.".to_string();
            self.bot_builder.fields_dirty = true;
            self.bot_builder.pickers_dirty = true;
        }
        cx.emit(DeskEvent::NotifySuccess("Bot deleted.".into()));
        if self.active_bot_id().as_ref() == Some(&bot_id) {
            self.set_thread_target(None);
            self.thread.pending_target = None;
            self.thread.chosen = false;
            self.thread.folder = self.thread.default_project.clone();
            self.preview = "New thread".to_string();
            self.lines.clear();
            self.pickers_dirty = true;
            self.sync_workspace_after_target_change();
        }
    }

    pub(super) fn on_live_view_opened(&mut self, bot_id: BotId, opened: LiveViewOpened) {
        if opened.interactive {
            let entry = self
                .takeovers
                .entry(bot_id.clone())
                .or_insert_with(|| TakeoverState {
                    bot_id: bot_id.clone(),
                    thread_id: None,
                    reason: "Interactive takeover".to_string(),
                    view_url: opened.view_url.clone(),
                    ws_url: Some(opened.ws_url.clone()),
                });
            entry.view_url = opened.view_url.clone();
            entry.ws_url = Some(opened.ws_url.clone());
        }
        self.live_views.insert(bot_id, opened);
        self.start_error.clear();
    }

    pub(super) fn fail_call(&mut self, message: String) {
        if self.picking {
            self.picking = false;
            self.retargeting = false;
            self.queued = None;
            if let Some(previous) = self.retire.take() {
                self.set_thread_target(Some(previous.clone()));
                self.thread.pending_target = Some(OpenTarget::from(previous));
            }
            self.thread.chosen = false;
            self.thread.keep_choice = false;
        }
        if self.expect_roster {
            self.settings_error = message;
            self.expect_roster = false;
            self.saving_agents = false;
            self.setup_advance_agents = false;
        } else if !has_conversation(&self.lines) {
            self.start_error = message;
        } else {
            self.push_note(message);
        }
    }

    pub(in super::super) fn load(&mut self, loaded: Loaded) {
        if self.worktree_config.is_none() {
            self.link.worktree_get();
        }
        if valid_host_folder(&loaded.default_project) {
            self.thread.default_project = Some(loaded.default_project);
        }
        if self.thread.target.is_none() && self.thread.folder.is_none() && self.can_pick_folder() {
            self.thread.folder = self.thread.default_project.clone();
        }
        self.thread.threads = keep_titles(&self.thread.threads, loaded.threads);
        if self.open_ticket == 0
            && let Some(opened) = loaded.opened
        {
            match opened {
                Ok(opened) => self.show_thread(opened),
                Err(message) if has_conversation(&self.lines) => self.push_note(message),
                Err(message) => self.start_error = message,
            }
        }
        if let Some(models) = loaded.models {
            match models {
                Ok(list) => {
                    self.model = list.current;
                    self.thinking = list.thinking;
                    self.models = list.models;
                    self.levels = list.levels;
                    self.pickers_dirty = true;
                }
                Err(message) if has_conversation(&self.lines) && self.model.is_empty() => {
                    self.push_note(message);
                }
                Err(_) => {}
            }
        }
    }

    pub(in super::super) fn deleted(&mut self, target: TurnSource, opened: Option<OpenedThread>) {
        let quiet = self.quiet_delete.as_ref() == Some(&target);
        self.thread.threads.retain(|row| row.target != target);
        self.thread.seen.remove(&target);
        self.turn_outcomes.remove(&target);
        self.commands.remove(&target);
        self.plans.remove(&target);
        self.usages.remove(&target);
        if quiet {
            self.quiet_delete = None;
        }
        if quiet || self.thread.target.as_ref() != Some(&target) {
            return;
        }
        if let Some(opened) = opened {
            self.show_thread(opened);
            return;
        }
        self.set_thread_target(None);
        self.thread.pending_target = None;
        self.thread.chosen = false;
        self.thread.folder = self.thread.default_project.clone();
        self.preview = "New thread".to_string();
        self.lines.clear();
        self.pickers_dirty = true;
        self.sync_workspace_after_target_change();
    }

    pub(in super::super) fn cleared(&mut self, previous: TurnSource, opened: OpenedThread) {
        self.runs.remove(&previous);
        self.thread.seen.remove(&previous);
        self.turn_outcomes.remove(&previous);
        self.commands.remove(&previous);
        self.plans.remove(&previous);
        self.usages.remove(&previous);
        self.thread.threads.retain(|row| row.target != previous);
        self.queued = None;
        self.lines.clear();
        self.tools.clear();
        self.tool_open = None;
        self.open_tool = None;
        self.agent_open = None;
        self.thinking_open.clear();
        self.show_thread(opened);
    }
}

impl TurnRouter<'_> {
    pub(super) fn has_approval_for(&self, target: &TurnSource) -> bool {
        self.approvals
            .values()
            .any(|req| req.source.as_turn_source().as_ref() == Some(target))
    }

    pub(super) fn trim_active(&mut self) {
        trim_active_lines(
            self.lines,
            self.tools,
            self.tool_open,
            self.open_tool,
            self.agent_open,
        );
    }

    pub(super) fn ensure_active_run_entry(
        &mut self,
        source: &TurnSource,
        active_view: bool,
    ) -> bool {
        if self.runs.contains_key(source) {
            return true;
        }
        if self.runs.len() >= MAX_CONCURRENT_RUNS {
            return false;
        }
        if active_view {
            self.runs.insert(
                source.clone(),
                ActiveRun {
                    title: self.preview.to_string(),
                    lines: Vec::new(),
                    tools: ToolFace::new(),
                    held: String::new(),
                    tool_open: None,
                    open_tool: None,
                    agent_open: None,
                    parked: false,
                    seeded_from_history: true,
                    received_chunk: false,
                },
            );
            return true;
        }
        let seeded = self.thread.seen.get(source);
        let title = seeded
            .map(|item| item.title.clone())
            .or_else(|| {
                self.thread
                    .threads
                    .iter()
                    .find(|row| &row.target == source)
                    .map(|row| row.title.clone())
            })
            .unwrap_or_else(|| "New thread".to_string());
        let lines = seeded.map(|item| item.lines.clone()).unwrap_or_default();
        self.runs.insert(
            source.clone(),
            ActiveRun {
                title,
                lines,
                tools: ToolFace::new(),
                held: String::new(),
                tool_open: None,
                open_tool: None,
                agent_open: None,
                parked: true,
                seeded_from_history: seeded.is_some(),
                received_chunk: false,
            },
        );
        true
    }

    pub(super) fn replace_approvals(&mut self, list: Vec<PermissionRequest>) {
        self.approvals.clear();
        for request in list {
            self.approvals
                .insert(ApprovalKey(request.id.clone()), request);
        }
        self.deciding
            .retain(|id| self.approvals.contains_key(&ApprovalKey(id.clone())));
    }

    pub(super) fn resolve_approval(&mut self, request_id: &RequestId, _decision: Decision) {
        self.deciding.remove(request_id);
        let Some(removed) = self.approvals.remove(&ApprovalKey(request_id.clone())) else {
            return;
        };
        let Some(target) = removed.source.as_turn_source() else {
            return;
        };
        if self.has_approval_for(&target) {
            return;
        }
        let active_view = self.thread.target.as_ref() == Some(&target);
        if let Some(run) = self.runs.get_mut(&target)
            && !run.held.is_empty()
        {
            let held = std::mem::take(&mut run.held);
            if active_view {
                append_reply(self.lines, true, &held);
                self.trim_active();
            } else {
                append_reply(&mut run.lines, true, &held);
                trim_entry_vec(&mut run.lines, &mut run.tools);
            }
        }
    }
}

pub(super) fn is_marker(title: &str) -> bool {
    mancer_protocol::is_memory_marker(title)
}
