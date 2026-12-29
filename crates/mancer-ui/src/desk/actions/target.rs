use super::*;

impl Desk {
    pub(in super::super) fn is_target_running(&self, target: &TurnSource) -> bool {
        (self.runs.contains_key(target) || self.bot_has_untracked_active_presence(target))
            && !self.has_approval_for(target)
    }

    pub(in super::super) fn is_target_busy(&self, target: &TurnSource) -> bool {
        self.runs.contains_key(target)
            || self.bot_has_untracked_active_presence(target)
            || self.has_approval_for(target)
    }

    pub(in super::super) fn is_current_running(&self) -> bool {
        self.thread
            .target
            .as_ref()
            .is_some_and(|target| self.is_target_running(target))
    }

    pub(in super::super) fn is_current_busy(&self) -> bool {
        self.opening
            || self.queued.is_some()
            || self
                .thread
                .target
                .as_ref()
                .is_some_and(|target| self.is_target_busy(target))
    }

    pub(in super::super) fn thinking(&self) -> bool {
        self.thread
            .target
            .as_ref()
            .is_some_and(|target| self.is_target_running(target))
    }

    pub(in super::super) fn generating(&self) -> bool {
        self.runs
            .keys()
            .any(|target| !self.has_approval_for(target))
            || self
                .bots
                .iter()
                .any(|bot| super::super::bots::bot_is_running_presence(&bot.presence))
    }

    pub(in super::super) fn chief_running_phase(&self) -> Option<u8> {
        self.runs
            .keys()
            .any(|target| {
                matches!(target, TurnSource::Chief { .. }) && !self.has_approval_for(target)
            })
            .then_some(self.phase)
    }

    pub(super) fn current_open_target(&self) -> OpenTarget {
        if let Some(target) = &self.thread.target {
            return OpenTarget::from(target.clone());
        }
        if let Some(pending) = &self.thread.pending_target {
            return pending.clone();
        }
        OpenTarget::Agent {
            agent: self.saved_agent_names().into_iter().next(),
            thread_id: None,
        }
    }

    pub(in super::super) fn set_thread_target(&mut self, next: Option<TurnSource>) {
        if self.thread.target != next {
            self.build_model.clear();
            self.pickers_dirty = true;
        }
        self.thread.target = next;
    }

    pub(in super::super) fn cancel_current_turn(&mut self) {
        let Some(target) = self.thread.target.clone() else {
            return;
        };
        if self.runs.contains_key(&target) || self.bot_has_untracked_active_presence(&target) {
            self.turn_outcomes
                .insert(target.clone(), TurnOutcome::Cancelled);
            self.link.cancel(target);
        }
    }

    pub(in super::super) fn after_open(&mut self, ticket: u64) {
        if let Some(queued) = self.queued.as_mut()
            && queued.target.is_none()
            && queued.ticket == ticket
        {
            queued.target = self.thread.target.clone();
        }
        self.flush_queued();
    }

    pub(super) fn flush_queued(&mut self) {
        if self.opening {
            return;
        }
        let Some(active) = self.thread.target.clone() else {
            return;
        };
        if self.is_target_busy(&active) {
            return;
        }
        let matches = self
            .queued
            .as_ref()
            .is_some_and(|queued| queued.target.as_ref() == Some(&active));
        if !matches {
            return;
        }
        if let Some(queued) = self.queued.take() {
            self.begin_prompt(active, queued.text);
        }
    }

    pub(in super::super) fn on_draft(&mut self, text: &str, cursor: usize, cx: &mut Context<Self>) {
        let slash = active_slash(text, cursor);
        let mention = if slash.is_some() {
            None
        } else {
            active_mention(text, cursor)
        };
        let next = slash.clone().or(mention.clone());
        if self.suggest_dismissed.is_some() && self.suggest_dismissed == next {
            self.slash = None;
            self.mention = None;
            cx.notify();
            return;
        }
        self.suggest_dismissed = None;
        let prev = self.slash.clone().or(self.mention.clone());
        let prev_key = prev.as_ref().map(|item| (item.start, item.query.clone()));
        let next_key = next.as_ref().map(|item| (item.start, item.query.clone()));
        if prev_key != next_key {
            self.suggest_index = 0;
        }
        self.slash = slash;
        let query = mention.as_ref().map(|item| item.query.clone());
        self.mention = mention;
        if query == self.path_query {
            cx.notify();
            return;
        }
        self.path_query = query.clone();
        self.paths.clear();
        if let (Some(folder), Some(query)) = (self.active_folder().map(str::to_owned), query) {
            self.link.paths(folder, query);
        }
        cx.notify();
    }

