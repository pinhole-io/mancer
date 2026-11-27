//! Desk actions for prompts, menus, targets, and side lists.

use gpui::{Context, Entity, ScrollHandle, Window};
use mancer_protocol::{
    AgentConfig, BotId, BotSummary, Decision, JobList, JobSave, JobStatus, OpenTarget, RequestId,
    ThreadRow, TurnSource, valid_host_folder, valid_job_target,
};

use crate::composer::Composer;
use crate::mention::active_mention;
use crate::session::Link;
use crate::workspace::{CodeEditor, FileTree, TerminalView};

use super::bot_builder::{BotBuilderFields, BotBuilderPane};
use super::pane::{menu_hits, shown_levels};
use super::schedule::{clock_from, kind_from, when_text};
use super::settings::{Pane, Section, fill_field};
use super::transcript::{ToolFace, clip_preview, composer_insert, has_conversation};
use super::*;

impl Desk {
    pub(super) fn new(
        composer: Entity<Composer>,
        search: Entity<Composer>,
        menu_search: Entity<Composer>,
        job_fields: JobFields,
        bot_fields: BotBuilderFields,
        link: Link,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor = cx.new(CodeEditor::new);
        let terminal = cx.new(TerminalView::new);
        Self {
            composer,
            search,
            menu_search,
            menu_query: String::new(),
            schedule: SchedulePane {
                job_fields,
                job_form: None,
                jobs: Vec::new(),
                runs: Vec::new(),
                runs_open: false,
            },
            link,
            scroll: ScrollHandle::new(),
            preview: "New thread".to_string(),
            thread: ThreadPane {
                default_project: None,
                threads: Vec::new(),
                target: None,
                pending_target: None,
                chosen: false,
                keep_choice: false,
                folder: None,
                seen: HashMap::new(),
            },
            picking: false,
            retargeting: false,
            queued: None,
            retire: None,
            quiet_delete: None,
            start_error: String::new(),
            roster: Vec::new(),
            drafts: Vec::new(),
            draft_seq: 0,
            open_ticket: 0,
            settings_error: String::new(),
            settings_from_cli: false,
            expect_roster: false,
            bots: Vec::new(),
            takeovers: BTreeMap::new(),
            live_views: BTreeMap::new(),
            bot_builder: BotBuilderPane::new(bot_fields),
            filter: String::new(),
            model: String::new(),
            thinking: String::new(),
            models: Vec::new(),
            levels: Vec::new(),
            menu: Menu::Closed,
            rail_width: 240.,
            paths: Vec::new(),
            service: ServicePane {
                services: Vec::new(),
                service_id: None,
                service_logs: String::new(),
            },
            review: ReviewPane {
                reviews: Vec::new(),
                review_id: None,
                review_diff: String::new(),
                review_error: String::new(),
            },
            trace_open: false,
            path_query: None,
            mention: None,
            lines: Vec::new(),
            tools: ToolFace::new(),
            tool_open: None,
            open_tool: None,
            agent_open: None,
            approvals: BTreeMap::new(),
            deciding: HashSet::new(),
            runs: HashMap::new(),
            opening: false,
            phase: 0,
            section: if std::env::var_os("MANCER_STYLEGUIDE").is_some() {
                Section::Style
            } else {
                Section::Agents
            },
            pane: if std::env::var_os("MANCER_STYLEGUIDE").is_some() {
                Pane::Settings
            } else {
                Pane::Chat
            },
            code_open: false,
            terminal_open: false,
            workspace_width: 640.,
            tree_width: 220.,
            terminal_height: 220.,
            tree: FileTree::default(),
            editor,
            terminal,
        }
    }

    pub(super) fn has_approval_for(&self, target: &TurnSource) -> bool {
        self.approvals
            .values()
            .any(|req| req.source.as_turn_source().as_ref() == Some(target))
    }

    pub(super) fn is_target_running(&self, target: &TurnSource) -> bool {
        self.runs.contains_key(target) && !self.has_approval_for(target)
    }

    pub(super) fn is_target_busy(&self, target: &TurnSource) -> bool {
        self.runs.contains_key(target) || self.has_approval_for(target)
    }

    pub(super) fn is_current_running(&self) -> bool {
        self.thread
            .target
            .as_ref()
            .is_some_and(|target| self.runs.contains_key(target))
    }

    pub(super) fn is_current_busy(&self) -> bool {
        self.opening
            || self.queued.is_some()
            || self
                .thread
                .target
                .as_ref()
                .is_some_and(|target| self.is_target_busy(target))
    }

