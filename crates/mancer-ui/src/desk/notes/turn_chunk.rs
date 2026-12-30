use super::adopt::history_entries;
use super::*;

impl Desk {
    pub(super) fn turn_router(&mut self) -> TurnRouter<'_> {
        TurnRouter {
            thread: &mut self.thread,
            preview: &self.preview,
            model: &self.model,
            thinking: &self.thinking,
            lines: &mut self.lines,
            tools: &mut self.tools,
            tool_open: &mut self.tool_open,
            open_tool: &mut self.open_tool,
            agent_open: &mut self.agent_open,
            runs: &mut self.runs,
            approvals: &mut self.approvals,
            deciding: &mut self.deciding,
        }
    }

    pub(super) fn on_turn_started(&mut self, source: TurnSource, text: &str) {
        self.turn_router().on_turn_started(source, text);
    }

    pub(super) fn on_assistant_chunk(&mut self, source: TurnSource, text: &str) {
        self.turn_router().on_assistant_chunk(source, text);
    }

    pub(super) fn on_thinking_chunk(&mut self, source: TurnSource, text: &str) {
        self.turn_router().on_thinking_chunk(source, text);
    }

    pub(super) fn on_memory_chunk(&mut self, source: TurnSource, marker: MemoryMarker) {
        self.turn_router().on_memory_chunk(source, marker);
    }

    pub(super) fn on_turn_ended(&mut self, source: TurnSource, cx: &mut Context<Self>) {
        let should_notify = !self.turn_outcomes.contains_key(&source);
        if should_notify {
            self.turn_outcomes.insert(source.clone(), TurnOutcome::Done);
        }
        self.turn_router().on_turn_ended(source.clone());
        self.link.refresh();
        if should_notify {
            let title = self.thread_title_for(&source);
            let notice = crate::notify::build_thread_notice(
                crate::notify::NoticeKind::Finished,
                &source,
                title,
                &self.bots,
            );
            self.emit_system_notice(notice, cx);
        }
    }

    pub(super) fn notify_turn_failed(
        &mut self,
        source: &TurnSource,
        message: SharedString,
        cx: &mut Context<Self>,
    ) {
        if let Some(outcome) = self.turn_outcomes.get_mut(source) {
            if let TurnOutcome::Failed(kept) = outcome {
                *kept = message;
            }
            return;
        }
        self.turn_outcomes
            .insert(source.clone(), TurnOutcome::Failed(message));
        let title = self.thread_title_for(source);
        let notice = crate::notify::build_thread_notice(
            crate::notify::NoticeKind::Failed,
            source,
            title,
            &self.bots,
        );
        self.emit_system_notice(notice, cx);
    }

    pub(super) fn thread_title_for(&self, source: &TurnSource) -> Option<&str> {
        let open = (self.thread.target.as_ref() == Some(source))
            .then_some(self.preview.as_str())
            .filter(|title| real_title(title));
        let run = self
            .runs
            .get(source)
            .map(|run| run.title.as_str())
            .filter(|title| real_title(title));
        let seen = self
            .thread
            .seen
            .get(source)
            .map(|seen| seen.title.as_str())
            .filter(|title| real_title(title));
        let listed = crate::notify::thread_title_from_rows(&self.thread.threads, source)
            .filter(|title| real_title(title));
        open.or(run).or(seen).or(listed)
    }

    pub(in super::super) fn show_thread(&mut self, opened: OpenedThread) {
        self.picking = false;
        let retire = self.retire.take();
        self.start_error.clear();
        let target = opened.target.clone();
        self.store_commands(&target, opened.commands.clone());
        store_opened_plan(self, &target, &opened);
        store_opened_usage(self, &target, &opened);
        let pending = self.thread.target.is_none() || self.thread.target.as_ref() == Some(&target);
        let keep_title = pending && real_title(&self.preview) && !real_title(&opened.title);
        self.set_thread_target(Some(target.clone()));
        self.thread.pending_target = Some(OpenTarget::from(target.clone()));
        if !keep_title {
            self.preview = if real_title(&opened.title) {
                opened.title
            } else if opened.title.is_empty() {
                default_title_for(&target, &self.bots)
            } else {
                opened.title
            };
        }
        if !opened.model.is_empty() {
            self.model = opened.model;
        }
        if !opened.thinking.is_empty() {
            self.thinking = opened.thinking;
        }
        self.levels = opened.levels.clone();
        self.models = opened.models.clone();
        self.pickers_dirty = true;
        self.thread.folder = resolve_opened_folder(
            &target,
            opened.folder.as_deref(),
            self.thread.default_project.as_deref(),
            &self.bots,
        );

        let mapped_history = history_entries(opened.lines, &opened.records);

        let keep_lines = (pending && mapped_history.is_empty() && !self.lines.is_empty())
            || self.queued.as_ref().is_some_and(|queued| {
                !self.lines.is_empty()
                    && ((queued.target.is_none() && queued.ticket == self.open_ticket)
                        || queued.target.as_ref() == Some(&target))
            });

        if self.runs.contains_key(&target) {
            let unseeded = self
                .runs
                .get(&target)
                .is_some_and(|run| !run.seeded_from_history);
            if unseeded {
                let mut combined = mapped_history;
                combined.append(&mut self.lines);
                self.lines = combined;
                self.trim_lines();
                if let Some(run) = self.runs.get_mut(&target) {
                    run.seeded_from_history = true;
                }
            }
        } else if !keep_lines {
            self.lines = mapped_history;
            if let Some(TurnOutcome::Failed(message)) = self.turn_outcomes.get(&target) {
                self.lines.push(Entry::Note(message.clone()));
            }
            self.tools.clear();
            self.tool_open = None;
            self.open_tool = None;
            self.agent_open = None;
            self.thinking_open.clear();
        }

        let updated_at = opened.updated_at;
        {
            if let Some(row) = self
                .thread
                .threads
                .iter_mut()
                .find(|row| row.target == target)
            {
                row.title = self.preview.clone();
                row.updated_at = updated_at;
                row.folder = self.thread.folder.clone();
            } else {
                self.thread.threads.insert(
                    0,
                    ThreadRow {
                        target: target.clone(),
                        title: self.preview.clone(),
                        updated_at,
                        folder: self.thread.folder.clone(),
                        busy: false,
                    },
                );
            }
        }

        let keep = self.thread.keep_choice;
        self.thread.keep_choice = false;
        self.thread.chosen = self.thread.chosen || keep || has_conversation(&self.lines);
        self.align_open_title();
        if !self.runs.contains_key(&target) {
            self.thread.seen.insert(
                target.clone(),
                SeenThread {
                    title: self.preview.clone(),
                    model: self.model.clone(),
                    thinking: self.thinking.clone(),
                    folder: self.thread.folder.clone(),
                    lines: capped_lines(&self.lines),
                },
            );
        }
        if let Some(retire_target) = retire
            && retire_target != target
        {
            self.quiet_delete = Some(retire_target.clone());
            self.link.delete(retire_target);
        }
        self.sync_workspace_after_target_change();
        self.link.models(target);
    }

    pub(super) fn align_open_title(&mut self) {
        let Some(active) = self.thread.target.clone() else {
            return;
        };
        let Some(index) = self
            .thread
            .threads
            .iter()
            .position(|row| row.target == active)
        else {
            return;
        };
        let row_title = self.thread.threads[index].title.clone();
        if real_title(&row_title) {
            self.preview = row_title;
        } else if real_title(&self.preview) {
            self.thread.threads[index].title = self.preview.clone();
        }
        if let Some(seen) = self.thread.seen.get_mut(&active) {
            seen.title = self.preview.clone();
        }
    }

    pub(in super::super) fn push_note(&mut self, text: impl Into<SharedString>) {
        self.lines.push(Entry::Note(text.into()));
        self.trim_lines();
    }

    pub(in super::super) fn toggle_card(&mut self, id: String) {
        self.open_tool = if self.open_tool.as_deref() == Some(id.as_str()) {
            None
        } else {
            Some(id)
        };
    }
}