    pub(in super::super) fn add_context(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_folder().is_none() {
            return;
        }
        self.insert_mark("@", window, cx);
    }

    pub(in super::super) fn insert_slash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.insert_mark("/", window, cx);
    }

    pub(in super::super) fn insert_mark(
        &mut self,
        mark: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mark = mark.to_string();
        self.composer.update(cx, |composer, cx| {
            composer.insert(&mark, window, cx);
            composer.focus(window, cx);
        });
    }

    pub(in super::super) fn open_target(
        &mut self,
        target: OpenTarget,
        explicit_folder: Option<String>,
    ) {
        let resolved_folder = resolve_folder_for_open(
            &target,
            explicit_folder.as_deref(),
            self.thread.folder.as_deref(),
            self.thread.default_project.as_deref(),
            &self.thread.threads,
            &self.thread.seen,
            &self.bots,
        );
        let matched_source = match_turn_source(&target, &self.runs);
        if let Some(turn_source) = &matched_source
            && self.thread.target.as_ref() == Some(turn_source)
            && !self.opening
        {
            self.pane = Pane::Chat;
            return;
        }

        self.park_active_run();
        self.remember_view();
        self.pane = Pane::Chat;
        self.thread.folder = resolved_folder.clone();
        self.thread.pending_target = Some(target.clone());

        if let Some(turn_source) = matched_source
            && self.runs.contains_key(&turn_source)
        {
            let seeded = self.restore_active_run(&turn_source);
            self.pickers_dirty = true;
            self.sync_workspace_after_target_change();
            if seeded {
                self.open_ticket = self.open_ticket.wrapping_add(1).max(1);
                self.opening = false;
                return;
            }
        } else {
            self.show_known_target(&target);
            self.pickers_dirty = true;
            self.sync_workspace_after_target_change();
        }

        self.opening = true;
        self.open_ticket = self.open_ticket.wrapping_add(1).max(1);
        self.link.open(target, resolved_folder, self.open_ticket);
    }

    pub(super) fn open_prepared(
        &mut self,
        target: OpenTarget,
        explicit_folder: Option<String>,
        plan: Option<mancer_protocol::WorkspacePlan>,
    ) {
        let resolved_folder = resolve_folder_for_open(
            &target,
            explicit_folder.as_deref(),
            self.thread.folder.as_deref(),
            self.thread.default_project.as_deref(),
            &self.thread.threads,
            &self.thread.seen,
            &self.bots,
        );
        self.park_active_run();
        self.remember_view();
        self.pane = Pane::Chat;
        self.thread.folder = resolved_folder.clone();
        self.thread.pending_target = Some(target.clone());
        self.show_known_target(&target);
        self.pickers_dirty = true;
        self.sync_workspace_after_target_change();
        self.opening = true;
        self.open_ticket = self.open_ticket.wrapping_add(1).max(1);
        self.link
            .open_plan(target, resolved_folder, plan, self.open_ticket);
    }

    pub(super) fn show_known_target(&mut self, target: &OpenTarget) {
        let exact = exact_turn_source(target);
        self.tools.clear();
        self.tool_open = None;
        self.open_tool = None;
        self.agent_open = None;
        self.thread.chosen = true;

        let Some(turn_source) = exact else {
            self.set_thread_target(None);
            self.lines.clear();
            self.preview = match target {
                OpenTarget::Chief { .. } => "Chief".to_string(),
                OpenTarget::Bot { bot_id, .. } => self
                    .bots
                    .iter()
                    .find(|bot| bot.config.id == *bot_id)
                    .map(|bot| {
                        if bot.config.name.is_empty() {
                            format!("bot:{bot_id}")
                        } else {
                            bot.config.name.clone()
                        }
                    })
                    .unwrap_or_else(|| format!("bot:{bot_id}")),
                OpenTarget::Agent { .. } => "New thread".to_string(),
            };
            return;
        };

        self.set_thread_target(Some(turn_source.clone()));
        if let Some(seen) = self.thread.seen.get(&turn_source) {
            self.preview = seen.title.clone();
            self.model = seen.model.clone();
            self.thinking = seen.thinking.clone();
            self.thread.folder = seen.folder.clone();
            self.lines = seen.lines.clone();
            self.pickers_dirty = true;
            return;
        }
        if let Some(row) = self
            .thread
            .threads
            .iter()
            .find(|row| row.target == turn_source)
        {
            self.preview = row.title.clone();
            if let Some(folder) = &row.folder
                && !folder.is_empty()
            {
                self.thread.folder = Some(folder.clone());
            }
        } else {
            self.preview = "New thread".to_string();
        }
        self.lines.clear();
    }
}
