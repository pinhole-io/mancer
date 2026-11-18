//! Notes that arrive from the daemon.

use gpui::{Context, SharedString};
use mancer_protocol::{
    Decision, LineRole, MemoryMarker, OpenedThread, ServerNotice, ServiceStatus, ThreadRow,
};

use crate::session::{Loaded, Note};

use super::transcript::{
    ToolCard, append_reply, append_thinking, has_conversation, plain_tool, tool_group_start,
};
use super::*;

impl Desk {
    pub(super) fn apply(&mut self, notes: Vec<Note>, cx: &mut Context<Self>) {
        for note in notes {
            match note {
                Note::Status(message) => {
                    if message != "Connected." {
                        self.push_note(message);
                    }
                }
                Note::Notice(notice) => self.notice(notice),
                Note::Decided(decision) => self.decided(decision),
                Note::PromptDone => {
                    self.sending = false;
                    self.link.refresh();
                }
                Note::PromptFailed(message) => {
                    self.sending = false;
                    self.run = None;
                    self.push_note(message);
                }
                Note::DecideFailed(message) => {
                    self.deciding = false;
                    self.push_note(message);
                }
                Note::Loaded(loaded) => self.load(loaded),
                Note::Threads(rows) => {
                    self.threads = keep_titles(&self.threads, rows);
                    self.align_open_title();
                }
                Note::Opened { opened, ticket } => {
                    if ticket != self.open_ticket {
                        continue;
                    }
                    self.opening = false;
                    if self.retargeting {
                        self.adopt(opened);
                    } else {
                        self.show_thread(opened);
                    }
                    self.after_open(ticket);
                }
                Note::OpenFailed { ticket, message } => {
                    if ticket != self.open_ticket {
                        continue;
                    }
                    self.opening = false;
                    self.follow = false;
                    self.queued = None;
                    self.fail_call(message);
                }
                Note::Models(list) => {
                    self.model = list.current;
                    self.thinking = list.thinking;
                    self.models = list.models;
                    self.levels = list.levels;
                }
                Note::Thinking(level) => self.thinking = level,
                Note::Paths { query, paths } => {
                    if self.path_query.as_deref() == Some(query.as_str()) {
                        self.paths = paths;
                    }
                }
                Note::CallFailed(message) => self.fail_call(message),
                Note::Deleted { agent, id, opened } => self.deleted(agent, id, opened),
                Note::Agents(section) => self.show_agents(section, cx),
                Note::Services(rows) => self.services = rows,
                Note::Jobs(list) => self.show_jobs(list),
                Note::JobSaved(list) => {
                    self.show_jobs(list);
                    self.job_form = None;
                }
                Note::Reviews(rows) => {
                    if self
                        .review_id
                        .as_ref()
                        .is_some_and(|id| !rows.iter().any(|row| &row.id == id))
                    {
                        self.review_id = None;
                        self.review_diff.clear();
                    }
                    if self.review_id.is_none() {
                        self.review_error.clear();
                    }
                    self.reviews = rows;
                }
                Note::ReviewDiff { id, text } => {
                    if self.review_id.as_deref() == Some(id.as_str()) {
                        self.review_diff = text;
                        self.review_error.clear();
                    }
                }
                Note::ReviewFailed { id, message } => {
                    if id.is_empty() || self.review_id.as_deref() == Some(id.as_str()) {
                        self.review_error = message;
                    }
                }
                Note::ServiceLogs { id, text } => {
                    if self.service_id.as_deref() == Some(id.as_str()) {
                        self.service_logs = text;
                    }
                }
            }
        }
    }