    pub(super) fn thinking(&self) -> bool {
        self.thread
            .target
            .as_ref()
            .is_some_and(|target| self.is_target_running(target))
    }

    pub(super) fn generating(&self) -> bool {
        self.runs
            .keys()
            .any(|target| !self.has_approval_for(target))
            || self
                .bots
                .iter()
                .any(|bot| super::bots::bot_is_running_presence(&bot.presence))
    }

    pub(super) fn chief_running_phase(&self) -> Option<u8> {
        self.runs
            .keys()
            .any(|target| {
                matches!(target, TurnSource::Chief { .. }) && !self.has_approval_for(target)
            })
            .then_some(self.phase)
    }

    pub(super) fn active_folder(&self) -> Option<&str> {
        self.thread
            .folder
            .as_deref()
            .filter(|folder| valid_host_folder(folder))
    }

    pub(super) fn can_pick_folder(&self) -> bool {
        matches!(self.thread.target, Some(TurnSource::Agent { .. }))
            || (self.thread.target.is_none()
                && matches!(
                    self.thread.pending_target,
                    None | Some(OpenTarget::Agent { .. })
                ))
    }

    pub(super) fn review_folder(&self) -> Option<String> {
        self.active_folder().map(str::to_owned).or_else(|| {
            self.thread
                .default_project
                .as_deref()
                .filter(|folder| valid_host_folder(folder))
                .map(str::to_owned)
        })
    }

    pub(super) fn pulse(&mut self) {
        self.phase = self.phase.wrapping_add(1) % 3;
    }

    fn current_open_target(&self) -> OpenTarget {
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

    pub(super) fn send_prompt(&mut self, text: String, cx: &mut Context<Self>) {
        if self.is_current_busy() {
            return;
        }
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        let text = text.to_string();
        self.composer.update(cx, |composer, cx| composer.clear(cx));
        self.mention = None;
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
        self.menu = Menu::Closed;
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
            self.link
                .open(open_target.clone(), folder, self.open_ticket);
        }
        self.queued = Some(HeldPrompt {
            target: self.thread.target.clone(),
            ticket: self.open_ticket,
            text,
        });
        cx.notify();
    }

