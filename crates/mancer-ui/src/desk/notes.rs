//! Notes that arrive from the daemon.

use gpui::{Context, SharedString};
use mancer_protocol::{Decision, LineRole, OpenedThread, ServerNotice, ServiceStatus, ThreadRow};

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
                    self.push_note(message);
                }
                Note::DecideFailed(message) => {
                    self.deciding = false;
                    self.push_note(message);
                }
                Note::Loaded(loaded) => self.load(loaded),
                Note::Threads(rows) => self.threads = rows,
                Note::Opened(opened) => {
                    if self.retargeting {
                        self.adopt(opened);
                    } else {
                        self.show_thread(opened);
                    }
                }
                Note::Models(list) => {
                    self.model = list.current;
                    self.thinking = list.thinking;
                    self.models = list.models;
                    self.levels = list.levels;
                }
                Note::Levels(levels) => self.levels = levels,
                Note::Thinking(level) => self.thinking = level,
                Note::Paths { query, paths } => {
                    if self.path_query.as_deref() == Some(query.as_str()) {
                        self.paths = paths;
                    }
                }
                Note::CallFailed(message) => {
                    if self.picking {
                        self.picking = false;
                        self.retargeting = false;
                        self.sending = false;
                        self.queued_prompt = None;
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
                if self.pending.is_some() {
                    self.held.push_str(&text);
                } else {
                    self.push_reply(&text);
                }
            }
            ServerNotice::Thinking { text } => {
                if text.is_empty() {
                    return;
                }
                append_thinking(&mut self.lines, self.sending, &text);
                self.trim_lines();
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
                self.push_tool(id, text, input, output);
            }
            ServerNotice::PermissionRequested { request } => {
                self.pending = Some(request);
                self.deciding = false;
            }
            ServerNotice::Memory { marker, .. } => {
                self.lines.push(Entry::Memory(marker));
                self.trim_lines();
            }
            ServerNotice::Error { message } => self.push_note(message),
            ServerNotice::TurnEnded => {
                self.sending = false;
                self.tools.settle();
                self.link.refresh();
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

    pub(super) fn load(&mut self, loaded: Loaded) {
        self.threads = loaded.threads;
        if let Some(opened) = loaded.opened {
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
        } else if !self.thread_id.is_empty() {
            self.threads.insert(
                0,
                ThreadRow {
                    id: self.thread_id.clone(),
                    agent: self.agent.clone(),
                    preview: self.preview.clone(),
                    updated_at,
                },
            );
        }
        if let Some(text) = self.queued_prompt.take() {
            self.sending = true;
            self.link.prompt(text);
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
        self.agent = opened.agent.clone();
        self.thread_id = opened.id;
        self.preview = if opened.preview.is_empty() {
            "New thread".to_string()
        } else {
            opened.preview
        };
        if !opened.model.is_empty() {
            self.model = opened.model;
        }
        if !opened.thinking.is_empty() {
            self.thinking = opened.thinking;
        }
        self.levels = opened.levels;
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
        let updated_at = opened.updated_at;
        if let Some(row) = self
            .threads
            .iter_mut()
            .find(|row| row.id == self.thread_id && row.agent == self.agent)
        {
            row.preview = self.preview.clone();
            row.updated_at = updated_at;
        } else if !self.thread_id.is_empty() {
            self.threads.insert(
                0,
                ThreadRow {
                    id: self.thread_id.clone(),
                    agent: self.agent.clone(),
                    preview: self.preview.clone(),
                    updated_at,
                },
            );
        }
        let keep = self.keep_choice;
        self.keep_choice = false;
        self.chosen = keep || has_conversation(&self.lines);
        if let Some((agent, id)) = retire {
            if agent != self.agent || id != self.thread_id {
                self.quiet_delete = Some((agent.clone(), id.clone()));
                self.link.delete(agent, id);
            }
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
