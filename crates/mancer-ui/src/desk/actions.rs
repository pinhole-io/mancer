//! Desk actions for the prompt, the menus, and the side lists.

use gpui::{Context, Entity, ScrollHandle, Window};

use crate::workspace::{CodeEditor, FileTree, TerminalView};
use mancer_protocol::{AgentConfig, Decision, JobList, JobSave, JobStatus};

use crate::composer::Composer;
use crate::mention::active_mention;
use crate::session::Link;

use super::pane::{menu_hits, shown_levels};
use super::schedule::{clock_from, kind_from, when_text};
use super::settings::fill_field;
use super::transcript::{ToolFace, clip_preview, composer_insert, has_conversation};
use super::*;

impl Desk {
    pub(super) fn new(
        composer: Entity<Composer>,
        search: Entity<Composer>,
        menu_search: Entity<Composer>,
        job_fields: JobFields,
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
                threads: Vec::new(),
                thread_id: String::new(),
                agent: String::new(),
                chosen: false,
                keep_choice: false,
                folder: String::new(),
                seen: std::collections::HashMap::new(),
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
            pending: None,
            held: String::new(),
            run: None,
            opening: false,
            follow: false,
            deciding: false,
            sending: false,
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

    pub(super) fn busy(&self) -> bool {
        self.run.is_some() || self.opening || self.sending || self.pending.is_some()
    }

    pub(super) fn thinking(&self) -> bool {
        self.viewing_run() && self.pending.is_none()
    }

    pub(super) fn generating(&self) -> bool {
        self.thinking() || self.working_thread().is_some()
    }

    pub(super) fn working_thread(&self) -> Option<(String, String, u8)> {
        let (agent, thread, parked_waiting) = {
            let run = self.run.as_ref()?;
            (run.agent.clone(), run.thread.clone(), run.pending.is_some())
        };
        let waiting = if self.viewing_run() {
            self.pending.is_some()
        } else {
            parked_waiting
        };
        if turn_is_running(Some((&agent, &thread)), waiting, &agent, &thread) {
            Some((agent, thread, self.phase))
        } else {
            None
        }
    }

    pub(super) fn viewing_run(&self) -> bool {
        match &self.run {
            Some(run) if run.thread.is_empty() => {
                self.thread.thread_id.is_empty() && run.agent == self.thread.agent
            }
            Some(run) => run.agent == self.thread.agent && run.thread == self.thread.thread_id,
            None => self.sending,
        }
    }

    pub(super) fn pulse(&mut self) {
        self.phase = self.phase.wrapping_add(1) % 3;
    }

    pub(super) fn send_prompt(&mut self, text: String, cx: &mut Context<Self>) {
        if self.queued.is_some() || self.sending || self.pending.is_some() || self.viewing_run() {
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
            if let Some(row) = self
                .thread
                .threads
                .iter_mut()
                .find(|row| row.id == self.thread.thread_id && row.agent == self.thread.agent)
            {
                row.preview = self.preview.clone();
            }
        }
        self.trim_lines();
        self.menu = Menu::Closed;
        if self.opening
            || self.thread.thread_id.is_empty()
            || self.retargeting
            || self.run.is_some()
            || self.follow
        {
            self.queued = Some(HeldPrompt {
                agent: self.thread.agent.clone(),
                thread: self.thread.thread_id.clone(),
                ticket: self.open_ticket,
                text,
            });
            cx.notify();
            return;
        }
        self.begin_prompt(text);
        cx.notify();
    }

    fn begin_prompt(&mut self, text: String) {
        self.sending = true;
        self.run = Some(RunHold {
            agent: self.thread.agent.clone(),
            thread: self.thread.thread_id.clone(),
            preview: self.preview.clone(),
            lines: Vec::new(),
            tools: ToolFace::new(),
            pending: None,
            held: String::new(),
            tool_open: None,
            open_tool: None,
            switched: false,
        });
        self.phase = 0;
        self.link.prompt(text);
    }

    pub(super) fn after_open(&mut self, ticket: u64) {
        if let Some(queued) = self.queued.as_mut()
            && queued.thread.is_empty()
            && queued.ticket == ticket
        {
            queued.agent = self.thread.agent.clone();
            queued.thread = self.thread.thread_id.clone();
        }
        if self.follow && self.run.is_none() && !self.thread.thread_id.is_empty() {
            self.follow = false;
            self.opening = true;
            self.open_ticket = self.open_ticket.wrapping_add(1).max(1);
            self.link.open(
                Some(self.thread.agent.clone()),
                Some(self.thread.thread_id.clone()),
                self.thread.folder.clone(),
                self.open_ticket,
            );
            return;
        }
        self.flush_queued();
    }

    fn flush_queued(&mut self) {
        if self.opening || self.follow || self.run.is_some() || self.thread.thread_id.is_empty() {
            return;
        }
        let Some(queued) = self.queued.as_ref() else {
            return;
        };
        if queued.agent != self.thread.agent || queued.thread != self.thread.thread_id {
            return;
        }
        let text = self.queued.take().map(|queued| queued.text);
        let Some(text) = text else {
            return;
        };
        self.begin_prompt(text);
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
        if let Some(query) = query {
            self.link.paths(query);
        }
        cx.notify();
    }

    pub(super) fn add_context(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    pub(super) fn show_run(
        &mut self,
        thread: String,
        name: String,
        prompt: String,
        response: String,
        done: bool,
    ) {
        self.schedule.runs_open = false;
        if !thread.is_empty() {
            self.open_thread(None, Some(thread));
            return;
        }
        self.lines.clear();
        self.tools.clear();
        self.tool_open = None;
        self.held.clear();
        self.preview = name;
        self.thread.thread_id.clear();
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

    pub(super) fn open_thread(&mut self, agent: Option<String>, id: Option<String>) {
        let agent = agent.unwrap_or_else(|| self.thread.agent.clone());
        let on_run = self
            .run
            .as_ref()
            .is_some_and(|run| run.agent == agent && id.as_deref() == Some(run.thread.as_str()));
        if on_run {
            if self.viewing_run() {
                self.menu = Menu::Closed;
                self.pane = Pane::Chat;
                return;
            }
            self.open_ticket = self.open_ticket.wrapping_add(1).max(1);
            self.restore_run();
            return;
        }
        self.park_run();
        self.remember_view();
        self.show_known(&agent, id.as_deref());
        self.menu = Menu::Closed;
        self.pane = Pane::Chat;
        self.follow = self.run.is_some();
        self.opening = true;
        self.open_ticket = self.open_ticket.wrapping_add(1).max(1);
        self.link.open(
            Some(agent),
            id,
            self.thread.folder.clone(),
            self.open_ticket,
        );
    }

    fn park_run(&mut self) {
        let Some(mut run) = self.run.take() else {
            return;
        };
        if run.agent != self.thread.agent || run.thread != self.thread.thread_id {
            self.run = Some(run);
            return;
        }
        run.preview = self.preview.clone();
        run.lines = std::mem::take(&mut self.lines);
        run.tools = std::mem::replace(&mut self.tools, ToolFace::new());
        run.pending = self.pending.take();
        run.held = std::mem::take(&mut self.held);
        run.tool_open = self.tool_open.take();
        run.open_tool = self.open_tool.take();
        run.switched = true;
        self.run = Some(run);
    }

    fn restore_run(&mut self) {
        let Some(mut run) = self.run.take() else {
            return;
        };
        self.menu = Menu::Closed;
        self.pane = Pane::Chat;
        self.thread.agent = run.agent.clone();
        self.thread.thread_id = run.thread.clone();
        self.preview = run.preview.clone();
        self.lines = std::mem::take(&mut run.lines);
        self.tools = std::mem::replace(&mut run.tools, ToolFace::new());
        self.pending = run.pending.take();
        self.held = std::mem::take(&mut run.held);
        self.tool_open = run.tool_open.take();
        self.open_tool = run.open_tool.take();
        self.sending = true;
        self.thread.chosen = true;
        self.opening = false;
        self.run = Some(run);
    }

    fn remember_view(&mut self) {
        if self.thread.thread_id.is_empty() {
            return;
        }
        if self.run.as_ref().is_some_and(|run| {
            run.agent == self.thread.agent && run.thread == self.thread.thread_id
        }) {
            return;
        }
        self.thread.seen.insert(
            (self.thread.agent.clone(), self.thread.thread_id.clone()),
            SeenThread {
                preview: self.preview.clone(),
                model: self.model.clone(),
                thinking: self.thinking.clone(),
                folder: self.thread.folder.clone(),
                lines: capped_lines(&self.lines),
            },
        );
        while self.thread.seen.len() > 8 {
            let extra = self
                .thread
                .seen
                .keys()
                .find(|key| key.1 != self.thread.thread_id)
                .cloned();
            let Some(extra) = extra else {
                break;
            };
            self.thread.seen.remove(&extra);
        }
    }

    fn show_known(&mut self, agent: &str, id: Option<&str>) {
        let Some(id) = id else {
            self.thread.agent = agent.to_string();
            self.thread.thread_id.clear();
            self.lines.clear();
            self.tools.clear();
            self.pending = None;
            self.held.clear();
            self.sending = false;
            self.preview = "New thread".to_string();
            self.thread.chosen = true;
            return;
        };
        let key = (agent.to_string(), id.to_string());
        self.thread.agent = key.0.clone();
        self.thread.thread_id = key.1.clone();
        self.tools.clear();
        self.pending = None;
        self.held.clear();
        self.tool_open = None;
        self.open_tool = None;
        self.sending = false;
        self.thread.chosen = true;
        if let Some(seen) = self.thread.seen.get(&key) {
            self.preview = seen.preview.clone();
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
            .find(|row| row.agent == self.thread.agent && row.id == self.thread.thread_id)
        {
            self.preview = row.preview.clone();
            if !row.folder.is_empty() {
                self.thread.folder = row.folder.clone();
            }
        } else {
            self.preview = "New thread".to_string();
        }
        self.lines.clear();
    }

    pub(super) fn pick_folder(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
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
                desk.thread.folder = text;
                if !desk.thread.thread_id.is_empty() {
                    let agent = desk.thread.agent.clone();
                    desk.open_thread(Some(agent), None);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn delete_thread(&mut self, agent: String, id: String) {
        if self.busy() {
            return;
        }
        self.menu = Menu::Closed;
        self.link.delete(agent, id);
    }

    pub(super) fn start_thread(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pane = Pane::Chat;
        let names = self.saved_agent_names();
        if names.len() <= 1 {
            self.open_thread(names.first().cloned(), None);
            return;
        }
        self.toggle_menu(Menu::Agents, window, cx);
    }

    pub(super) fn choose_agent(&mut self, name: String) {
        self.menu = Menu::Closed;
        self.pane = Pane::Chat;
        if self.picking {
            return;
        }
        match agent_choice(
            &self.thread.agent,
            &self.thread.thread_id,
            has_conversation(&self.lines),
            &name,
        ) {
            AgentChoice::Stay => self.thread.chosen = true,
            AgentChoice::Retarget { retire } => {
                self.thread.chosen = true;
                self.start_error.clear();
                if let Some((agent, id)) = retire.as_ref()
                    && let Some(row) = self
                        .thread
                        .threads
                        .iter_mut()
                        .find(|row| row.agent == *agent && row.id == *id)
                {
                    row.agent = name.clone();
                }
                self.thread.agent = name.clone();
                self.picking = true;
                self.retargeting = true;
                self.retire = retire;
                self.open_thread(Some(name), None);
            }
            AgentChoice::Fresh => {
                self.picking = true;
                self.retargeting = false;
                self.thread.keep_choice = true;
                self.open_thread(Some(name), None);
            }
        }
    }

    pub(super) fn saved_agent_names(&self) -> Vec<String> {
        saved_agent_names(&self.roster)
    }

    pub(super) fn toggle_menu(&mut self, menu: Menu, window: &mut Window, cx: &mut Context<Self>) {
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
        if self.menu == Menu::Models && self.models.is_empty() {
            self.link.models();
        }
        self.menu_search.read(cx).focus(window);
    }

    pub(super) fn clear_menu_query(&mut self, cx: &mut Context<Self>) {
        self.menu_query.clear();
        self.menu_search.update(cx, |field, cx| field.clear(cx));
    }

    pub(super) fn pick_menu_match(&mut self, cx: &mut Context<Self>) {
        let names = match self.menu {
            Menu::Models => self.models.clone(),
            Menu::Thinking => shown_levels(&self.levels),
            Menu::Agents => self.saved_agent_names(),
            Menu::Closed => return,
        };
        let Some(first) = menu_hits(&names, &self.menu_query).into_iter().next() else {
            return;
        };
        match self.menu {
            Menu::Models => self.choose_model(first),
            Menu::Thinking => self.choose_thinking(first),
            Menu::Agents => self.choose_agent(first),
            Menu::Closed => return,
        }
        self.clear_menu_query(cx);
    }

    pub(super) fn choose_model(&mut self, model: String) {
        if self.busy() {
            return;
        }
        self.model = model.clone();
        self.menu = Menu::Closed;
        self.link.set_model(model);
    }

    pub(super) fn choose_thinking(&mut self, level: String) {
        if self.busy() {
            return;
        }
        self.menu = Menu::Closed;
        self.link.set_thinking(level);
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
        self.review.review_id = Some(id.clone());
        self.review.review_diff.clear();
        self.review.review_error.clear();
        self.link.review_diff(id);
    }

    pub(super) fn accept_review(&mut self, id: String) {
        self.link.review_accept(id);
    }

    pub(super) fn toss_review(&mut self, id: String) {
        self.link.review_toss(id);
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
        fill_field(&self.schedule.job_fields.name, previous.clone(), cx);
        fill_field(
            &self.schedule.job_fields.project,
            job.map(|job| job.project.clone()).unwrap_or_default(),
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
            JobMenu::Closed | JobMenu::Time => {}
        }
        form.menu = JobMenu::Closed;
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

pub(super) fn turn_is_running(
    run: Option<(&str, &str)>,
    waiting: bool,
    agent: &str,
    thread: &str,
) -> bool {
    if waiting {
        return false;
    }
    let Some((run_agent, run_thread)) = run else {
        return false;
    };
    !run_thread.is_empty() && run_agent == agent && run_thread == thread
}

pub(super) fn saved_agent_names(roster: &[AgentConfig]) -> Vec<String> {
    roster.iter().map(|row| row.name.clone()).collect()
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum AgentChoice {
    Stay,
    Retarget { retire: Option<(String, String)> },
    Fresh,
}

pub(super) fn agent_choice(
    agent: &str,
    thread_id: &str,
    has_messages: bool,
    name: &str,
) -> AgentChoice {
    if has_messages {
        return AgentChoice::Fresh;
    }
    if agent == name && !thread_id.is_empty() {
        return AgentChoice::Stay;
    }
    let retire = if !thread_id.is_empty() && agent != name {
        Some((agent.to_string(), thread_id.to_string()))
    } else {
        None
    };
    AgentChoice::Retarget { retire }
}

impl Desk {
    pub(super) fn choose(&mut self, decision: Decision) {
        let Some(request) = self.pending.clone() else {
            return;
        };
        if self.deciding {
            return;
        }
        self.deciding = true;
        self.link.decide(request.id, decision);
    }
}

fn capped_lines(lines: &[Entry]) -> Vec<Entry> {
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

    #[test]
    fn a_running_turn_marks_only_that_thread() {
        assert!(turn_is_running(
            Some(("cursor", "asd")),
            false,
            "cursor",
            "asd"
        ));
        assert!(!turn_is_running(
            Some(("cursor", "asd")),
            false,
            "cursor",
            "other"
        ));
        assert!(!turn_is_running(
            Some(("cursor", "asd")),
            true,
            "cursor",
            "asd"
        ));
        assert!(!turn_is_running(Some(("cursor", "")), false, "cursor", ""));
        assert!(!turn_is_running(None, false, "cursor", "asd"));
    }

    #[test]
    fn the_work_mark_steps_through_three_frames() {
        assert_eq!(crate::style::work_size(0), 3.);
        assert_eq!(crate::style::work_size(1), 5.);
        assert_eq!(crate::style::work_size(2), 7.);
        assert_eq!(crate::style::work_size(3), 3.);
    }

    fn row(name: &str, state: &str) -> AgentConfig {
        AgentConfig {
            name: name.to_string(),
            argv: vec![name.to_string()],
            state: state.to_string(),
            error: String::new(),
        }
    }

    #[test]
    fn a_new_thread_lists_every_saved_agent() {
        let names = saved_agent_names(&[row("harn", "running"), row("claude-code", "failed")]);
        assert_eq!(names, vec!["harn".to_string(), "claude-code".to_string()]);
    }

    #[test]
    fn a_click_on_the_open_agent_does_not_start_a_thread() {
        let choice = agent_choice("claude-code", "c1", false, "claude-code");
        assert_eq!(choice, AgentChoice::Stay);
    }

    #[test]
    fn a_click_on_another_agent_keeps_the_open_chat() {
        let choice = agent_choice("claude-code", "c1", false, "harn");
        assert_eq!(
            choice,
            AgentChoice::Retarget {
                retire: Some(("claude-code".to_string(), "c1".to_string())),
            }
        );
    }

    #[test]
    fn a_click_with_no_thread_stays_on_the_open_chat() {
        let choice = agent_choice("", "", false, "harn");
        assert_eq!(choice, AgentChoice::Retarget { retire: None });
    }

    #[test]
    fn a_click_during_a_conversation_starts_a_new_thread() {
        let choice = agent_choice("harn", "h1", true, "claude-code");
        assert_eq!(choice, AgentChoice::Fresh);
    }
}