    pub(super) fn notice(&mut self, notice: ServerNotice) {
        match notice {
            ServerNotice::Assistant { text } => {
                if text.is_empty() {
                    return;
                }
                if self.away_from_run() {
                    self.hold_reply(&text);
                } else if self.pending.is_some() {
                    self.held.push_str(&text);
                } else {
                    self.push_reply(&text);
                }
            }
            ServerNotice::Thinking { text } => {
                if text.is_empty() {
                    return;
                }
                if self.away_from_run() {
                    self.hold_thinking(&text);
                } else {
                    append_thinking(&mut self.lines, self.sending, &text);
                    self.trim_lines();
                }
            }
            ServerNotice::Tool {
                id,
                text,
                input,
                output,
            } => {
                if text.is_empty() && input.is_empty() && output.is_empty() {
                    return;
                }
                if self.away_from_run() {
                    self.hold_tool(id, text, input, output);
                } else {
                    self.push_tool(id, text, input, output);
                }
            }
            ServerNotice::PermissionRequested { request } => {
                if self.away_from_run() {
                    if let Some(run) = self.run.as_mut() {
                        run.pending = Some(request);
                    }
                } else {
                    self.pending = Some(request);
                    self.deciding = false;
                }
            }
            ServerNotice::Memory { marker, .. } => {
                if self.away_from_run() {
                    self.hold_memory(marker);
                } else {
                    self.lines.push(Entry::Memory(marker));
                    self.trim_lines();
                }
            }
            ServerNotice::Error { message } => self.push_note(message),
            ServerNotice::TurnEnded => {
                let run = self.run.take();
                self.sending = false;
                self.pending = None;
                self.tools.settle();
                self.link.refresh();
                if let Some(run) = run {
                    let drifted = self.agent != run.agent || self.thread_id != run.thread;
                    if (drifted || run.switched) && !self.thread_id.is_empty() {
                        self.follow = false;
                        self.opening = true;
                        self.open_ticket = self.open_ticket.wrapping_add(1).max(1);
                        self.link.open(
                            Some(self.agent.clone()),
                            Some(self.thread_id.clone()),
                            self.folder.clone(),
                            self.open_ticket,
                        );
                    }
                }
            }
            ServerNotice::Job { .. } => self.link.jobs(),
            ServerNotice::Service {
                id,
                name,
                state,
                on_crash,
            } => {
                if let Some(row) = self.services.iter_mut().find(|row| row.id == id) {
                    row.name = name;
                    row.state = state;
                    row.on_crash = on_crash;
                } else {
                    self.services.push(ServiceStatus {
                        id: id.clone(),
                        name,
                        state,
                        port: 0,
                        on_crash,
                    });
                    self.link.services();
                }
                if self.service_id.as_deref() == Some(id.as_str()) {
                    self.link.service_logs(id);
                }
            }
        }
    }

    fn away_from_run(&self) -> bool {
        let Some(run) = &self.run else {
            return false;
        };
        if run.thread.is_empty() {
            return !self.thread_id.is_empty() || run.agent != self.agent;
        }
        run.agent != self.agent || run.thread != self.thread_id
    }

    fn hold_reply(&mut self, text: &str) {
        let Some(run) = self.run.as_mut() else {
            return;
        };
        if run.pending.is_some() {
            run.held.push_str(text);
            return;
        }
        append_reply(&mut run.lines, true, text);
    }

    fn hold_thinking(&mut self, text: &str) {
        let Some(run) = self.run.as_mut() else {
            return;
        };
        append_thinking(&mut run.lines, true, text);
    }

    fn hold_memory(&mut self, marker: MemoryMarker) {
        if let Some(run) = self.run.as_mut() {
            run.lines.push(Entry::Memory(marker));
        }
    }

    fn hold_tool(&mut self, id: String, title: String, input: String, output: String) {
        let Some(run) = self.run.as_mut() else {
            return;
        };
        if !id.is_empty() {
            for entry in run.lines.iter_mut().rev() {
                let Entry::Tool(card) = entry else {
                    continue;
                };
                if card.id != id {
                    continue;
                }
                if !title.is_empty() {
                    card.title = title;
                }
                if !input.is_empty() {
                    card.input = input;
                }
                if !output.is_empty() {
                    card.output = output;
                }
                return;
            }
        }
        let group = tool_group_start(&run.lines);
        let titled = if title.is_empty() { id.clone() } else { title };
        run.lines.push(Entry::Tool(ToolCard {
            id: id.clone(),
            title: titled,
            input,
            output,
        }));
        if id.is_empty() {
            let latest = run.lines.len() - 1;
            run.tools.note(group, latest);
        }
    }

    fn fail_call(&mut self, message: String) {
        if self.picking {
            self.picking = false;
            self.retargeting = false;
            self.sending = false;
            self.queued = None;
            if let Some((agent, id)) = self.retire.take() {
                if let Some(row) = self.threads.iter_mut().find(|row| row.id == id) {
                    row.agent = agent.clone();
                }
                self.agent = agent;
                self.thread_id = id;
            }
            self.chosen = false;
            self.keep_choice = false;
        }
        if self.expect_roster {
            self.settings_error = message;
            self.expect_roster = false;
        } else if !has_conversation(&self.lines) {
            self.start_error = message;
        } else {
            self.push_note(message);
        }
    }