impl TurnRouter<'_> {
    pub(super) fn on_turn_started(&mut self, source: TurnSource, text: &str) {
        let active_view = self.thread.target.as_ref() == Some(&source);
        if active_view {
            self.thread.chosen = true;
        }
        let _ = self.ensure_active_run_entry(&source, active_view);
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        if active_view {
            push_delegated_prompt(self.lines, text);
            self.trim_active();
        } else if let Some(run) = self.runs.get_mut(&source) {
            push_delegated_prompt(&mut run.lines, text);
            trim_entry_vec(&mut run.lines, &mut run.tools);
        }
    }

    pub(super) fn on_assistant_chunk(&mut self, source: TurnSource, text: &str) {
        if text.is_empty() {
            return;
        }
        let active_view = self.thread.target.as_ref() == Some(&source);
        if !self.ensure_active_run_entry(&source, active_view) {
            return;
        }
        if let Some(run) = self.runs.get_mut(&source) {
            run.received_chunk = true;
        }
        let waiting_approval = self.has_approval_for(&source);
        if active_view {
            if waiting_approval {
                if let Some(run) = self.runs.get_mut(&source) {
                    run.held.push_str(text);
                }
            } else {
                append_reply(self.lines, true, text);
                self.trim_active();
            }
        } else if let Some(run) = self.runs.get_mut(&source) {
            if waiting_approval {
                run.held.push_str(text);
            } else {
                append_reply(&mut run.lines, true, text);
                trim_entry_vec(&mut run.lines, &mut run.tools);
            }
        }
    }

    pub(super) fn on_thinking_chunk(&mut self, source: TurnSource, text: &str) {
        if text.is_empty() {
            return;
        }
        let active_view = self.thread.target.as_ref() == Some(&source);
        if !self.ensure_active_run_entry(&source, active_view) {
            return;
        }
        if let Some(run) = self.runs.get_mut(&source) {
            run.received_chunk = true;
        }
        if active_view {
            append_thinking(self.lines, true, text);
            self.trim_active();
        } else if let Some(run) = self.runs.get_mut(&source) {
            append_thinking(&mut run.lines, true, text);
            trim_entry_vec(&mut run.lines, &mut run.tools);
        }
    }

    pub(super) fn on_memory_chunk(&mut self, source: TurnSource, marker: MemoryMarker) {
        let active_view = self.thread.target.as_ref() == Some(&source);
        if !self.ensure_active_run_entry(&source, active_view) {
            return;
        }
        if active_view {
            self.lines.push(Entry::Memory(marker));
            self.trim_active();
        } else if let Some(run) = self.runs.get_mut(&source) {
            run.lines.push(Entry::Memory(marker));
            trim_entry_vec(&mut run.lines, &mut run.tools);
        }
    }

    pub(super) fn on_turn_ended(&mut self, source: TurnSource) {
        let removed = self.runs.remove(&source);
        let active_view = self.thread.target.as_ref() == Some(&source);
        if active_view {
            if let Some(run) = removed
                && !run.held.is_empty()
            {
                append_reply(self.lines, true, &run.held);
                self.trim_active();
            }
            self.tools.settle();
            self.thread.seen.insert(
                source,
                SeenThread {
                    title: self.preview.to_string(),
                    model: self.model.to_string(),
                    thinking: self.thinking.to_string(),
                    folder: self.thread.folder.clone(),
                    lines: capped_lines(self.lines),
                },
            );
        } else if let Some(mut run) = removed {
            if !run.held.is_empty() {
                append_reply(&mut run.lines, true, &run.held);
                trim_entry_vec(&mut run.lines, &mut run.tools);
            }
            run.tools.settle();
            if run.seeded_from_history {
                save_finished_run(self.thread, &source, run);
            } else {
                self.thread.seen.remove(&source);
            }
        }
    }
}
