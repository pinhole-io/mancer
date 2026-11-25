//! Notes that arrive from the daemon.

use base64::Engine;
use gpui::{Context, SharedString};
use mancer_protocol::{
    Decision, LineRole, MemoryMarker, OpenedThread, ServerNotice, ServiceStatus, ThreadRow,
};

use crate::session::{Link, Loaded, Note};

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
                Note::Notice(notice) => self.notice(notice, cx),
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
                    self.thread.threads = keep_titles(&self.thread.threads, rows);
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
                Note::Services(rows) => replace_services(&mut self.service, rows),
                Note::Jobs(list) => self.show_jobs(list),
                Note::JobSaved(list) => {
                    self.show_jobs(list);
                    self.schedule.job_form = None;
                }
                Note::Reviews(rows) => {
                    if self
                        .review
                        .review_id
                        .as_ref()
                        .is_some_and(|id| !rows.iter().any(|row| &row.id == id))
                    {
                        self.review.review_id = None;
                        self.review.review_diff.clear();
                    }
                    if self.review.review_id.is_none() {
                        self.review.review_error.clear();
                    }
                    self.review.reviews = rows;
                }
                Note::ReviewDiff { id, text } => {
                    if self.review.review_id.as_deref() == Some(id.as_str()) {
                        self.review.review_diff = text;
                        self.review.review_error.clear();
                    }
                }
                Note::ReviewFailed { id, message } => {
                    if id.is_empty() || self.review.review_id.as_deref() == Some(id.as_str()) {
                        self.review.review_error = message;
                    }
                }
                Note::ServiceLogs { id, text } => {
                    if self.service.service_id.as_deref() == Some(id.as_str()) {
                        self.service.service_logs = text;
                    }
                }
                Note::FsListed {
                    root,
                    path,
                    entries,
                } => self.on_listed(root, path, entries),
                Note::FsRead(file) => {
                    self.editor.update(cx, |editor, cx| {
                        editor.open_file(&file.path, &file.text, &file.version, cx);
                    });
                }
                Note::FsWritten(written) => {
                    self.editor.update(cx, |editor, cx| {
                        editor.note_written(&written.path, &written.version, cx);
                    });
                }
                Note::FsFailed { path, message } => {
                    if path.is_empty()
                        || self.tree.expanded.contains(&path)
                        || self.tree.loading.contains(&path)
                    {
                        self.tree.fail(message.clone());
                    }
                    self.editor
                        .update(cx, |editor, cx| editor.note_failed(&path, &message, cx));
                }
                Note::TerminalOpened { terminal_id, cwd } => {
                    self.terminal
                        .update(cx, |terminal, cx| terminal.mark_open(terminal_id, cwd, cx));
                }
                Note::TerminalFailed(message) => {
                    self.terminal
                        .update(cx, |terminal, cx| terminal.mark_failed(message, cx));
                }
            }
        }
    }

    pub(super) fn notice(&mut self, notice: ServerNotice, cx: &mut Context<Self>) {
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
                    let drifted =
                        self.thread.agent != run.agent || self.thread.thread_id != run.thread;
                    if (drifted || run.switched) && !self.thread.thread_id.is_empty() {
                        self.follow = false;
                        self.opening = true;
                        self.open_ticket = self.open_ticket.wrapping_add(1).max(1);
                        self.link.open(
                            Some(self.thread.agent.clone()),
                            Some(self.thread.thread_id.clone()),
                            self.thread.folder.clone(),
                            self.open_ticket,
                        );
                    }
                }
            }
            ServerNotice::Job { .. } => self.link.jobs(),
            ServerNotice::Review { .. } => refresh_reviews(&self.link),
            ServerNotice::Service {
                id,
                name,
                state,
                on_crash,
            } => apply_service(&mut self.service, &self.link, id, name, state, on_crash),
            ServerNotice::TerminalOutput { terminal_id, data } => {
                let same = self.terminal.read(cx).session_id() == Some(terminal_id.as_str());
                if !same {
                    return;
                }
                let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data) else {
                    return;
                };
                self.terminal
                    .update(cx, |terminal, cx| terminal.push_bytes(&bytes, cx));
            }
            ServerNotice::TerminalExit { terminal_id, code } => {
                let same = self.terminal.read(cx).session_id() == Some(terminal_id.as_str());
                if same {
                    self.terminal
                        .update(cx, |terminal, cx| terminal.mark_exit(code, cx));
                }
            }
        }
    }

    fn away_from_run(&self) -> bool {
        let Some(run) = &self.run else {
            return false;
        };
        if run.thread.is_empty() {
            return !self.thread.thread_id.is_empty() || run.agent != self.thread.agent;
        }
        run.agent != self.thread.agent || run.thread != self.thread.thread_id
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
                if let Some(row) = self.thread.threads.iter_mut().find(|row| row.id == id) {
                    row.agent = agent.clone();
                }
                self.thread.agent = agent;
                self.thread.thread_id = id;
            }
            self.thread.chosen = false;
            self.thread.keep_choice = false;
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
        self.thread
            .threads
            .retain(|row| !(row.agent == agent && row.id == id));
        if quiet {
            self.quiet_delete = None;
        }
        if quiet || self.thread.thread_id != id || self.thread.agent != agent {
            return;
        }
        if let Some(opened) = opened {
            self.show_thread(opened);
            return;
        }
        if self.thread.thread_id == id && self.thread.agent == agent {
            self.thread.thread_id.clear();
            self.thread.agent.clear();
            self.thread.chosen = false;
            self.preview = "New thread".to_string();
            self.lines.clear();
            self.held.clear();
        }
    }

    pub(super) fn adopt(&mut self, opened: OpenedThread) {
        self.picking = false;
        self.retargeting = false;
        let retire = self.retire.take();
        let previous_id = self.thread.thread_id.clone();
        self.thread.agent = opened.agent.clone();
        self.thread.thread_id = opened.id.clone();
        self.thread.chosen = true;
        if !opened.model.is_empty() {
            self.model = opened.model;
        }
        if !opened.thinking.is_empty() {
            self.thinking = opened.thinking;
        }
        self.levels = opened.levels;
        self.models = opened.models;
        if !opened.folder.is_empty() {
            self.thread.folder = opened.folder.clone();
        }
        let updated_at = opened.updated_at;
        if let Some(row) = self
            .thread
            .threads
            .iter_mut()
            .find(|row| !previous_id.is_empty() && row.id == previous_id)
        {
            row.id = self.thread.thread_id.clone();
            row.agent = self.thread.agent.clone();
            row.updated_at = updated_at;
        } else if let Some(row) = self
            .thread
            .threads
            .iter_mut()
            .find(|row| row.id == self.thread.thread_id && row.agent == self.thread.agent)
        {
            row.updated_at = updated_at;
            if !self.thread.folder.is_empty() {
                row.folder = self.thread.folder.clone();
            }
        } else if !self.thread.thread_id.is_empty() {
            self.thread.threads.insert(
                0,
                ThreadRow {
                    id: self.thread.thread_id.clone(),
                    agent: self.thread.agent.clone(),
                    preview: self.preview.clone(),
                    updated_at,
                    folder: self.thread.folder.clone(),
                },
            );
        }
        if let Some((agent, id)) = retire
            && (agent != self.thread.agent || id != self.thread.thread_id)
        {
            self.quiet_delete = Some((agent.clone(), id.clone()));
            self.link.delete(agent, id);
        }
        self.sync_code_folder();
    }

    pub(super) fn show_thread(&mut self, opened: OpenedThread) {
        self.picking = false;
        let retire = self.retire.take();
        self.start_error.clear();
        let pending = self.thread.thread_id.is_empty()
            || (self.thread.agent == opened.agent && self.thread.thread_id == opened.id);
        let keep_title = pending && real_title(&self.preview) && !real_title(&opened.preview);
        self.thread.agent = opened.agent.clone();
        self.thread.thread_id = opened.id;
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
            self.thread.folder = opened.folder.clone();
        }
        let keep_lines = (pending && opened.lines.is_empty() && !self.lines.is_empty())
            || self.queued.as_ref().is_some_and(|queued| {
                !self.lines.is_empty()
                    && ((queued.thread.is_empty() && queued.ticket == self.open_ticket)
                        || (queued.agent == self.thread.agent
                            && queued.thread == self.thread.thread_id))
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
            .thread
            .threads
            .iter_mut()
            .find(|row| row.id == self.thread.thread_id && row.agent == self.thread.agent)
        {
            row.preview = self.preview.clone();
            row.updated_at = updated_at;
            if !self.thread.folder.is_empty() {
                row.folder = self.thread.folder.clone();
            }
        } else if !self.thread.thread_id.is_empty() {
            self.thread.threads.insert(
                0,
                ThreadRow {
                    id: self.thread.thread_id.clone(),
                    agent: self.thread.agent.clone(),
                    preview: self.preview.clone(),
                    updated_at,
                    folder: self.thread.folder.clone(),
                },
            );
        }
        let keep = self.thread.keep_choice;
        self.thread.keep_choice = false;
        self.thread.chosen = self.thread.chosen || keep || has_conversation(&self.lines);
        self.align_open_title();
        if !self.thread.thread_id.is_empty() {
            self.thread.seen.insert(
                (self.thread.agent.clone(), self.thread.thread_id.clone()),
                SeenThread {
                    preview: self.preview.clone(),
                    model: self.model.clone(),
                    thinking: self.thinking.clone(),
                    folder: self.thread.folder.clone(),
                    lines: self.lines.clone(),
                },
            );
        }
        if let Some((agent, id)) = retire
            && (agent != self.thread.agent || id != self.thread.thread_id)
        {
            self.quiet_delete = Some((agent.clone(), id.clone()));
            self.link.delete(agent, id);
        }
        self.sync_code_folder();
    }

    fn align_open_title(&mut self) {
        let Some(index) = self
            .thread
            .threads
            .iter()
            .position(|row| row.id == self.thread.thread_id && row.agent == self.thread.agent)
        else {
            return;
        };
        let row_title = self.thread.threads[index].preview.clone();
        if real_title(&row_title) {
            self.preview = row_title;
        } else if real_title(&self.preview) {
            self.thread.threads[index].preview = self.preview.clone();
        }
        let key = (self.thread.agent.clone(), self.thread.thread_id.clone());
        if let Some(seen) = self.thread.seen.get_mut(&key) {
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
            if !real_title(&row.preview)
                && let Some(old) = current
                    .iter()
                    .find(|old| old.id == row.id && old.agent == row.agent)
                && real_title(&old.preview)
            {
                row.preview = old.preview.clone();
            }
            if row.folder.is_empty()
                && let Some(old) = current
                    .iter()
                    .find(|old| old.id == row.id && old.agent == row.agent)
            {
                row.folder = old.folder.clone();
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
        if old.updated_at.is_empty() {
            held.push(old.clone());
        }
    }
    held.extend(rows);
    held
}

fn real_title(preview: &str) -> bool {
    let preview = preview.trim();
    !preview.is_empty() && preview != "New thread" && !is_marker(preview)
}

fn is_marker(preview: &str) -> bool {
    mancer_protocol::is_memory_marker(preview)
}

fn apply_service(
    pane: &mut ServicePane,
    link: &Link,
    id: String,
    name: String,
    state: String,
    on_crash: String,
) {
    if let Some(row) = pane.services.iter_mut().find(|row| row.id == id) {
        row.name = name;
        row.state = state;
        row.on_crash = on_crash;
    } else {
        pane.services.push(ServiceStatus {
            id: id.clone(),
            name,
            state,
            port: 0,
            on_crash,
        });
    }
    link.services();
    if pane.service_id.as_deref() == Some(id.as_str()) {
        link.service_logs(id);
    }
}

fn refresh_reviews(link: &Link) {
    link.reviews();
}

fn replace_services(pane: &mut ServicePane, rows: Vec<ServiceStatus>) {
    if pane
        .service_id
        .as_ref()
        .is_some_and(|id| !rows.iter().any(|row| &row.id == id))
    {
        pane.service_id = None;
        pane.service_logs.clear();
    }
    pane.services = rows;
}

#[cfg(test)]
mod tests {
    use mancer_protocol::{ServiceStatus, ThreadRow};

    use super::{
        apply_service, is_marker, keep_titles, real_title, refresh_reviews, replace_services,
    };
    use crate::session::{Command, Link};

    #[test]
    fn a_service_notice_reloads_the_list_for_an_existing_row() {
        let (link, rx) = Link::pair();
        let mut pane = super::super::ServicePane {
            services: vec![ServiceStatus {
                id: "local/api".into(),
                name: "api".into(),
                state: "running".into(),
                port: 41000,
                on_crash: "report".into(),
            }],
            service_id: Some("local/api".into()),
            service_logs: "old".into(),
        };
        apply_service(
            &mut pane,
            &link,
            "local/api".into(),
            "api".into(),
            "starting".into(),
            "report".into(),
        );
        let commands: Vec<Command> = rx.try_iter().collect();
        if !commands
            .iter()
            .any(|command| matches!(command, Command::Services))
        {
            panic!("the desk kept the old service list");
        }
        if !commands
            .iter()
            .any(|command| matches!(command, Command::ServiceLogs(id) if id == "local/api"))
        {
            panic!("open logs were not refreshed");
        }
        if pane.services[0].state != "starting" {
            panic!("the row stayed {}", pane.services[0].state);
        }
        replace_services(&mut pane, Vec::new());
        if pane.service_id.is_some() || !pane.service_logs.is_empty() || !pane.services.is_empty() {
            panic!("a removed service stayed open");
        }
    }

    #[test]
    fn a_review_notice_reloads_the_list() {
        let (link, rx) = Link::pair();
        refresh_reviews(&link);
        let commands: Vec<Command> = rx.try_iter().collect();
        if !commands
            .iter()
            .any(|command| matches!(command, Command::Reviews))
        {
            panic!("the desk kept the old review list");
        }
    }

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
        let Some(new) = rows.iter().find(|row| row.id == "new") else {
            panic!("new thread");
        };
        assert_eq!(new.preview, "hello");
    }
}