    fn begin_prompt(&mut self, target: TurnSource, text: String) {
        if self.runs.len() < MAX_CONCURRENT_RUNS || self.runs.contains_key(&target) {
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
                },
            );
        }
        self.phase = 0;
        self.link.prompt(target, text);
    }

    pub(super) fn cancel_current_turn(&mut self) {
        let Some(target) = self.thread.target.clone() else {
            return;
        };
        if self.runs.contains_key(&target) {
            self.link.cancel(target);
        }
    }

    pub(super) fn after_open(&mut self, ticket: u64) {
        if let Some(queued) = self.queued.as_mut()
            && queued.target.is_none()
            && queued.ticket == ticket
        {
            queued.target = self.thread.target.clone();
        }
        self.flush_queued();
    }

    fn flush_queued(&mut self) {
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

    pub(super) fn on_draft(&mut self, text: &str, cursor: usize, cx: &mut Context<Self>) {
        let mention = active_mention(text, cursor);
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

    pub(super) fn add_context(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_folder().is_none() {
            return;
        }
        self.insert_mark("@", window, cx);
    }

    pub(super) fn insert_slash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.insert_mark("/", window, cx);
    }

    pub(super) fn insert_mark(&mut self, mark: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = Menu::Closed;
        let mark = mark.to_string();
        self.composer
            .update(cx, |composer, cx| composer.insert_mark(&mark, cx));
        self.composer.read(cx).focus(window);
    }

    pub(super) fn send_draft(&mut self, cx: &mut Context<Self>) {
        self.composer
            .update(cx, |composer, cx| composer.submit_current(cx));
    }

    pub(super) fn pick_path(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(mention) = self.mention.clone() else {
            return;
        };
        self.composer.update(cx, |composer, cx| {
            let (text, cursor) = composer_insert(composer, &mention, &path);
            composer.apply_text(text, cursor, cx);
        });
    }

    pub(super) fn open_job_session(&mut self, agent_spec: &str, session_id: &str) {
        if session_id.is_empty() {
            return;
        }
        let target = open_target_from_job(agent_spec, session_id);
        self.open_target(target, None);
    }

    pub(super) fn show_run(
        &mut self,
        agent_spec: String,
        thread: String,
        name: String,
        prompt: String,
        response: String,
        done: bool,
    ) {
        self.schedule.runs_open = false;
        if !thread.is_empty() {
            self.open_job_session(&agent_spec, &thread);
            return;
        }
        self.park_active_run();
        self.remember_view();
        self.lines.clear();
        self.tools.clear();
        self.tool_open = None;
        self.open_tool = None;
        self.agent_open = None;
        self.preview = name;
        self.thread.target = None;
        self.thread.pending_target = None;
        if !prompt.is_empty() {
            self.lines.push(Entry::User(prompt));
        }
        if !done {
            self.lines.push(Entry::Note("Running.".into()));
        } else if response.is_empty() {
            self.lines.push(Entry::Note("No response.".into()));
        } else {
            self.lines.push(Entry::Reply(response));
        }
    }

    pub(super) fn open_target(&mut self, target: OpenTarget, explicit_folder: Option<String>) {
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
            self.menu = Menu::Closed;
            self.pane = Pane::Chat;
            return;
        }

        self.park_active_run();
        self.remember_view();
        self.menu = Menu::Closed;
        self.pane = Pane::Chat;
        self.thread.folder = resolved_folder.clone();
        self.thread.pending_target = Some(target.clone());

        if let Some(turn_source) = matched_source
            && self.runs.contains_key(&turn_source)
        {
            let seeded = self.restore_active_run(&turn_source);
            self.sync_workspace_after_target_change();
            if seeded {
                self.open_ticket = self.open_ticket.wrapping_add(1).max(1);
                self.opening = false;
                return;
            }
        } else {
            self.show_known_target(&target);
            self.sync_workspace_after_target_change();
        }

        self.opening = true;
        self.open_ticket = self.open_ticket.wrapping_add(1).max(1);
        self.link.open(target, resolved_folder, self.open_ticket);
    }

    pub(super) fn park_active_run(&mut self) {
        let Some(active) = self.thread.target.clone() else {
            return;
        };
        let Some(run) = self.runs.get_mut(&active) else {
            return;
        };
        if run.parked {
            return;
        }
        run.title = self.preview.clone();
        run.lines = std::mem::take(&mut self.lines);
        run.tools = std::mem::replace(&mut self.tools, ToolFace::new());
        run.tool_open = self.tool_open.take();
        run.open_tool = self.open_tool.take();
        run.agent_open = self.agent_open.take();
        run.parked = true;
    }

    pub(super) fn restore_active_run(&mut self, target: &TurnSource) -> bool {
        let Some(run) = self.runs.get_mut(target) else {
            return false;
        };
        self.thread.target = Some(target.clone());
        self.thread.pending_target = Some(OpenTarget::from(target.clone()));
        if !run.title.is_empty() {
            self.preview = run.title.clone();
        }
        if run.parked {
            self.lines = std::mem::take(&mut run.lines);
            self.tools = std::mem::replace(&mut run.tools, ToolFace::new());
            self.tool_open = run.tool_open.take();
            self.open_tool = run.open_tool.take();
            self.agent_open = run.agent_open.take();
            run.parked = false;
        }
        self.thread.chosen = true;
        run.seeded_from_history
    }

    pub(super) fn remember_view(&mut self) {
        let Some(active) = self.thread.target.clone() else {
            return;
        };
        if self.runs.contains_key(&active) {
            return;
        }
        self.thread.seen.insert(
            active.clone(),
            SeenThread {
                title: self.preview.clone(),
                model: self.model.clone(),
                thinking: self.thinking.clone(),
                folder: self.thread.folder.clone(),
                lines: capped_lines(&self.lines),
            },
        );
        while self.thread.seen.len() > 12 {
            let extra = self.thread.seen.keys().find(|key| *key != &active).cloned();
            let Some(extra) = extra else {
                break;
            };
            self.thread.seen.remove(&extra);
        }
    }

    fn show_known_target(&mut self, target: &OpenTarget) {
        let exact = exact_turn_source(target);
        self.tools.clear();
        self.tool_open = None;
        self.open_tool = None;
        self.agent_open = None;
        self.thread.chosen = true;

        let Some(turn_source) = exact else {
            self.thread.target = None;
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

        self.thread.target = Some(turn_source.clone());
        if let Some(seen) = self.thread.seen.get(&turn_source) {
            self.preview = seen.title.clone();
            self.model = seen.model.clone();
            self.thinking = seen.thinking.clone();
            self.thread.folder = seen.folder.clone();
            self.lines = seen.lines.clone();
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

    pub(super) fn pick_folder(&mut self, cx: &mut Context<Self>) {
        if self.is_current_busy() || !self.can_pick_folder() {
            return;
        }
        if has_conversation(&self.lines) {
            self.push_note("This thread keeps its folder.");
            return;
        }
        let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose a folder".into()),
        });
        cx.spawn(async move |desk, cx| {
            let chosen = match receiver.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                _ => None,
            };
            let Some(path) = chosen else {
                return;
            };
            let text = path.to_string_lossy().into_owned();
            let _ = desk.update(cx, |desk, cx| {
                desk.thread.folder = Some(text.clone());
                if let Some(TurnSource::Agent { agent, .. }) = desk.thread.target.clone() {
                    desk.open_target(
                        OpenTarget::Agent {
                            agent: Some(agent),
                            thread_id: None,
                        },
                        Some(text),
                    );
                } else {
                    desk.sync_workspace_after_target_change();
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn delete_thread(&mut self, target: TurnSource) {
        if self.is_target_busy(&target) {
            return;
        }
        self.menu = Menu::Closed;
        self.link.delete(target);
    }

    pub(super) fn start_thread(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pane = Pane::Chat;
        let choices = self.new_chat_choices();
        if choices.len() <= 1 {
            if let Some(only) = choices.into_iter().next() {
                self.choose_new_chat(only);
            }
            return;
        }
        self.toggle_menu(Menu::Agents, window, cx);
    }

    pub(super) fn choose_new_chat(&mut self, choice: NewChatChoice) {
        self.menu = Menu::Closed;
        self.pane = Pane::Chat;
        if self.picking {
            return;
        }
        let desired = choice.to_open_target();
        match target_choice(
            self.thread.target.as_ref(),
            has_conversation(&self.lines),
            &desired,
        ) {
            TargetChoice::Stay => self.thread.chosen = true,
            TargetChoice::Retarget { retire } => {
                self.thread.chosen = true;
                self.start_error.clear();
                self.picking = true;
                self.retargeting = true;
                self.retire = retire;
                self.open_target(desired, None);
            }
            TargetChoice::Fresh => {
                self.picking = true;
                self.retargeting = false;
                self.thread.keep_choice = true;
                self.open_target(desired, None);
            }
        }
    }

    pub(super) fn saved_agent_names(&self) -> Vec<String> {
        saved_agent_names(&self.roster)
    }

    pub(super) fn new_chat_choices(&self) -> Vec<NewChatChoice> {
        build_new_chat_choices(&self.roster, &self.bots)
    }

    pub(super) fn filtered_new_chat_choices(&self) -> Vec<NewChatChoice> {
        self.new_chat_choices()
            .into_iter()
            .filter(|choice| choice.matches_query(&self.menu_query))
            .collect()
    }

    pub(super) fn toggle_menu(&mut self, menu: Menu, window: &mut Window, cx: &mut Context<Self>) {
        self.bot_builder.menu = super::bot_builder::BotMenu::Closed;
        self.menu = if self.menu == menu {
            Menu::Closed
        } else {
            menu
        };
        self.clear_menu_query(cx);
        if self.menu == Menu::Closed || self.menu == Menu::Agents {
            self.composer.read(cx).focus(window);
            return;
        }
        if self.menu == Menu::Models
            && let Some(target) = self.thread.target.clone()
        {
            self.link.models(target);
        }
        self.menu_search.read(cx).focus(window);
    }

    pub(super) fn clear_menu_query(&mut self, cx: &mut Context<Self>) {
        self.menu_query.clear();
        self.menu_search.update(cx, |field, cx| field.clear(cx));
    }

    pub(super) fn pick_menu_match(&mut self, cx: &mut Context<Self>) {
        if self.pick_bot_menu_match() {
            self.clear_menu_query(cx);
            cx.notify();
            return;
        }
        match self.menu {
            Menu::Agents => {
                if let Some(first) = self.filtered_new_chat_choices().into_iter().next() {
                    self.choose_new_chat(first);
                    self.clear_menu_query(cx);
                }
            }
            Menu::Models => {
                if let Some(first) = menu_hits(&self.models, &self.menu_query).into_iter().next() {
                    self.choose_model(first);
                    self.clear_menu_query(cx);
                }
            }
            Menu::Thinking => {
                let levels = shown_levels(&self.levels);
                if let Some(first) = menu_hits(&levels, &self.menu_query).into_iter().next() {
                    self.choose_thinking(first);
                    self.clear_menu_query(cx);
                }
            }
            Menu::Closed => {}
        }
    }

    pub(super) fn choose_model(&mut self, model: String) {
        let Some(target) = self.thread.target.clone() else {
            return;
        };
        if self.is_target_busy(&target) {
            return;
        }
        self.model = model.clone();
        self.menu = Menu::Closed;
        self.link.set_model(target, model);
    }

    pub(super) fn choose_thinking(&mut self, level: String) {
        let Some(target) = self.thread.target.clone() else {
            return;
        };
        if self.is_target_busy(&target) {
            return;
        }
        self.menu = Menu::Closed;
        self.link.set_thinking(target, level);
    }

    pub(super) fn choose_approval(&mut self, request_id: RequestId, decision: Decision) {
        if !self
            .approvals
            .contains_key(&ApprovalKey(request_id.clone()))
        {
            return;
        }
        if !self.deciding.insert(request_id.clone()) {
            return;
        }
        self.link.decide(request_id, decision);
    }

    pub(super) fn show_service(&mut self, id: String) {
        if self.service.service_id.as_deref() == Some(id.as_str()) {
            self.service.service_id = None;
            self.service.service_logs.clear();
            self.trace_open = false;
            return;
        }
        self.service.service_logs.clear();
        self.trace_open = false;
        self.service.service_id = Some(id.clone());
        self.link.service_logs(id);
    }

    pub(super) fn stop_service(&mut self, id: String) {
        self.link.service_stop(id);
    }

    pub(super) fn restart_service(&mut self, id: String) {
        self.link.service_restart(id);
    }

    pub(super) fn show_review(&mut self, id: String) {
        if self.review.review_id.as_deref() == Some(id.as_str()) {
            self.review.review_id = None;
            self.review.review_diff.clear();
            self.review.review_error.clear();
            return;
        }
        let Some(folder) = self.review_folder() else {
            return;
        };
        self.review.review_id = Some(id.clone());
        self.review.review_diff.clear();
        self.review.review_error.clear();
        self.link.review_diff(folder, id);
    }

    pub(super) fn accept_review(&mut self, id: String) {
        let Some(folder) = self.review_folder() else {
            return;
        };
        self.link.review_accept(folder, id);
    }

    pub(super) fn toss_review(&mut self, id: String) {
        let Some(folder) = self.review_folder() else {
            return;
        };
        self.link.review_toss(folder, id);
    }

    pub(super) fn show_jobs(&mut self, list: JobList) {
        self.schedule.jobs = list.jobs;
        self.schedule.runs = list.runs;
    }

    pub(super) fn open_runs(&mut self) {
        self.schedule.job_form = None;
        self.schedule.runs_open = true;
    }

    pub(super) fn close_runs(&mut self) {
        self.schedule.runs_open = false;
    }

    pub(super) fn run_job(&mut self, id: String) {
        self.link.run_job(id);
    }

    pub(super) fn pause_job(&mut self, id: String) {
        self.link.pause_job(id);
    }

    pub(super) fn resume_job(&mut self, id: String) {
        self.link.resume_job(id);
    }

    pub(super) fn open_job_form(
        &mut self,
        job: Option<&JobStatus>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.schedule.runs_open = false;
        let previous = job.map(|job| job.id.clone()).unwrap_or_default();
        let clock = clock_from(job.map(|job| job.when.as_str()).unwrap_or("daily 08:00"));
        let catch_up = job
            .map(|job| job.catch_up.clone())
            .filter(|value| matches!(value.as_str(), "skip" | "once" | "all"))
            .unwrap_or_else(|| "once".to_string());
        let overlap = job
            .map(|job| job.overlap.clone())
            .filter(|value| matches!(value.as_str(), "skip" | "queue" | "parallel"))
            .unwrap_or_else(|| "skip".to_string());
        let rate = job
            .map(|job| job.rate.clone())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "1m".to_string());
        let agent = job
            .map(|job| job.agent.clone())
            .filter(|value| valid_job_target(value))
            .unwrap_or_else(|| "mine".to_string());
        let worktree = job.map(|job| job.worktree).unwrap_or(false);
        let default_project = self
            .active_folder()
            .map(str::to_owned)
            .or_else(|| self.thread.default_project.clone())
            .unwrap_or_default();

        fill_field(&self.schedule.job_fields.name, previous.clone(), cx);
        fill_field(
            &self.schedule.job_fields.project,
            job.map(|job| job.project.clone())
                .unwrap_or(default_project),
            cx,
        );
        fill_field(
            &self.schedule.job_fields.prompt,
            job.map(|job| job.prompt.clone()).unwrap_or_default(),
            cx,
        );
        self.schedule.job_form = Some(JobForm {
            previous,
            kind: clock.kind,
            hour: clock.hour,
            minute: clock.minute,
            every: clock.every,
            rate,
            catch_up,
            overlap,
            agent,
            worktree,
            menu: JobMenu::Closed,
        });
        self.schedule.job_fields.name.read(cx).focus(window);
    }

    pub(super) fn close_job_form(&mut self) {
        self.schedule.job_form = None;
    }

    pub(super) fn toggle_job_menu(&mut self, menu: JobMenu) {
        let opened = {
            let Some(form) = self.schedule.job_form.as_mut() else {
                return;
            };
            form.menu = if form.menu == menu {
                JobMenu::Closed
            } else {
                menu
            };
            if form.menu == JobMenu::Time {
                Some((usize::from(form.hour), usize::from(form.minute)))
            } else {
                None
            }
        };
        if let Some((hour, minute)) = opened {
            self.schedule.job_fields.hour_scroll.scroll_to_item(hour);
            self.schedule
                .job_fields
                .minute_scroll
                .scroll_to_item(minute);
        }
    }

    pub(super) fn pick_menu(&mut self, menu: JobMenu, value: String) {
        let Some(form) = self.schedule.job_form.as_mut() else {
            return;
        };
        match menu {
            JobMenu::Kind => form.kind = kind_from(&value),
            JobMenu::Every => form.every = value,
            JobMenu::Rate => form.rate = value,
            JobMenu::CatchUp => form.catch_up = value,
            JobMenu::Overlap => form.overlap = value,
            JobMenu::Target => form.agent = value,
            JobMenu::Closed | JobMenu::Time => {}
        }
        form.menu = JobMenu::Closed;
    }

    pub(super) fn toggle_job_worktree(&mut self) {
        if let Some(form) = self.schedule.job_form.as_mut() {
            form.worktree = !form.worktree;
        }
    }

    pub(super) fn set_clock(&mut self, hour: bool, value: u8) {
        let Some(form) = self.schedule.job_form.as_mut() else {
            return;
        };
        if hour {
            form.hour = value.min(23);
        } else {
            form.minute = value.min(59);
        }
    }

    pub(super) fn save_job(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.schedule.job_form.clone() else {
            return;
        };
        let draft = JobSave {
            name: self
                .schedule
                .job_fields
                .name
                .read(cx)
                .text()
                .trim()
                .to_string(),
            when: when_text(&form),
            catch_up: form.catch_up,
            overlap: form.overlap,
            rate: form.rate,
            prompt: self
                .schedule
                .job_fields
                .prompt
                .read(cx)
                .text()
                .trim()
                .to_string(),
            project: self
                .schedule
                .job_fields
                .project
                .read(cx)
                .text()
                .trim()
                .to_string(),
            agent: form.agent,
            worktree: form.worktree,
            previous: form.previous,
        };
        self.link.save_job(draft);
    }

    pub(super) fn remove_job(&mut self, id: String) {
        self.link.remove_job(id);
    }

    pub(super) fn toggle_trace(&mut self) {
        self.trace_open = !self.trace_open;
    }
}

pub(super) fn saved_agent_names(roster: &[AgentConfig]) -> Vec<String> {
    roster.iter().map(|row| row.name.clone()).collect()
}

pub(super) fn build_new_chat_choices(
    roster: &[AgentConfig],
    bots: &[BotSummary],
) -> Vec<NewChatChoice> {
    let mut choices = vec![NewChatChoice::Chief];
    for bot in bots {
        choices.push(NewChatChoice::Bot {
            bot_id: bot.config.id.clone(),
            name: bot.config.name.clone(),
        });
    }
    for agent in roster {
        choices.push(NewChatChoice::Agent(agent.name.clone()));
    }
    choices
}

pub(super) fn open_target_from_job(agent_spec: &str, session_id: &str) -> OpenTarget {
    if agent_spec == "chief" {
        return OpenTarget::Chief {
            thread_id: Some(session_id.to_string()),
        };
    }
    if let Some(raw_bot) = agent_spec.strip_prefix("bot:")
        && let Ok(bot_id) = BotId::new(raw_bot)
    {
        return OpenTarget::Bot {
            bot_id,
            thread_id: Some(session_id.to_string()),
        };
    }
    let agent = (!agent_spec.is_empty() && agent_spec != "mine").then(|| agent_spec.to_string());
    OpenTarget::Agent {
        agent,
        thread_id: Some(session_id.to_string()),
    }
}

pub(super) fn exact_turn_source(target: &OpenTarget) -> Option<TurnSource> {
    match target {
        OpenTarget::Agent {
            agent: Some(agent),
            thread_id: Some(thread_id),
        } => Some(TurnSource::Agent {
            agent: agent.clone(),
            thread_id: thread_id.clone(),
        }),
        OpenTarget::Bot {
            bot_id,
            thread_id: Some(thread_id),
        } => Some(TurnSource::Bot {
            bot_id: bot_id.clone(),
            thread_id: thread_id.clone(),
        }),
        OpenTarget::Chief {
            thread_id: Some(thread_id),
        } => Some(TurnSource::Chief {
            thread_id: thread_id.clone(),
        }),
        _ => None,
    }
}

fn match_turn_source(
    target: &OpenTarget,
    runs: &HashMap<TurnSource, ActiveRun>,
) -> Option<TurnSource> {
    if let Some(exact) = exact_turn_source(target) {
        return Some(exact);
    }
    match target {
        OpenTarget::Chief { thread_id: None } => runs
            .keys()
            .find(|source| matches!(source, TurnSource::Chief { .. }))
            .cloned(),
        OpenTarget::Bot {
            bot_id,
            thread_id: None,
        } => runs
            .keys()
            .find(|source| matches!(source, TurnSource::Bot { bot_id: id, .. } if id == bot_id))
            .cloned(),
        _ => None,
    }
}

pub(super) fn resolve_folder_for_open(
    target: &OpenTarget,
    explicit_folder: Option<&str>,
    current_folder: Option<&str>,
    default_project: Option<&str>,
    threads: &[ThreadRow],
    seen: &HashMap<TurnSource, SeenThread>,
    bots: &[BotSummary],
) -> Option<String> {
    let clean = |value: Option<&str>| {
        value
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    match target {
        OpenTarget::Chief { .. } => None,
        OpenTarget::Bot { bot_id, .. } => {
            if let Some(explicit) = clean(explicit_folder) {
                return Some(explicit);
            }
            if let Some(exact) = exact_turn_source(target) {
                if let Some(seen_entry) = seen.get(&exact)
                    && let Some(folder) = clean(seen_entry.folder.as_deref())
                {
                    return Some(folder);
                }
                if let Some(row) = threads.iter().find(|row| row.target == exact)
                    && let Some(folder) = clean(row.folder.as_deref())
                {
                    return Some(folder);
                }
            }
            bots.iter()
                .find(|bot| &bot.config.id == bot_id)
                .and_then(|bot| clean(bot.config.project.as_deref()))
        }
        OpenTarget::Agent { .. } => {
            if let Some(explicit) = clean(explicit_folder) {
                return Some(explicit);
            }
            if let Some(exact) = exact_turn_source(target) {
                if let Some(seen_entry) = seen.get(&exact)
                    && let Some(folder) = clean(seen_entry.folder.as_deref())
                {
                    return Some(folder);
                }
                if let Some(row) = threads.iter().find(|row| row.target == exact)
                    && let Some(folder) = clean(row.folder.as_deref())
                {
                    return Some(folder);
                }
            }
            clean(current_folder).or_else(|| clean(default_project))
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum TargetChoice {
    Stay,
    Retarget { retire: Option<TurnSource> },
    Fresh,
}

pub(super) fn target_choice(
    current: Option<&TurnSource>,
    has_messages: bool,
    desired: &OpenTarget,
) -> TargetChoice {
    if has_messages {
        return TargetChoice::Fresh;
    }
    let Some(current) = current else {
        return TargetChoice::Retarget { retire: None };
    };
    let same_kind = match (current, desired) {
        (TurnSource::Chief { .. }, OpenTarget::Chief { .. }) => true,
        (TurnSource::Bot { bot_id: a, .. }, OpenTarget::Bot { bot_id: b, .. }) => a == b,
        (TurnSource::Agent { agent: a, .. }, OpenTarget::Agent { agent: Some(b), .. }) => a == b,
        _ => false,
    };
    if same_kind {
        TargetChoice::Stay
    } else {
        TargetChoice::Retarget {
            retire: Some(current.clone()),
        }
    }
}

pub(super) fn capped_lines(lines: &[Entry]) -> Vec<Entry> {
    const MAX: usize = 256 * 1024;
    let mut total = 0usize;
    let mut start = 0usize;
    for (index, line) in lines.iter().enumerate().rev() {
        total = total.saturating_add(entry_bytes(line));
        if total > MAX {
            start = index.saturating_add(1);
            break;
        }
        start = index;
    }
    lines[start.min(lines.len())..].to_vec()
}

fn entry_bytes(line: &Entry) -> usize {
    match line {
        Entry::User(text) | Entry::Reply(text) | Entry::Thinking(text) => text.len(),
        Entry::Note(text) => text.len(),
        Entry::Tool(_) | Entry::Memory(_) => 64,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mancer_protocol::{BotConfig, BotPresence, BotVmMode};

    fn row(name: &str, state: &str) -> AgentConfig {
        AgentConfig {
            name: name.to_string(),
            argv: vec![name.to_string()],
            state: state.to_string(),
            error: String::new(),
        }
    }

    fn bot(id: &str, project: Option<&str>) -> Result<BotSummary, String> {
        Ok(BotSummary {
            config: BotConfig {
                id: BotId::new(id).map_err(|err| err.to_string())?,
                name: "QA".to_string(),
                role_prompt: String::new(),
                vm_mode: BotVmMode::Browser,
                model: String::new(),
                thinking: String::new(),
                profile_id: None,
                credential_aliases: Vec::new(),
                project: project.map(str::to_owned),
            },
            presence: BotPresence::Idle,
        })
    }

    #[test]
    fn the_work_mark_steps_through_three_frames() {
        assert_eq!(crate::style::work_size(0), 3.);
        assert_eq!(crate::style::work_size(1), 5.);
        assert_eq!(crate::style::work_size(2), 7.);
        assert_eq!(crate::style::work_size(3), 3.);
    }

    #[test]
    fn new_chat_picker_includes_chief_bots_and_agents() -> Result<(), String> {
        let agents = vec![row("harn", "running"), row("claude-code", "failed")];
        let bots = vec![bot("qa-1", None)?];
        let choices = build_new_chat_choices(&agents, &bots);
        assert_eq!(choices[0].menu_label(), "+ Chief");
        assert_eq!(choices[1].menu_label(), "QA (bot:qa-1)");
        assert_eq!(choices[2].menu_label(), "harn");
        assert_eq!(choices[3].menu_label(), "claude-code");
        Ok(())
    }

    #[test]
    fn folder_resolution_respects_chief_bot_and_agent_defaults() -> Result<(), String> {
        let qa_vm = bot("qa-vm", None)?;
        let qa_host = bot("qa-host", Some("/tmp/bot-proj"))?;
        let bots = vec![qa_vm.clone(), qa_host.clone()];

        assert_eq!(
            resolve_folder_for_open(
                &OpenTarget::Chief { thread_id: None },
                None,
                Some("/tmp/current"),
                Some("/tmp/default"),
                &[],
                &HashMap::new(),
                &bots,
            ),
            None
        );
        assert_eq!(
            resolve_folder_for_open(
                &OpenTarget::Bot {
                    bot_id: qa_vm.config.id,
                    thread_id: None,
                },
                None,
                Some("/tmp/current"),
                Some("/tmp/default"),
                &[],
                &HashMap::new(),
                &bots,
            ),
            None
        );
        assert_eq!(
            resolve_folder_for_open(
                &OpenTarget::Bot {
                    bot_id: qa_host.config.id,
                    thread_id: None,
                },
                None,
                None,
                Some("/tmp/default"),
                &[],
                &HashMap::new(),
                &bots,
            )
            .as_deref(),
            Some("/tmp/bot-proj")
        );
        assert_eq!(
            resolve_folder_for_open(
                &OpenTarget::Agent {
                    agent: Some("harn".to_string()),
                    thread_id: None,
                },
                None,
                None,
                Some("/tmp/default"),
                &[],
                &HashMap::new(),
                &bots,
            )
            .as_deref(),
            Some("/tmp/default")
        );
        Ok(())
    }

    #[test]
    fn target_choice_retargets_empty_threads_and_starts_fresh_on_messages() -> Result<(), String> {
        let current = TurnSource::Agent {
            agent: "claude-code".to_string(),
            thread_id: "c1".to_string(),
        };
        assert_eq!(
            target_choice(
                Some(&current),
                false,
                &OpenTarget::Agent {
                    agent: Some("claude-code".to_string()),
                    thread_id: None,
                },
            ),
            TargetChoice::Stay
        );
        assert_eq!(
            target_choice(
                Some(&current),
                false,
                &OpenTarget::Chief { thread_id: None },
            ),
            TargetChoice::Retarget {
                retire: Some(current.clone()),
            }
        );
        assert_eq!(
            target_choice(Some(&current), true, &OpenTarget::Chief { thread_id: None },),
            TargetChoice::Fresh
        );
        Ok(())
    }
}