    pub(super) fn load(&mut self, loaded: Loaded) {
        self.threads = keep_titles(&self.threads, loaded.threads);
        if self.open_ticket == 0 {
            if let Some(opened) = loaded.opened {
                match opened {
                    Ok(opened) => self.show_thread(opened),
                    Err(message) if has_conversation(&self.lines) => self.push_note(message),
                    Err(message) => self.start_error = message,
                }
            }
        }
        if let Some(models) = loaded.models {
            match models {
                Ok(list) => {
                    self.model = list.current;
                    self.thinking = list.thinking;
                    self.models = list.models;
                    self.levels = list.levels;
                }
                Err(message) if has_conversation(&self.lines) && self.model.is_empty() => {
                    self.push_note(message);
                }
                Err(_) => {}
            }
        }
    }

    pub(super) fn deleted(&mut self, agent: String, id: String, opened: Option<OpenedThread>) {
        let quiet = self
            .quiet_delete
            .as_ref()
            .is_some_and(|(quiet_agent, quiet_id)| quiet_agent == &agent && quiet_id == &id);
        self.threads
            .retain(|row| !(row.agent == agent && row.id == id));
        if quiet {
            self.quiet_delete = None;
        }
        if quiet || self.thread_id != id || self.agent != agent {
            return;
        }
        if let Some(opened) = opened {
            self.show_thread(opened);
            return;
        }
        if self.thread_id == id && self.agent == agent {
            self.thread_id.clear();
            self.agent.clear();
            self.chosen = false;
            self.preview = "New thread".to_string();
            self.lines.clear();
            self.held.clear();
        }
    }

    pub(super) fn adopt(&mut self, opened: OpenedThread) {
        self.picking = false;
        self.retargeting = false;
        let retire = self.retire.take();
        let previous_id = self.thread_id.clone();
        self.agent = opened.agent.clone();
        self.thread_id = opened.id.clone();
        self.chosen = true;
        if !opened.model.is_empty() {
            self.model = opened.model;
        }
        if !opened.thinking.is_empty() {
            self.thinking = opened.thinking;
        }
        self.levels = opened.levels;
        self.models = opened.models;
        if !opened.folder.is_empty() {
            self.folder = opened.folder.clone();
        }
        let updated_at = opened.updated_at;
        if let Some(row) = self
            .threads
            .iter_mut()
            .find(|row| !previous_id.is_empty() && row.id == previous_id)
        {
            row.id = self.thread_id.clone();
            row.agent = self.agent.clone();
            row.updated_at = updated_at;
        } else if let Some(row) = self
            .threads
            .iter_mut()
            .find(|row| row.id == self.thread_id && row.agent == self.agent)
        {
            row.updated_at = updated_at;
            if !self.folder.is_empty() {
                row.folder = self.folder.clone();
            }
        } else if !self.thread_id.is_empty() {
            self.threads.insert(
                0,
                ThreadRow {
                    id: self.thread_id.clone(),
                    agent: self.agent.clone(),
                    preview: self.preview.clone(),
                    updated_at,
                    folder: self.folder.clone(),
                },
            );
        }
        if let Some((agent, id)) = retire {
            if agent != self.agent || id != self.thread_id {
                self.quiet_delete = Some((agent.clone(), id.clone()));
                self.link.delete(agent, id);
            }
        }
    }

