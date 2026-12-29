use super::tool::{merge_tool_card, tool_history_entry, user_entry};
use super::*;

impl Desk {
    pub(in super::super) fn adopt(&mut self, opened: OpenedThread) {
        self.picking = false;
        self.retargeting = false;
        let retire = self.retire.take();
        let previous = self.thread.target.clone();
        let target = opened.target.clone();
        self.store_commands(&target, opened.commands.clone());
        store_opened_plan(self, &target, &opened);
        store_opened_usage(self, &target, &opened);
        self.set_thread_target(Some(target.clone()));
        self.thread.pending_target = Some(OpenTarget::from(target.clone()));
        self.thread.chosen = true;
        if !opened.model.is_empty() {
            self.model = opened.model;
        }
        if !opened.thinking.is_empty() {
            self.thinking = opened.thinking;
        }
        self.levels = opened.levels;
        self.models = opened.models;
        self.pickers_dirty = true;
        self.thread.folder = resolve_opened_folder(
            &target,
            opened.folder.as_deref(),
            self.thread.default_project.as_deref(),
            &self.bots,
        );
        let updated_at = opened.updated_at;
        {
            if let Some(prev) = previous.as_ref()
                && let Some(row) = self
                    .thread
                    .threads
                    .iter_mut()
                    .find(|row| &row.target == prev)
            {
                row.target = target.clone();
                row.updated_at = updated_at;
                row.folder = self.thread.folder.clone();
            } else if let Some(row) = self
                .thread
                .threads
                .iter_mut()
                .find(|row| row.target == target)
            {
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
        if let Some(retire_target) = retire
            && retire_target != target
        {
            self.quiet_delete = Some(retire_target.clone());
            self.link.delete(retire_target);
        }
        self.sync_workspace_after_target_change();
    }
}

/// History the desk draws. A memory block is model context, so it stays off the screen.
pub(super) fn history_entries(lines: Vec<TranscriptLine>, records: &[LogRecord]) -> Vec<Entry> {
    if records.is_empty() {
        lines
            .into_iter()
            .filter_map(|line| match line.role {
                LineRole::User => user_entry(&line.text),
                LineRole::Assistant => Some(Entry::Reply(line.text)),
                LineRole::Thinking => Some(Entry::Thinking(line.text)),
                LineRole::Tool => Some(plain_tool(&line.text)),
            })
            .collect()
    } else {
        let mut entries = Vec::new();
        let mut tool_at: std::collections::HashMap<String, usize> =
            std::collections::HashMap::new();
        for record in records {
            match record.kind {
                LogKind::User => {
                    if let Some(entry) = user_entry(&record.text) {
                        entries.push(entry);
                    }
                }
                LogKind::Assistant => append_reply(&mut entries, true, &record.text),
                LogKind::Thinking => entries.push(Entry::Thinking(record.text.clone())),
                LogKind::Comment => entries.push(Entry::Note(record.text.clone().into())),
                LogKind::Files | LogKind::Checkpoint => {}
                LogKind::Tool if !record.tool_id.is_empty() => {
                    if let Some(&index) = tool_at.get(&record.tool_id) {
                        if let Entry::Tool(card) = &mut entries[index] {
                            merge_tool_card(card, record);
                        }
                    } else {
                        tool_at.insert(record.tool_id.clone(), entries.len());
                        entries.push(tool_history_entry(record));
                    }
                }
                LogKind::Tool => entries.push(tool_history_entry(record)),
            }
        }
        entries
    }
}
