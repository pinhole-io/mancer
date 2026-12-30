use super::*;

impl Desk {
    pub(super) fn on_tool_chunk(
        &mut self,
        source: TurnSource,
        id: String,
        title: String,
        input: String,
        output: String,
        changes: Vec<FileChange>,
    ) {
        self.turn_router()
            .on_tool_chunk(source, id, title, input, output, changes);
    }

    pub(in super::super) fn toggle_tools(&mut self, start: usize) {
        self.tool_open = if self.tool_open == Some(start) {
            None
        } else {
            Some(start)
        };
    }

    pub(in super::super) fn toggle_agent(&mut self, start: usize, name: String) {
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

    pub(in super::super) fn toggle_thinking(&mut self, index: usize) {
        if !self.thinking_open.remove(&index) {
            self.thinking_open.insert(index);
        }
    }

    pub(in super::super) fn tick_tools(&mut self) -> bool {
        let mut changed = self.tools.tick();
        for run in self.runs.values_mut() {
            if run.parked && run.tools.tick() {
                changed = true;
            }
        }
        changed
    }

    pub(in super::super) fn trim_lines(&mut self) {
        trim_active_lines(
            &mut self.lines,
            &mut self.tools,
            &mut self.tool_open,
            &mut self.open_tool,
            &mut self.agent_open,
        );
    }
}

impl TurnRouter<'_> {
    pub(super) fn on_tool_chunk(
        &mut self,
        source: TurnSource,
        id: String,
        title: String,
        input: String,
        output: String,
        changes: Vec<FileChange>,
    ) {
        if title.is_empty() && input.is_empty() && output.is_empty() && changes.is_empty() {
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
            push_tool_entry(self.lines, self.tools, id, title, input, output, changes);
            self.trim_active();
        } else if let Some(run) = self.runs.get_mut(&source) {
            push_tool_entry(
                &mut run.lines,
                &mut run.tools,
                id,
                title,
                input,
                output,
                changes,
            );
            trim_entry_vec(&mut run.lines, &mut run.tools);
        }
    }
}

pub(super) fn merge_tool_card(card: &mut ToolCard, record: &LogRecord) {
    if let Some(title) = tool_title_line(&record.text) {
        card.title = title;
    }
    if let Some(body) = tool_body_after_title(&record.text) {
        if is_ask_user_title(&card.title) {
            store_ask_user_body(card, body);
        } else {
            card.output = body;
        }
    }
    if !record.changes.is_empty() {
        card.changes = record.changes.clone();
    }
}

pub(super) fn store_ask_user_body(card: &mut ToolCard, body: String) {
    if ask_user_body_is_result(&body) {
        card.output = body;
    } else if card.input.is_empty() {
        card.input = body;
    } else {
        card.output = body;
    }
}

pub(super) fn tool_body_after_title(text: &str) -> Option<String> {
    let mut lines = text.lines().skip_while(|line| line.is_empty());
    lines.next()?;
    let body = lines.collect::<Vec<_>>().join("\n");
    (!body.trim().is_empty()).then_some(body)
}

pub(super) fn tool_title_line(text: &str) -> Option<String> {
    text.lines()
        .find(|line| !line.is_empty())
        .map(str::to_string)
}

pub(super) fn tool_history_entry(record: &LogRecord) -> Entry {
    if record.tool_id.is_empty() && record.changes.is_empty() {
        return plain_tool(if record.text.is_empty() {
            &record.tool_id
        } else {
            &record.text
        });
    }
    let title = tool_title_line(&record.text)
        .or_else(|| record.changes.first().map(|change| change.path.clone()))
        .unwrap_or_else(|| record.tool_id.clone());
    let id = if record.tool_id.is_empty() {
        format!("log-{}", record.seq)
    } else {
        record.tool_id.clone()
    };
    let mut card = ToolCard {
        id,
        title,
        input: String::new(),
        output: String::new(),
        changes: record.changes.clone(),
    };
    if is_ask_user_title(&card.title)
        && let Some(body) = tool_body_after_title(&record.text)
    {
        store_ask_user_body(&mut card, body);
    }
    Entry::Tool(card)
}

pub(super) fn user_entry(text: &str) -> Option<Entry> {
    let text = mancer_protocol::visible_user_text(text);
    if text.is_empty() {
        None
    } else {
        Some(Entry::User(text))
    }
}

pub(super) fn apply_service(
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
            restart: mancer_protocol::ServiceRestart::default(),
        });
    }
    link.services();
    if pane.service_id.as_deref() == Some(id.as_str()) {
        link.service_logs(id);
    }
}

pub(super) fn refresh_reviews(link: &Link, folder: String) {
    link.reviews(folder);
}

pub(super) fn replace_services(pane: &mut ServicePane, rows: Vec<ServiceStatus>) {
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