    pub(super) fn show_thread(&mut self, opened: OpenedThread) {
        self.picking = false;
        let retire = self.retire.take();
        self.start_error.clear();
        let pending = self.thread_id.is_empty()
            || (self.agent == opened.agent && self.thread_id == opened.id);
        let keep_title = pending && real_title(&self.preview) && !real_title(&opened.preview);
        self.agent = opened.agent.clone();
        self.thread_id = opened.id;
        if !keep_title {
            self.preview = if real_title(&opened.preview) {
                opened.preview
            } else if opened.preview.is_empty() {
                "New thread".to_string()
            } else {
                opened.preview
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
        if !opened.folder.is_empty() {
            self.folder = opened.folder.clone();
        }
        let keep_lines = self.queued.as_ref().is_some_and(|queued| {
            !self.lines.is_empty()
                && ((queued.thread.is_empty() && queued.ticket == self.open_ticket)
                    || (queued.agent == self.agent && queued.thread == self.thread_id))
        });
        if !keep_lines {
            self.lines = opened
                .lines
                .into_iter()
                .map(|line| match line.role {
                    LineRole::User => Entry::User(line.text),
                    LineRole::Assistant => Entry::Reply(line.text),
                    LineRole::Thinking => Entry::Thinking(line.text),
                    LineRole::Tool => plain_tool(&line.text),
                })
                .collect();
            self.tools.clear();
            self.tool_open = None;
            self.held.clear();
            self.sending = false;
        }
        let updated_at = opened.updated_at;
        if let Some(row) = self
            .threads
            .iter_mut()
            .find(|row| row.id == self.thread_id && row.agent == self.agent)
        {
            row.preview = self.preview.clone();
            row.updated_at = updated_at;
            if !self.folder.is_empty() {
                row.folder = self.folder.clone();
            }
        } else if !self.thread_id.is_empty() {
            self.threads.insert(
                0,
                ThreadRow {
                    id: self.thread_id.clone(),
                    agent: self.agent.clone(),
                    preview: self.preview.clone(),
                    updated_at,
                    folder: self.folder.clone(),
                },
            );
        }
        let keep = self.keep_choice;
        self.keep_choice = false;
        self.chosen = self.chosen || keep || has_conversation(&self.lines);
        self.align_open_title();
        if !self.thread_id.is_empty() {
            self.seen.insert(
                (self.agent.clone(), self.thread_id.clone()),
                SeenThread {
                    preview: self.preview.clone(),
                    model: self.model.clone(),
                    thinking: self.thinking.clone(),
                    folder: self.folder.clone(),
                    lines: self.lines.clone(),
                },
            );
        }
        if let Some((agent, id)) = retire {
            if agent != self.agent || id != self.thread_id {
                self.quiet_delete = Some((agent.clone(), id.clone()));
                self.link.delete(agent, id);
            }
        }
    }

    fn align_open_title(&mut self) {
        let Some(index) = self
            .threads
            .iter()
            .position(|row| row.id == self.thread_id && row.agent == self.agent)
        else {
            return;
        };
        let row_title = self.threads[index].preview.clone();
        if real_title(&row_title) {
            self.preview = row_title;
        } else if real_title(&self.preview) {
            self.threads[index].preview = self.preview.clone();
        }
        let key = (self.agent.clone(), self.thread_id.clone());
        if let Some(seen) = self.seen.get_mut(&key) {
            seen.preview = self.preview.clone();
        }
    }

    pub(super) fn decided(&mut self, _decision: Decision) {
        self.deciding = false;
        self.pending = None;
        if self.held.is_empty() {
            return;
        }
        let text = std::mem::take(&mut self.held);
        self.push_reply(&text);
    }

    pub(super) fn push_note(&mut self, text: impl Into<SharedString>) {
        self.lines.push(Entry::Note(text.into()));
        self.trim_lines();
    }

    pub(super) fn push_reply(&mut self, text: &str) {
        append_reply(&mut self.lines, self.sending, text);
        self.trim_lines();
    }

    pub(super) fn push_tool(&mut self, id: String, title: String, input: String, output: String) {
        if !id.is_empty() {
            for entry in self.lines.iter_mut().rev() {
                let Entry::Tool(card) = entry else {
                    continue;
                };
                if card.id != id {
                    continue;
                }
                if !title.is_empty() {
                    card.title = title;
                }
                if !input.is_empty() {
                    card.input = input;
                }
                if !output.is_empty() {
                    card.output = output;
                }
                return;
            }
        }
        let group = tool_group_start(&self.lines);
        let titled = if title.is_empty() { id.clone() } else { title };
        self.lines.push(Entry::Tool(ToolCard {
            id: id.clone(),
            title: titled,
            input,
            output,
        }));
        if id.is_empty() {
            let latest = self.lines.len() - 1;
            self.tools.note(group, latest);
        }
        self.trim_lines();
    }

    pub(super) fn toggle_card(&mut self, id: String) {
        self.open_tool = if self.open_tool.as_deref() == Some(id.as_str()) {
            None
        } else {
            Some(id)
        };
    }

    pub(super) fn toggle_tools(&mut self, start: usize) {
        self.tool_open = if self.tool_open == Some(start) {
            None
        } else {
            Some(start)
        };
    }

    pub(super) fn toggle_agent(&mut self, start: usize, name: String) {
        self.agent_open = if self
            .agent_open
            .as_ref()
            .is_some_and(|(at, open)| *at == start && open == &name)
        {
            None
        } else {
            Some((start, name))
        };
    }

    pub(super) fn tick_tools(&mut self) -> bool {
        self.tools.tick()
    }

    pub(super) fn trim_lines(&mut self) {
        if self.lines.len() > 400 {
            let extra = self.lines.len() - 400;
            self.lines.drain(0..extra);
            self.tools.clear();
            self.tool_open = None;
            self.open_tool = None;
            self.agent_open = None;
        }
    }
}

fn keep_titles(current: &[ThreadRow], incoming: Vec<ThreadRow>) -> Vec<ThreadRow> {
    let rows: Vec<ThreadRow> = incoming
        .into_iter()
        .map(|mut row| {
            if !real_title(&row.preview) {
                if let Some(old) = current
                    .iter()
                    .find(|old| old.id == row.id && old.agent == row.agent)
                {
                    if real_title(&old.preview) {
                        row.preview = old.preview.clone();
                    }
                }
            }
            if row.folder.is_empty() {
                if let Some(old) = current
                    .iter()
                    .find(|old| old.id == row.id && old.agent == row.agent)
                {
                    row.folder = old.folder.clone();
                }
            }
            row
        })
        .collect();
    let mut held = Vec::new();
    for old in current {
        if rows
            .iter()
            .any(|row| row.id == old.id && row.agent == old.agent)
        {
            continue;
        }
        held.push(old.clone());
    }
    held.extend(rows);
    held
}

fn real_title(preview: &str) -> bool {
    let preview = preview.trim();
    !preview.is_empty() && preview != "New thread" && !is_marker(preview)
}

fn is_marker(preview: &str) -> bool {
    preview.trim_start().starts_with("<!-- mancer-memory")
}

#[cfg(test)]
mod tests {
    use super::{is_marker, keep_titles, real_title};
    use mancer_protocol::ThreadRow;

    #[test]
    fn a_memory_marker_does_not_replace_a_title() {
        let current = vec![ThreadRow {
            id: "t".into(),
            agent: "harn".into(),
            preview: "Nick says hello".into(),
            updated_at: String::new(),
            folder: String::new(),
        }];
        let incoming = vec![ThreadRow {
            id: "t".into(),
            agent: "harn".into(),
            preview: "<!-- mancer-memory --> ## Mode".into(),
            updated_at: "now".into(),
            folder: String::new(),
        }];
        let rows = keep_titles(&current, incoming);
        assert_eq!(rows[0].preview, "Nick says hello");
        assert_eq!(rows[0].updated_at, "now");
        assert!(is_marker("<!-- mancer-memory"));
        assert!(real_title("Nick says hello"));
        assert!(!real_title("New thread"));
    }

    #[test]
    fn a_local_thread_stays_until_the_server_lists_it() {
        let current = vec![ThreadRow {
            id: "new".into(),
            agent: "claude-code".into(),
            preview: "hello".into(),
            updated_at: String::new(),
            folder: String::new(),
        }];
        let incoming = vec![ThreadRow {
            id: "old".into(),
            agent: "harn".into(),
            preview: "hi".into(),
            updated_at: "2026-11-18T18:00:00Z".into(),
            folder: String::new(),
        }];
        let rows = keep_titles(&current, incoming);
        assert_eq!(rows[0].id, "new");
        assert_eq!(rows[0].preview, "hello");
        assert_eq!(rows[1].id, "old");
        let listed = vec![
            ThreadRow {
                id: "old".into(),
                agent: "harn".into(),
                preview: "hi".into(),
                updated_at: "2026-11-18T18:00:00Z".into(),
                folder: String::new(),
            },
            ThreadRow {
                id: "new".into(),
                agent: "claude-code".into(),
                preview: "New thread".into(),
                updated_at: "2026-11-18T18:01:00Z".into(),
                folder: String::new(),
            },
        ];
        let rows = keep_titles(&rows, listed);
        let new = rows.iter().find(|row| row.id == "new").expect("new thread");
        assert_eq!(new.preview, "hello");
    }
}
