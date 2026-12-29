use super::*;

impl Desk {
    pub(in super::super) fn send_prompt(
        &mut self,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_current_busy() || self.voice.is_active() {
            return;
        }
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        let text = text.to_string();
        let opens_agent = (self.thread.target.is_none() || self.retargeting) && !self.opening;
        if opens_agent && matches!(self.current_open_target(), OpenTarget::Agent { .. }) {
            if self.thread_start.is_none() {
                self.thread_start = Some(ThreadStart::Draft(text));
                self.load_workspace_choices();
                super::super::pane::open_thread_dialog(cx.entity(), window, cx);
            }
            cx.notify();
            return;
        }
        self.composer
            .update(cx, |composer, cx| composer.set_value("", window, cx));
        self.mention = None;
        self.slash = None;
        self.suggest_index = 0;
        self.suggest_dismissed = None;
        self.path_query = None;
        self.paths.clear();
        self.lines.push(Entry::User(text.clone()));
        self.thread.chosen = true;
        if self.preview == "New thread" {
            self.preview = clip_preview(&text);
            if let Some(active) = &self.thread.target
                && let Some(row) = self
                    .thread
                    .threads
                    .iter_mut()
                    .find(|row| &row.target == active)
            {
                row.title = self.preview.clone();
            }
        }
        self.trim_lines();
        if let Some(target) = self.thread.target.clone()
            && !self.retargeting
        {
            self.begin_prompt(target, text);
            cx.notify();
            return;
        }
        let open_target = self.current_open_target();
        if !self.opening {
            let folder = resolve_folder_for_open(
                &open_target,
                None,
                self.thread.folder.as_deref(),
                self.thread.default_project.as_deref(),
                &self.thread.threads,
                &self.thread.seen,
                &self.bots,
            );
            self.thread.pending_target = Some(open_target.clone());
            self.thread.folder = folder.clone();
            self.opening = true;
            self.open_ticket = self.open_ticket.wrapping_add(1).max(1);
            let plan = self.workspace_plan(&text);
            self.link
                .open_plan(open_target.clone(), folder, Some(plan), self.open_ticket);
        }
        self.queued = Some(HeldPrompt {
            target: self.thread.target.clone(),
            ticket: self.open_ticket,
            text,
        });
        cx.notify();
    }

    pub(super) fn begin_prompt(&mut self, target: TurnSource, text: String) {
        self.start_run(&target);
        self.link.prompt(target, text);
    }

    pub(in super::super) fn retry_from(&mut self, line_index: usize, cx: &mut Context<Self>) {
        if self.is_current_busy() {
            return;
        }
        let Some(target) = self.thread.target.clone() else {
            return;
        };
        if !matches!(target, TurnSource::Chief { .. } | TurnSource::Bot { .. }) {
            return;
        }
        let Some((user_line_index, text, resume_user)) = retry_target(&self.lines, line_index)
        else {
            return;
        };
        self.lines.truncate(user_line_index);
        self.reply_views.retain(|idx, _| *idx < user_line_index);
        self.thinking_open.retain(|idx| *idx < user_line_index);
        self.tools.clear();
        self.tool_open = self.tool_open.filter(|idx| *idx < user_line_index);
        self.agent_open = self
            .agent_open
            .take()
            .filter(|(idx, _)| *idx < user_line_index);
        self.open_tool = None;
        self.start_error.clear();
        self.lines.push(Entry::User(text.clone()));
        self.thread.chosen = true;
        self.trim_lines();
        self.start_run(&target);
        self.link.prompt_from(target, text, Some(resume_user));
        cx.notify();
    }

    pub(super) fn start_run(&mut self, target: &TurnSource) {
        self.turn_outcomes.remove(target);
        if self.runs.len() < MAX_CONCURRENT_RUNS || self.runs.contains_key(target) {
            self.runs.insert(
                target.clone(),
                ActiveRun {
                    title: self.preview.clone(),
                    lines: Vec::new(),
                    tools: ToolFace::new(),
                    held: String::new(),
                    tool_open: None,
                    open_tool: None,
                    agent_open: None,
                    parked: false,
                    seeded_from_history: true,
                    received_chunk: true,
                },
            );
        }
        self.phase = 0;
    }

    pub(super) fn deliver_prompt(
        &mut self,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composer
            .update(cx, |composer, cx| composer.set_value("", window, cx));
        self.mention = None;
        self.slash = None;
        self.suggest_index = 0;
        self.suggest_dismissed = None;
        self.path_query = None;
        self.paths.clear();
        self.lines.push(Entry::User(text.clone()));
        self.thread.chosen = true;
        if self.preview == "New thread" {
            self.preview = clip_preview(&text);
        }
        self.trim_lines();
        let open_target = self.current_open_target();
        if !self.opening {
            let folder = resolve_folder_for_open(
                &open_target,
                None,
                self.thread.folder.as_deref(),
                self.thread.default_project.as_deref(),
                &self.thread.threads,
                &self.thread.seen,
                &self.bots,
            );
            self.thread.pending_target = Some(open_target.clone());
            self.thread.folder = folder.clone();
            self.opening = true;
            self.open_ticket = self.open_ticket.wrapping_add(1).max(1);
            let plan = self.workspace_plan(&text);
            self.link
                .open_plan(open_target, folder, Some(plan), self.open_ticket);
        }
        self.queued = Some(HeldPrompt {
            target: self.thread.target.clone(),
            ticket: self.open_ticket,
            text,
        });
        cx.notify();
    }

    pub(in super::super) fn saved_agent_names(&self) -> Vec<String> {
        saved_agent_names(&self.roster)
    }

    pub(in super::super) fn new_chat_choices(&self) -> Vec<NewChatChoice> {
        let bots = if self.features.bots {
            self.bots.as_slice()
        } else {
            &[]
        };
        build_new_chat_choices(&self.roster, bots)
    }

    pub(in super::super) fn refresh_models_if_needed(&self) {
        if let Some(target) = self.thread.target.clone() {
            self.link.models(target);
        }
    }
}
