//! GPL desktop window. It speaks the public socket protocol only.

mod composer;
mod markdown;
mod mention;
mod style;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use composer::{
    Backspace, Composer, ComposerEvent, InsertNewline, MoveLeft, MoveRight, Paste, Submit,
};
use gpui::{
    AnyElement, App, Application, Bounds, Context, DragMoveEvent, Entity, KeyBinding, MouseButton,
    MouseDownEvent, Rgba, ScrollHandle, SharedString, Timer, Window, WindowBounds, WindowOptions,
    deferred, div, prelude::*, px, rgba, size,
};
use mancer_protocol::{
    Client, Decision, JobList, JobRun, JobSave, JobStatus, LineRole, ModelList, OpenedThread,
    PermissionRequest, ReviewRow, ServerNotice, ServiceStatus, SessionId, ThreadRow,
    default_socket_path,
};
use mention::{Mention, active_mention, insert_mention, short_age};

fn main() {
    Application::new().run(|cx: &mut App| {
        cx.bind_keys([
            KeyBinding::new("enter", Submit, Some("Composer")),
            KeyBinding::new("shift-enter", InsertNewline, Some("Composer")),
            KeyBinding::new("backspace", Backspace, Some("Composer")),
            KeyBinding::new("left", MoveLeft, Some("Composer")),
            KeyBinding::new("right", MoveRight, Some("Composer")),
            KeyBinding::new("secondary-v", Paste, Some("Composer")),
            KeyBinding::new("shift-insert", Paste, Some("Composer")),
            KeyBinding::new("paste", Paste, Some("Composer")),
        ]);
        let (notes_tx, notes_rx) = mpsc::channel();
        let link = Link::start(socket_path(), notes_tx);
        let bounds = Bounds::centered(None, size(px(1100.), px(760.)), cx);
        let window = match cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |window, cx| {
                cx.new(|cx| {
                    let composer = cx.new(Composer::new);
                    let search = cx.new(Composer::search);
                    let job_fields = JobFields {
                        name: cx.new(|cx| Composer::line("name", cx)),
                        project: cx.new(|cx| Composer::line("project", cx)),
                        prompt: cx.new(|cx| Composer::line("prompt", cx)),
                        hour_scroll: ScrollHandle::new(),
                        minute_scroll: ScrollHandle::new(),
                    };
                    composer.read(cx).focus(window);
                    Desk::new(composer, search, job_fields, link)
                })
            },
        ) {
            Ok(window) => window,
            Err(error) => {
                eprintln!("mancer: {error}");
                return;
            }
        };
        let desk = match window.update(cx, |_, _, cx| cx.entity()) {
            Ok(desk) => desk,
            Err(error) => {
                eprintln!("mancer: {error}");
                return;
            }
        };
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let _ = window.update(cx, |desk, window, cx| {
            desk.composer.read(cx).focus(window);
            let composer = desk.composer.clone();
            let search = desk.search.clone();
            cx.subscribe(
                &composer,
                |desk, _, event: &ComposerEvent, cx| match event {
                    ComposerEvent::Submit(text) => desk.send_prompt(text.clone(), cx),
                    ComposerEvent::Edit { text, cursor } => desk.on_draft(text, *cursor, cx),
                },
            )
            .detach();
            cx.subscribe(&search, |desk, _, event: &ComposerEvent, cx| {
                if let ComposerEvent::Edit { text, .. } = event {
                    desk.filter = text.clone();
                    cx.notify();
                }
            })
            .detach();
        });
        cx.spawn(async move |cx| {
            let mut tick = 0u8;
            loop {
                Timer::after(Duration::from_millis(40)).await;
                let mut batch = Vec::new();
                while let Ok(note) = notes_rx.try_recv() {
                    batch.push(note);
                }
                tick = tick.wrapping_add(1);
                let pulse = tick.is_multiple_of(8);
                let tool_tick = tick.is_multiple_of(10);
                if batch.is_empty() && !pulse && !tool_tick {
                    continue;
                }
                let applied = cx.update(|cx| {
                    desk.update(cx, |desk, cx| {
                        let fresh = !batch.is_empty();
                        if fresh {
                            desk.apply(batch);
                        }
                        let settled = tool_tick && desk.tick_tools();
                        if pulse && desk.thinking() {
                            desk.pulse();
                            cx.notify();
                        } else if fresh || settled {
                            cx.notify();
                        }
                    });
                });
                if applied.is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.activate(true);
    });
}

fn socket_path() -> PathBuf {
    match std::env::var_os("MANCER_SOCKET") {
        Some(value) => PathBuf::from(value),
        None => default_socket_path(),
    }
}

const RAIL_MIN: f32 = 180.;
const RAIL_MAX: f32 = 480.;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Menu {
    Closed,
    Models,
    Thinking,
}

struct RailDrag;

struct DragGhost;

impl Render for DragGhost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

struct JobFields {
    name: Entity<Composer>,
    project: Entity<Composer>,
    prompt: Entity<Composer>,
    hour_scroll: ScrollHandle,
    minute_scroll: ScrollHandle,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum JobKind {
    Daily,
    Weekdays,
    Hourly,
    Every,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum JobMenu {
    Closed,
    Kind,
    Time,
    Every,
    Rate,
    CatchUp,
    Overlap,
}

#[derive(Clone)]
struct JobForm {
    previous: String,
    kind: JobKind,
    hour: u8,
    minute: u8,
    every: String,
    rate: String,
    catch_up: String,
    overlap: String,
    menu: JobMenu,
}

struct Desk {
    composer: Entity<Composer>,
    search: Entity<Composer>,
    job_fields: JobFields,
    job_form: Option<JobForm>,
    link: Link,
    scroll: ScrollHandle,
    status: SharedString,
    preview: String,
    thread_id: String,
    threads: Vec<ThreadRow>,
    filter: String,
    model: String,
    thinking: String,
    models: Vec<String>,
    levels: Vec<String>,
    menu: Menu,
    rail_width: f32,
    paths: Vec<String>,
    services: Vec<ServiceStatus>,
    service_id: Option<String>,
    service_logs: String,
    reviews: Vec<ReviewRow>,
    jobs: Vec<JobStatus>,
    runs: Vec<JobRun>,
    runs_open: bool,
    review_id: Option<String>,
    review_diff: String,
    review_error: String,
    trace_open: bool,
    path_query: Option<String>,
    mention: Option<Mention>,
    lines: Vec<Entry>,
    tools: ToolFace,
    tool_open: Option<usize>,
    open_tool: Option<String>,
    agent_open: Option<(usize, String)>,
    pending: Option<PermissionRequest>,
    held: String,
    deciding: bool,
    sending: bool,
    phase: u8,
}

struct ToolCard {
    id: String,
    title: String,
    input: String,
    output: String,
}

fn plain_tool(title: &str) -> Entry {
    Entry::Tool(ToolCard {
        id: String::new(),
        title: title.to_string(),
        input: String::new(),
        output: String::new(),
    })
}

enum Entry {
    User(String),
    Note(SharedString),
    Reply(String),
    Thinking(String),
    Tool(ToolCard),
}

impl Desk {
    fn new(
        composer: Entity<Composer>,
        search: Entity<Composer>,
        job_fields: JobFields,
        link: Link,
    ) -> Self {
        Self {
            composer,
            search,
            job_fields,
            job_form: None,
            link,
            scroll: ScrollHandle::new(),
            status: "Looking for the daemon.".into(),
            preview: "New thread".to_string(),
            thread_id: String::new(),
            threads: Vec::new(),
            filter: String::new(),
            model: String::new(),
            thinking: String::new(),
            models: Vec::new(),
            levels: Vec::new(),
            menu: Menu::Closed,
            rail_width: 240.,
            paths: Vec::new(),
            services: Vec::new(),
            service_id: None,
            service_logs: String::new(),
            reviews: Vec::new(),
            jobs: Vec::new(),
            runs: Vec::new(),
            runs_open: false,
            review_id: None,
            review_diff: String::new(),
            review_error: String::new(),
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
            deciding: false,
            sending: false,
            phase: 0,
        }
    }

    fn busy(&self) -> bool {
        self.sending || self.pending.is_some()
    }

    fn thinking(&self) -> bool {
        self.sending && self.pending.is_none()
    }

    fn pulse(&mut self) {
        self.phase = self.phase.wrapping_add(1) % 3;
    }

    fn send_prompt(&mut self, text: String, cx: &mut Context<Self>) {
        if self.sending || self.pending.is_some() {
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
        if self.preview == "New thread" {
            self.preview = clip_preview(&text);
            if let Some(row) = self.threads.iter_mut().find(|row| row.id == self.thread_id) {
                row.preview = self.preview.clone();
            }
        }
        self.trim_lines();
        self.sending = true;
        self.phase = 0;
        self.menu = Menu::Closed;
        self.link.prompt(text);
        cx.notify();
    }

    fn on_draft(&mut self, text: &str, cursor: usize, cx: &mut Context<Self>) {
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

    fn add_context(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.insert_mark("@", window, cx);
    }

    fn insert_slash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.insert_mark("/", window, cx);
    }

    fn insert_mark(&mut self, mark: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = Menu::Closed;
        let mark = mark.to_string();
        self.composer
            .update(cx, |composer, cx| composer.insert_mark(&mark, cx));
        self.composer.read(cx).focus(window);
    }

    fn send_draft(&mut self, cx: &mut Context<Self>) {
        self.composer
            .update(cx, |composer, cx| composer.submit_current(cx));
    }

    fn pick_path(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(mention) = self.mention.clone() else {
            return;
        };
        self.composer.update(cx, |composer, cx| {
            let (text, cursor) = composer_insert(composer, &mention, &path);
            composer.apply_text(text, cursor, cx);
        });
    }

    fn show_run(
        &mut self,
        thread: String,
        name: String,
        prompt: String,
        response: String,
        done: bool,
    ) {
        self.runs_open = false;
        if !thread.is_empty() {
            self.open_thread(Some(thread));
            return;
        }
        self.lines.clear();
        self.tools.clear();
        self.tool_open = None;
        self.held.clear();
        self.preview = name;
        self.thread_id.clear();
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

    fn open_thread(&mut self, id: Option<String>) {
        if self.busy() {
            return;
        }
        self.menu = Menu::Closed;
        self.link.open(id);
    }

    fn delete_thread(&mut self, id: String) {
        if self.busy() {
            return;
        }
        self.menu = Menu::Closed;
        self.link.delete(id);
    }

    fn toggle_menu(&mut self, menu: Menu) {
        self.menu = if self.menu == menu {
            Menu::Closed
        } else {
            menu
        };
        if self.menu == Menu::Models && self.models.is_empty() {
            self.link.models();
        }
    }

    fn choose_model(&mut self, model: String) {
        if self.busy() {
            return;
        }
        self.model = model.clone();
        self.menu = Menu::Closed;
        self.link.set_model(model);
    }

    fn choose_thinking(&mut self, level: String) {
        if self.busy() {
            return;
        }
        self.menu = Menu::Closed;
        self.link.set_thinking(level);
    }

    fn show_service(&mut self, id: String) {
        if self.service_id.as_deref() == Some(id.as_str()) {
            self.service_id = None;
            self.service_logs.clear();
            self.trace_open = false;
            return;
        }
        self.service_logs.clear();
        self.trace_open = false;
        self.service_id = Some(id.clone());
        self.link.service_logs(id);
    }

    fn stop_service(&mut self, id: String) {
        self.link.service_stop(id);
    }

    fn restart_service(&mut self, id: String) {
        self.link.service_restart(id);
    }

    fn show_review(&mut self, id: String) {
        if self.review_id.as_deref() == Some(id.as_str()) {
            self.review_id = None;
            self.review_diff.clear();
            self.review_error.clear();
            return;
        }
        self.review_id = Some(id.clone());
        self.review_diff.clear();
        self.review_error.clear();
        self.link.review_diff(id);
    }

    fn accept_review(&mut self, id: String) {
        self.link.review_accept(id);
    }

    fn toss_review(&mut self, id: String) {
        self.link.review_toss(id);
    }

    fn show_jobs(&mut self, list: JobList) {
        self.jobs = list.jobs;
        self.runs = list.runs;
    }

    fn open_runs(&mut self) {
        self.job_form = None;
        self.runs_open = true;
    }

    fn close_runs(&mut self) {
        self.runs_open = false;
    }

    fn run_job(&mut self, id: String) {
        self.link.run_job(id);
    }

    fn pause_job(&mut self, id: String) {
        self.link.pause_job(id);
    }

    fn resume_job(&mut self, id: String) {
        self.link.resume_job(id);
    }

    fn open_job_form(
        &mut self,
        job: Option<&JobStatus>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.runs_open = false;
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
        fill_field(&self.job_fields.name, previous.clone(), cx);
        fill_field(
            &self.job_fields.project,
            job.map(|job| job.project.clone()).unwrap_or_default(),
            cx,
        );
        fill_field(
            &self.job_fields.prompt,
            job.map(|job| job.prompt.clone()).unwrap_or_default(),
            cx,
        );
        self.job_form = Some(JobForm {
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
        self.job_fields.name.read(cx).focus(window);
    }

    fn close_job_form(&mut self) {
        self.job_form = None;
    }

    fn toggle_job_menu(&mut self, menu: JobMenu) {
        let opened = {
            let Some(form) = self.job_form.as_mut() else {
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
            self.job_fields.hour_scroll.scroll_to_item(hour);
            self.job_fields.minute_scroll.scroll_to_item(minute);
        }
    }

    fn pick_menu(&mut self, menu: JobMenu, value: String) {
        let Some(form) = self.job_form.as_mut() else {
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

    fn set_clock(&mut self, hour: bool, value: u8) {
        let Some(form) = self.job_form.as_mut() else {
            return;
        };
        if hour {
            form.hour = value.min(23);
        } else {
            form.minute = value.min(59);
        }
    }

    fn save_job(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.job_form.clone() else {
            return;
        };
        let draft = JobSave {
            name: self.job_fields.name.read(cx).text().trim().to_string(),
            when: when_text(&form),
            catch_up: form.catch_up,
            overlap: form.overlap,
            rate: form.rate,
            prompt: self.job_fields.prompt.read(cx).text().trim().to_string(),
            project: self.job_fields.project.read(cx).text().trim().to_string(),
            previous: form.previous,
        };
        self.link.save_job(draft);
    }

    fn remove_job(&mut self, id: String) {
        self.link.remove_job(id);
    }

    fn toggle_trace(&mut self) {
        self.trace_open = !self.trace_open;
    }

    fn choose(&mut self, decision: Decision) {
        let Some(request) = self.pending.clone() else {
            return;
        };
        if self.deciding {
            return;
        }
        self.deciding = true;
        self.link.decide(request.id, decision);
    }

    fn apply(&mut self, notes: Vec<Note>) {
        for note in notes {
            match note {
                Note::Status(text) => self.status = text.into(),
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
                Note::Opened(opened) => self.show_thread(opened),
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
                    if message == "this agent has no threads" {
                        self.status = message.into();
                    } else {
                        self.push_note(message);
                    }
                }
                Note::Deleted { id, opened } => self.deleted(id, opened),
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

    fn notice(&mut self, notice: ServerNotice) {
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
            ServerNotice::Memory { text, .. } | ServerNotice::Error { message: text } => {
                self.push_note(text);
            }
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

    fn load(&mut self, loaded: Loaded) {
        self.threads = loaded.threads;
        match loaded.opened {
            Ok(opened) => self.show_thread(opened),
            Err(message) => self.status = message.into(),
        }
        match loaded.models {
            Ok(list) => {
                self.model = list.current;
                self.thinking = list.thinking;
                self.models = list.models;
                self.levels = list.levels;
            }
            Err(message) => {
                if self.model.is_empty() {
                    self.status = message.into();
                }
            }
        }
    }

    fn deleted(&mut self, id: String, opened: Option<OpenedThread>) {
        self.threads.retain(|row| row.id != id);
        if let Some(opened) = opened {
            self.show_thread(opened);
            return;
        }
        if self.thread_id == id {
            self.thread_id.clear();
            self.preview = "New thread".to_string();
            self.lines.clear();
            self.held.clear();
        }
    }

    fn show_thread(&mut self, opened: OpenedThread) {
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
        if let Some(row) = self.threads.iter_mut().find(|row| row.id == self.thread_id) {
            row.preview = self.preview.clone();
            row.updated_at = updated_at;
        } else if !self.thread_id.is_empty() {
            self.threads.insert(
                0,
                ThreadRow {
                    id: self.thread_id.clone(),
                    preview: self.preview.clone(),
                    updated_at,
                },
            );
        }
    }

    fn decided(&mut self, _decision: Decision) {
        self.deciding = false;
        self.pending = None;
        if self.held.is_empty() {
            return;
        }
        let text = std::mem::take(&mut self.held);
        self.push_reply(&text);
    }

    fn push_note(&mut self, text: impl Into<SharedString>) {
        self.lines.push(Entry::Note(text.into()));
        self.trim_lines();
    }

    fn push_reply(&mut self, text: &str) {
        append_reply(&mut self.lines, self.sending, text);
        self.trim_lines();
    }

    fn push_tool(&mut self, id: String, title: String, input: String, output: String) {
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

    fn toggle_card(&mut self, id: String) {
        self.open_tool = if self.open_tool.as_deref() == Some(id.as_str()) {
            None
        } else {
            Some(id)
        };
    }

    fn toggle_tools(&mut self, start: usize) {
        self.tool_open = if self.tool_open == Some(start) {
            None
        } else {
            Some(start)
        };
    }

    fn toggle_agent(&mut self, start: usize, name: String) {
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

    fn tick_tools(&mut self) -> bool {
        self.tools.tick()
    }

    fn trim_lines(&mut self) {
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

fn append_reply(lines: &mut Vec<Entry>, sending: bool, text: &str) {
    if sending && let Some(Entry::Reply(current)) = lines.last_mut() {
        current.push_str(text);
        return;
    }
    lines.push(Entry::Reply(text.to_string()));
}

fn append_thinking(lines: &mut Vec<Entry>, sending: bool, text: &str) {
    if sending && let Some(Entry::Thinking(current)) = lines.last_mut() {
        current.push_str(text);
        return;
    }
    lines.push(Entry::Thinking(text.to_string()));
}

impl Render for Desk {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let waiting = self.thinking();
        let blocks = transcript_blocks(&self.lines);
        let show_wait = waiting
            && !matches!(
                self.lines.last(),
                Some(Entry::Reply(_) | Entry::Thinking(_) | Entry::Tool(_))
            );
        let mut rows = blocks.len();
        if show_wait {
            rows += 1;
        }
        if waiting && rows > 0 {
            self.scroll.scroll_to_item(rows - 1);
        }
        let needle = self.filter.to_lowercase();
        let listed: Vec<ThreadRow> = self
            .threads
            .iter()
            .filter(|row| needle.is_empty() || row.preview.to_lowercase().contains(&needle))
            .cloned()
            .collect();
        let active = self.thread_id.clone();
        let preview: SharedString = if self.preview.is_empty() {
            "New thread".into()
        } else {
            self.preview.clone().into()
        };
        let model_label: SharedString = if self.model.is_empty() {
            "model".into()
        } else {
            self.model.clone().into()
        };
        let thinking_level: SharedString = if self.thinking.is_empty() {
            "none".into()
        } else {
            self.thinking.clone().into()
        };
        let status_text: SharedString = if self.pending.is_some() {
            "Waiting for you.".into()
        } else {
            self.status.clone()
        };
        let mut main = style::pane()
            .relative()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .flex()
            .flex_col()
            .child(thread_tab(preview));
        let mut transcript = div()
            .id("transcript")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .px_4()
            .py_2()
            .flex()
            .flex_col()
            .gap_3();
        for block in blocks {
            transcript = match block {
                Block::Line(index) => match self.lines.get(index) {
                    Some(entry) => transcript.child(draw_entry(entry)),
                    None => transcript,
                },
                Block::Tools { start, items } => {
                    let agents = agent_rows(&items);
                    if agents.len() > 1 {
                        let open = self.agent_open.clone();
                        transcript.child(agent_board(cx, start, &agents, open.as_ref()))
                    } else {
                        let shown = self.tools.label_at(start, items.len());
                        let open = self.tool_open == Some(start);
                        transcript.child(tool_menu(cx, start, &items, shown, open))
                    }
                }
                Block::Card(index) => match self.lines.get(index) {
                    Some(Entry::Tool(card)) => {
                        let open = self.open_tool.as_deref() == Some(card.id.as_str());
                        transcript.child(tool_card(cx, card, open))
                    }
                    _ => transcript,
                },
            };
        }
        if show_wait {
            transcript = transcript.child(
                div()
                    .text_sm()
                    .text_color(style::muted())
                    .child(thinking_label(self.phase)),
            );
        }
        main = main.child(transcript);
        if let Some(request) = &self.pending {
            let label: SharedString = describe(request).into();
            main = main.child(
                div()
                    .flex()
                    .gap_2()
                    .px_4()
                    .py_2()
                    .bg(style::raised())
                    .items_center()
                    .child(div().flex_1().child(label))
                    .child(style::decision_button(
                        "allow",
                        "Allow",
                        true,
                        cx.listener(|desk, _, _, cx| {
                            desk.choose(Decision::Allow);
                            cx.notify();
                        }),
                    ))
                    .child(style::decision_button(
                        "deny",
                        "Deny",
                        false,
                        cx.listener(|desk, _, _, cx| {
                            desk.choose(Decision::Deny);
                            cx.notify();
                        }),
                    )),
            );
        }
        if self.mention.is_some() && !self.paths.is_empty() {
            let paths = self.paths.clone();
            main = main.child(div().px_4().py_1().flex().flex_col().children(
                paths.into_iter().map(|path| {
                    let label: SharedString = path.clone().into();
                    let row_id: SharedString = format!("path-{path}").into();
                    style::menu_row(
                        row_id,
                        label,
                        cx.listener(move |desk, _, _, cx| {
                            desk.pick_path(path.clone(), cx);
                        }),
                    )
                }),
            ));
        }
        let ready = !self.composer.read(cx).text().trim().is_empty();
        let focused = self.composer.read(cx).is_focused(window);
        main = main.child(input_panel(
            cx,
            self.composer.clone(),
            PanelState {
                model: model_label.clone(),
                thinking: thinking_level.clone(),
                menu: self.menu,
                ready,
                focused,
            },
        ));
        if self.menu != Menu::Closed {
            let names = match self.menu {
                Menu::Models => self.models.clone(),
                Menu::Thinking => shown_levels(&self.levels),
                Menu::Closed => Vec::new(),
            };
            main = main.child(flyout(cx, self.menu == Menu::Thinking, names));
        }
        let body = div()
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_row()
            .p(style::gutter())
            .child(rail(
                cx,
                &listed,
                &active,
                self.search.clone(),
                self.rail_width,
                RailSide {
                    services: ServiceView {
                        rows: &self.services,
                        open: self.service_id.as_deref(),
                        logs: &self.service_logs,
                        trace: self.trace_open,
                    },
                    reviews: ReviewView {
                        rows: &self.reviews,
                        open: self.review_id.as_deref(),
                        diff: &self.review_diff,
                        error: &self.review_error,
                    },
                    jobs: JobView { rows: &self.jobs },
                },
            ))
            .child(resize_handle())
            .child(main);
        let mut root = div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(style::window())
            .text_color(style::text())
            .on_drag_move(cx.listener(|desk, event: &DragMoveEvent<RailDrag>, _, cx| {
                desk.rail_width = rail_width_at(f32::from(event.event.position.x));
                cx.notify();
            }))
            .child(body)
            .child(status_bar(status_text, model_label, thinking_level));
        if let Some(form) = self.job_form.as_ref() {
            root = root.child(job_modal(cx, form, &self.job_fields));
        }
        if self.runs_open {
            root = root.child(runs_modal(cx, &self.runs));
        }
        root
    }
}

struct ServiceView<'a> {
    rows: &'a [ServiceStatus],
    open: Option<&'a str>,
    logs: &'a str,
    trace: bool,
}

struct JobView<'a> {
    rows: &'a [JobStatus],
}

struct RailSide<'a> {
    services: ServiceView<'a>,
    reviews: ReviewView<'a>,
    jobs: JobView<'a>,
}

fn rail(
    cx: &mut Context<Desk>,
    rows: &[ThreadRow],
    active: &str,
    search: Entity<Composer>,
    width: f32,
    side: RailSide<'_>,
) -> impl IntoElement {
    let RailSide {
        services,
        reviews,
        jobs,
    } = side;
    let mut list = div()
        .id("threads")
        .flex_1()
        .min_h(px(0.))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap_1()
        .px_2();
    list = list.child(style::text_button(
        "new-thread",
        "New thread",
        cx.listener(|desk, _, _, cx| {
            desk.open_thread(None);
            cx.notify();
        }),
    ));
    for row in rows {
        let id = row.id.clone();
        let delete_id = row.id.clone();
        let selected = row.id == active;
        let title: SharedString = row.preview.clone().into();
        let age: SharedString = short_age(&row.updated_at).into();
        list = list.child(style::thread_row(
            &row.id,
            title,
            age,
            selected,
            cx.listener(move |desk, _, _, cx| {
                desk.open_thread(Some(id.clone()));
                cx.notify();
            }),
            cx.listener(move |desk, _, _, cx| {
                desk.delete_thread(delete_id.clone());
                cx.notify();
            }),
        ));
    }
    style::pane()
        .w(px(width))
        .flex_shrink_0()
        .h_full()
        .flex()
        .flex_col()
        .gap_2()
        .py_3()
        .child(div().px_2().child(search))
        .child(list)
        .child(review_pane(cx, reviews))
        .child(job_pane(cx, jobs))
        .child(service_pane(cx, services))
}

struct ReviewView<'a> {
    rows: &'a [ReviewRow],
    open: Option<&'a str>,
    diff: &'a str,
    error: &'a str,
}

fn review_pane(cx: &mut Context<Desk>, reviews: ReviewView<'_>) -> impl IntoElement {
    let ReviewView {
        rows,
        open,
        diff,
        error,
    } = reviews;
    let mut pane = div()
        .id("reviews")
        .flex_shrink_0()
        .max_h(px(220.))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap_1()
        .px_2()
        .pt_2()
        .border_t_1()
        .border_color(style::border())
        .child(div().text_xs().text_color(style::muted()).child("Review"));
    if rows.is_empty() && error.is_empty() {
        return pane.child(
            div()
                .text_xs()
                .text_color(style::muted())
                .child("No reviews."),
        );
    }
    if rows.is_empty() && !error.is_empty() {
        return pane.child(
            div()
                .text_xs()
                .text_color(style::danger())
                .child(error.to_string()),
        );
    }
    for review in rows {
        let id = review.id.clone();
        let title: SharedString = review.branch.clone().into();
        let row_id: SharedString = format!("review-{id}").into();
        let mut item = div().w_full().flex().flex_col().gap_1().child(
            div()
                .id(row_id)
                .w_full()
                .min_w(px(0.))
                .py(px(1.))
                .rounded_md()
                .text_xs()
                .cursor_pointer()
                .hover(|row| row.bg(style::row_hover()))
                .child(div().truncate().child(title))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |desk, _, _, cx| {
                        desk.show_review(id.clone());
                        cx.notify();
                    }),
                ),
        );
        if open == Some(review.id.as_str()) {
            let accept_id = review.id.clone();
            let toss_id = review.id.clone();
            item = item.child(review_diff_body(&review.id, diff));
            if !error.is_empty() {
                item = item.child(
                    div()
                        .text_xs()
                        .text_color(style::danger())
                        .child(error.to_string()),
                );
            }
            item = item.child(
                div()
                    .flex()
                    .gap_2()
                    .child(style::text_line(
                        SharedString::from(format!("accept-{}", review.id)),
                        "Accept".into(),
                        cx.listener(move |desk, _, _, cx| {
                            desk.accept_review(accept_id.clone());
                            cx.notify();
                        }),
                    ))
                    .child(style::text_line(
                        SharedString::from(format!("toss-{}", review.id)),
                        "Toss".into(),
                        cx.listener(move |desk, _, _, cx| {
                            desk.toss_review(toss_id.clone());
                            cx.notify();
                        }),
                    )),
            );
        }
        pane = pane.child(item);
    }
    pane
}

fn review_diff_body(id: &str, text: &str) -> AnyElement {
    let mut body = div()
        .id(SharedString::from(format!("review-diff-{id}")))
        .max_h(px(160.))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .text_xs()
        .text_color(style::muted());
    if text.is_empty() {
        body = body.child(div().child("(empty)".to_string()));
    } else {
        for (index, line) in text.lines().enumerate() {
            let shown = if line.is_empty() {
                " ".to_string()
            } else {
                line.to_string()
            };
            body = body.child(
                div()
                    .id(SharedString::from(format!("review-line-{id}-{index}")))
                    .child(shown),
            );
        }
    }
    body.into_any_element()
}

fn job_pane(cx: &mut Context<Desk>, jobs: JobView<'_>) -> impl IntoElement {
    let JobView { rows } = jobs;
    let mut pane = div()
        .id("jobs")
        .flex_shrink_0()
        .max_h(px(220.))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap_1()
        .px_2()
        .pt_2()
        .border_t_1()
        .border_color(style::border())
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .child(div().text_xs().text_color(style::muted()).child("Jobs"))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .id("job-runs")
                                .text_xs()
                                .text_color(style::muted())
                                .cursor_pointer()
                                .hover(|mark| mark.text_color(style::text()))
                                .child("Runs")
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|desk, _, _, cx| {
                                        desk.open_runs();
                                        cx.notify();
                                    }),
                                ),
                        )
                        .child(
                            div()
                                .id("job-new")
                                .flex_none()
                                .w(px(16.))
                                .h(px(16.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_md()
                                .text_xs()
                                .text_color(style::muted())
                                .cursor_pointer()
                                .hover(|mark| mark.bg(style::row_hover()).text_color(style::text()))
                                .active(|mark| {
                                    mark.bg(style::row_pressed()).text_color(style::text())
                                })
                                .child("+")
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|desk, _, window, cx| {
                                        desk.open_job_form(None, window, cx);
                                        cx.notify();
                                    }),
                                ),
                        ),
                ),
        );
    if rows.is_empty() {
        return pane.child(div().text_xs().text_color(style::muted()).child("No jobs."));
    }
    for job in rows {
        let id = job.id.clone();
        let run_id = id.clone();
        let pause_id = id.clone();
        let session = job.session.clone();
        let title: SharedString = job.name.clone().into();
        let when: SharedString = format!("{} · {}", job.when, job.next).into();
        let mut item = div().w_full().flex().flex_col().child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .min_w(px(0.))
                .py(px(1.))
                .text_xs()
                .child(div().flex_1().min_w(px(0.)).truncate().child(title))
                .child(div().flex_none().text_color(style::muted()).child(when)),
        );
        if job.owner == "agent" {
            let label: SharedString = if job.created_by.is_empty() {
                "agent".into()
            } else {
                job.created_by.clone().into()
            };
            item = item.child(
                div()
                    .id(SharedString::from(format!("job-badge-{id}")))
                    .text_xs()
                    .text_color(style::danger())
                    .cursor_pointer()
                    .child(label)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |desk, _, _, cx| {
                            if !session.is_empty() {
                                desk.open_thread(Some(session.clone()));
                            }
                            cx.notify();
                        }),
                    ),
            );
        }
        if !job.last_result.is_empty() {
            let result: SharedString = job.last_result.clone().into();
            item = item.child(div().text_xs().text_color(style::muted()).child(result));
        }
        let pause_label: SharedString = if job.paused {
            "Resume".into()
        } else {
            "Pause".into()
        };
        let paused = job.paused;
        let managed = job.managed && job.kind == "schedule";
        let edit_job = job.clone();
        let remove_id = id.clone();
        let mut actions = div()
            .flex()
            .gap_2()
            .child(style::text_line(
                SharedString::from(format!("job-run-{id}")),
                "Run".into(),
                cx.listener(move |desk, _, _, cx| {
                    desk.run_job(run_id.clone());
                    cx.notify();
                }),
            ))
            .child(style::text_line(
                SharedString::from(format!("job-pause-{id}")),
                pause_label,
                cx.listener(move |desk, _, _, cx| {
                    if paused {
                        desk.resume_job(pause_id.clone());
                    } else {
                        desk.pause_job(pause_id.clone());
                    }
                    cx.notify();
                }),
            ));
        if managed {
            actions = actions
                .child(style::text_line(
                    SharedString::from(format!("job-edit-{id}")),
                    "Edit".into(),
                    cx.listener(move |desk, _, window, cx| {
                        desk.open_job_form(Some(&edit_job), window, cx);
                        cx.notify();
                    }),
                ))
                .child(style::text_line(
                    SharedString::from(format!("job-remove-{id}")),
                    "Remove".into(),
                    cx.listener(move |desk, _, _, cx| {
                        desk.remove_job(remove_id.clone());
                        cx.notify();
                    }),
                ));
        }
        item = item.child(actions);
        pane = pane.child(item);
    }
    pane
}

fn runs_modal(cx: &mut Context<Desk>, runs: &[JobRun]) -> impl IntoElement {
    let mut list = div().flex().flex_col().gap_3();
    if runs.is_empty() {
        list = list.child(div().text_xs().text_color(style::muted()).child("No runs."));
    }
    for (index, run) in runs.iter().enumerate() {
        let name: SharedString = run.name.clone().into();
        let at: SharedString = run.at.clone().into();
        let thread = run.thread.clone();
        let prompt = run.message.clone();
        let response = run.response.clone();
        let done = run.done;
        let title = run.name.clone();
        list = list.child(
            div()
                .id(SharedString::from(format!("run-open-{index}")))
                .flex()
                .flex_col()
                .gap_1()
                .cursor_pointer()
                .rounded_md()
                .p_2()
                .hover(|row| row.bg(style::row_hover()))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |desk, _, _, cx| {
                        desk.show_run(
                            thread.clone(),
                            title.clone(),
                            prompt.clone(),
                            response.clone(),
                            done,
                        );
                        cx.stop_propagation();
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_xs()
                        .child(name)
                        .child(div().text_color(style::muted()).child(at)),
                )
                .child(job_label("Prompt"))
                .child(run_message(index, "prompt", &run.message))
                .child(run_reply(index, run)),
        );
    }
    div()
        .id("job-runs-modal")
        .occlude()
        .absolute()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgba(0x000000b0))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|desk, _, _, cx| {
                desk.close_runs();
                cx.notify();
            }),
        )
        .child(
            div()
                .id("job-runs-card")
                .occlude()
                .w(px(480.))
                .max_h(px(640.))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_3()
                .p_4()
                .rounded_md()
                .border_1()
                .border_color(style::border())
                .bg(style::canvas())
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                .child(div().text_sm().child("Runs"))
                .child(list),
        )
}

fn run_reply(index: usize, run: &JobRun) -> impl IntoElement {
    if !run.done {
        return div()
            .text_xs()
            .text_color(style::muted())
            .child("Running.")
            .into_any_element();
    }
    let text = if run.response.is_empty() {
        "No response."
    } else {
        run.response.as_str()
    };
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(job_label("Response"))
        .child(run_message(index, "reply", text))
        .into_any_element()
}

fn run_message(index: usize, kind: &'static str, text: &str) -> impl IntoElement {
    let lines: Vec<&str> = if text.is_empty() {
        vec!["ok"]
    } else {
        text.lines().collect()
    };
    let mut body = div()
        .w_full()
        .px_2()
        .py_2()
        .rounded_md()
        .border_1()
        .border_color(style::border())
        .bg(style::raised())
        .text_xs()
        .text_color(style::text())
        .flex()
        .flex_col();
    for (line_index, line) in lines.into_iter().enumerate() {
        let shown = if line.is_empty() {
            " ".to_string()
        } else {
            line.to_string()
        };
        body = body.child(
            div()
                .id(SharedString::from(format!(
                    "run-{kind}-{index}-{line_index}"
                )))
                .child(shown),
        );
    }
    body
}

fn job_modal(cx: &mut Context<Desk>, form: &JobForm, fields: &JobFields) -> impl IntoElement {
    let title: SharedString = if form.previous.is_empty() {
        "New job".into()
    } else {
        "Edit job".into()
    };
    div()
        .id("job-modal")
        .occlude()
        .absolute()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgba(0x000000b0))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|desk, _, _, cx| {
                desk.close_job_form();
                cx.notify();
            }),
        )
        .child(
            div()
                .id("job-modal-card")
                .occlude()
                .w(px(480.))
                .max_h(px(640.))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_3()
                .p_4()
                .rounded_md()
                .border_1()
                .border_color(style::border())
                .bg(style::canvas())
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(div().text_sm().child(title))
                .child(job_form(cx, form, fields)),
        )
}

fn job_form(cx: &mut Context<Desk>, form: &JobForm, fields: &JobFields) -> impl IntoElement {
    let mut body = div()
        .flex()
        .flex_col()
        .gap_2()
        .child(job_label("Name"))
        .child(fields.name.clone())
        .child(job_label("When"))
        .child(job_select(
            cx,
            "job-kind",
            JobMenu::Kind,
            form.menu == JobMenu::Kind,
            kind_label(form.kind).to_string(),
            kind_choices(),
        ));
    body = match form.kind {
        JobKind::Daily | JobKind::Weekdays => body
            .child(job_label("Time"))
            .child(time_picker(cx, form, fields)),
        JobKind::Every => body.child(job_label("Interval")).child(job_select(
            cx,
            "job-every",
            JobMenu::Every,
            form.menu == JobMenu::Every,
            choice_label(&every_choices(), &form.every),
            with_current(every_choices(), &form.every),
        )),
        JobKind::Hourly => body.child(
            div()
                .text_xs()
                .text_color(style::muted())
                .child("Runs each hour."),
        ),
    };
    body.child(job_label("Rate"))
        .child(job_select(
            cx,
            "job-rate",
            JobMenu::Rate,
            form.menu == JobMenu::Rate,
            choice_label(&rate_choices(), &form.rate),
            with_current(rate_choices(), &form.rate),
        ))
        .child(
            div()
                .flex()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(job_label("Catch-up"))
                        .child(job_select(
                            cx,
                            "job-catch-up",
                            JobMenu::CatchUp,
                            form.menu == JobMenu::CatchUp,
                            choice_label(&catch_choices(), &form.catch_up),
                            catch_choices(),
                        )),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(job_label("Overlap"))
                        .child(job_select(
                            cx,
                            "job-overlap",
                            JobMenu::Overlap,
                            form.menu == JobMenu::Overlap,
                            choice_label(&overlap_choices(), &form.overlap),
                            overlap_choices(),
                        )),
                ),
        )
        .child(job_label("Project"))
        .child(fields.project.clone())
        .child(job_label("Prompt"))
        .child(fields.prompt.clone())
        .child(
            div()
                .flex()
                .gap_2()
                .child(style::menu_row(
                    "job-save".into(),
                    "Save".into(),
                    cx.listener(|desk, _, _, cx| {
                        desk.save_job(cx);
                        cx.notify();
                    }),
                ))
                .child(style::menu_row(
                    "job-close".into(),
                    "Close".into(),
                    cx.listener(|desk, _, _, cx| {
                        desk.close_job_form();
                        cx.notify();
                    }),
                )),
        )
}

fn job_select(
    cx: &mut Context<Desk>,
    id: &'static str,
    menu: JobMenu,
    open: bool,
    shown: String,
    choices: Vec<(String, String)>,
) -> impl IntoElement {
    let shown: SharedString = shown.into();
    let mut field = div().relative().child(select_face(
        id,
        shown,
        open,
        cx.listener(move |desk, _, _, cx| {
            desk.toggle_job_menu(menu);
            cx.notify();
        }),
    ));
    if open {
        let mut list = div()
            .id(SharedString::from(format!("{id}-list")))
            .max_h(px(160.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .p_1()
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation());
        for (value, label) in choices {
            let picked = value.clone();
            list = list.child(div().flex_shrink_0().child(style::menu_row(
                SharedString::from(format!("{id}-{value}")),
                label.into(),
                cx.listener(move |desk, _, _, cx| {
                    desk.pick_menu(menu, picked.clone());
                    cx.notify();
                }),
            )));
        }
        field = field.child(float_under(list));
    }
    field
}

fn time_picker(cx: &mut Context<Desk>, form: &JobForm, fields: &JobFields) -> impl IntoElement {
    let shown: SharedString = format!("{:02}:{:02}", form.hour, form.minute).into();
    let open = form.menu == JobMenu::Time;
    let mut field = div().relative().child(select_face(
        "job-time",
        shown,
        open,
        cx.listener(|desk, _, _, cx| {
            desk.toggle_job_menu(JobMenu::Time);
            cx.notify();
        }),
    ));
    if open {
        field = field.child(float_under(
            div()
                .flex()
                .child(clock_column(
                    cx,
                    "job-hour",
                    "Hour",
                    form.hour,
                    24,
                    true,
                    &fields.hour_scroll,
                ))
                .child(clock_column(
                    cx,
                    "job-minute",
                    "Minute",
                    form.minute,
                    60,
                    false,
                    &fields.minute_scroll,
                )),
        ));
    }
    field
}

fn float_under(child: impl IntoElement) -> impl IntoElement {
    deferred(
        div()
            .occlude()
            .absolute()
            .top(px(35.))
            .left(px(0.))
            .right(px(0.))
            .overflow_hidden()
            .rounded_b_md()
            .border_1()
            .border_t_0()
            .border_color(style::border())
            .bg(style::canvas())
            .child(child),
    )
}

fn clock_column(
    cx: &mut Context<Desk>,
    id: &'static str,
    title: &'static str,
    selected: u8,
    count: u8,
    hour: bool,
    scroll: &ScrollHandle,
) -> impl IntoElement {
    let mut list = div()
        .id(id)
        .h(px(140.))
        .min_h(px(140.))
        .max_h(px(140.))
        .flex_shrink_0()
        .overflow_y_scroll()
        .track_scroll(scroll)
        .flex()
        .flex_col()
        .p_1()
        .on_scroll_wheel(|_, _, cx| cx.stop_propagation());
    for value in 0..count {
        let label: SharedString = format!("{value:02}").into();
        let row_id: SharedString = format!("{id}-{value}").into();
        let mut row = div()
            .id(row_id)
            .flex_shrink_0()
            .px_2()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .child(label)
            .hover(|row| row.bg(style::row_hover()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |desk, _, _, cx| {
                    desk.set_clock(hour, value);
                    cx.notify();
                }),
            );
        if value == selected {
            row = row.bg(style::selected());
        }
        list = list.child(row);
    }
    let mut column = div()
        .flex_1()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .child(
            div()
                .px_2()
                .py_1()
                .text_xs()
                .text_color(style::muted())
                .child(title),
        )
        .child(list);
    if !hour {
        column = column.border_l_1().border_color(style::border());
    }
    column
}

fn select_face(
    id: &'static str,
    label: SharedString,
    open: bool,
    on_click: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let mut face = div()
        .id(id)
        .w_full()
        .h(px(36.))
        .px_3()
        .flex()
        .items_center()
        .justify_between()
        .border_1()
        .border_color(style::border())
        .bg(style::raised())
        .cursor_pointer()
        .hover(|style| style.border_color(style::border_hover()))
        .child(label)
        .child(div().text_xs().text_color(style::muted()).child("▾"))
        .on_mouse_down(MouseButton::Left, on_click);
    if open {
        face = face.rounded_t_md().rounded_b_none().border_b_0();
    } else {
        face = face.rounded_md();
    }
    face
}

fn job_label(text: &'static str) -> impl IntoElement {
    div().text_xs().text_color(style::muted()).child(text)
}

struct ClockPick {
    kind: JobKind,
    hour: u8,
    minute: u8,
    every: String,
}

fn clock_from(when: &str) -> ClockPick {
    let when = when.trim();
    if let Some(clock) = when.strip_prefix("daily ") {
        let (hour, minute) = split_clock(clock);
        return ClockPick {
            kind: JobKind::Daily,
            hour,
            minute,
            every: "900s".to_string(),
        };
    }
    if let Some(clock) = when.strip_prefix("weekdays ") {
        let (hour, minute) = split_clock(clock);
        return ClockPick {
            kind: JobKind::Weekdays,
            hour,
            minute,
            every: "900s".to_string(),
        };
    }
    if when == "hourly" {
        return ClockPick {
            kind: JobKind::Hourly,
            hour: 8,
            minute: 0,
            every: "900s".to_string(),
        };
    }
    if let Some(rest) = when.strip_prefix("every ") {
        return ClockPick {
            kind: JobKind::Every,
            hour: 8,
            minute: 0,
            every: rest.to_string(),
        };
    }
    ClockPick {
        kind: JobKind::Daily,
        hour: 8,
        minute: 0,
        every: "900s".to_string(),
    }
}

fn split_clock(text: &str) -> (u8, u8) {
    let Some((hour, minute)) = text.split_once(':') else {
        return (8, 0);
    };
    let hour = hour.parse::<u8>().unwrap_or(8).min(23);
    let minute = minute.parse::<u8>().unwrap_or(0).min(59);
    (hour, minute)
}

fn when_text(form: &JobForm) -> String {
    match form.kind {
        JobKind::Daily => format!("daily {:02}:{:02}", form.hour, form.minute),
        JobKind::Weekdays => format!("weekdays {:02}:{:02}", form.hour, form.minute),
        JobKind::Hourly => "hourly".to_string(),
        JobKind::Every => format!("every {}", form.every),
    }
}

fn kind_label(kind: JobKind) -> &'static str {
    match kind {
        JobKind::Daily => "Daily",
        JobKind::Weekdays => "Weekdays",
        JobKind::Hourly => "Hourly",
        JobKind::Every => "Every",
    }
}

fn kind_from(value: &str) -> JobKind {
    match value {
        "weekdays" => JobKind::Weekdays,
        "hourly" => JobKind::Hourly,
        "every" => JobKind::Every,
        _ => JobKind::Daily,
    }
}

fn kind_choices() -> Vec<(String, String)> {
    vec![
        ("daily".to_string(), "Daily".to_string()),
        ("weekdays".to_string(), "Weekdays".to_string()),
        ("hourly".to_string(), "Hourly".to_string()),
        ("every".to_string(), "Every".to_string()),
    ]
}

fn every_choices() -> Vec<(String, String)> {
    vec![
        ("60s".to_string(), "1 minute".to_string()),
        ("300s".to_string(), "5 minutes".to_string()),
        ("900s".to_string(), "15 minutes".to_string()),
        ("1800s".to_string(), "30 minutes".to_string()),
        ("3600s".to_string(), "1 hour".to_string()),
        ("7200s".to_string(), "2 hours".to_string()),
        ("21600s".to_string(), "6 hours".to_string()),
        ("43200s".to_string(), "12 hours".to_string()),
        ("86400s".to_string(), "24 hours".to_string()),
    ]
}

fn rate_choices() -> Vec<(String, String)> {
    vec![
        ("15s".to_string(), "15 seconds".to_string()),
        ("30s".to_string(), "30 seconds".to_string()),
        ("1m".to_string(), "1 minute".to_string()),
        ("5m".to_string(), "5 minutes".to_string()),
        ("15m".to_string(), "15 minutes".to_string()),
        ("1h".to_string(), "1 hour".to_string()),
    ]
}

fn catch_choices() -> Vec<(String, String)> {
    vec![
        ("skip".to_string(), "Skip".to_string()),
        ("once".to_string(), "Once".to_string()),
        ("all".to_string(), "All".to_string()),
    ]
}

fn overlap_choices() -> Vec<(String, String)> {
    vec![
        ("skip".to_string(), "Skip".to_string()),
        ("queue".to_string(), "Queue".to_string()),
        ("parallel".to_string(), "Parallel".to_string()),
    ]
}

fn with_current(mut choices: Vec<(String, String)>, current: &str) -> Vec<(String, String)> {
    if !current.is_empty() && !choices.iter().any(|(value, _)| value == current) {
        choices.insert(0, (current.to_string(), current.to_string()));
    }
    choices
}

fn choice_label(choices: &[(String, String)], current: &str) -> String {
    choices
        .iter()
        .find(|(value, _)| value == current)
        .map(|(_, label)| label.clone())
        .unwrap_or_else(|| current.to_string())
}

fn fill_field(field: &Entity<Composer>, text: String, cx: &mut Context<Desk>) {
    field.update(cx, |composer, cx| {
        let cursor = text.len();
        composer.apply_text(text, cursor, cx);
    });
}

fn service_pane(cx: &mut Context<Desk>, services: ServiceView<'_>) -> impl IntoElement {
    let ServiceView {
        rows,
        open,
        logs,
        trace,
    } = services;
    let mut pane = div()
        .id("services")
        .flex_shrink_0()
        .max_h(px(340.))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap_1()
        .px_2()
        .pt_2()
        .border_t_1()
        .border_color(style::border())
        .child(div().text_xs().text_color(style::muted()).child("Services"));
    if rows.is_empty() {
        return pane.child(
            div()
                .text_xs()
                .text_color(style::muted())
                .child("No services."),
        );
    }
    for service in rows {
        let id = service.id.clone();
        let name: SharedString = service.name.clone().into();
        let row_id: SharedString = format!("svc-{id}").into();
        let mut item = div().w_full().flex().flex_col().gap_1().child(
            div()
                .id(row_id)
                .flex()
                .items_center()
                .gap_2()
                .min_w(px(0.))
                .py(px(1.))
                .rounded_md()
                .text_xs()
                .cursor_pointer()
                .hover(|row| row.bg(style::row_hover()))
                .child(div().flex_1().min_w(px(0.)).truncate().child(name))
                .child(status_icon(&service.state))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |desk, _, _, cx| {
                        desk.show_service(id.clone());
                        cx.notify();
                    }),
                ),
        );
        if open == Some(service.id.as_str()) {
            let stop_id = service.id.clone();
            let restart_id = service.id.clone();
            item = item.child(fault_row(cx, &service.id, logs, trace));
            item = item.child(
                div()
                    .flex()
                    .gap_2()
                    .child(style::text_line(
                        SharedString::from(format!("stop-{}", service.id)),
                        "Stop".into(),
                        cx.listener(move |desk, _, _, cx| {
                            desk.stop_service(stop_id.clone());
                            cx.notify();
                        }),
                    ))
                    .child(style::text_line(
                        SharedString::from(format!("restart-{}", service.id)),
                        "Restart".into(),
                        cx.listener(move |desk, _, _, cx| {
                            desk.restart_service(restart_id.clone());
                            cx.notify();
                        }),
                    )),
            );
        }
        pane = pane.child(item);
    }
    pane
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StatusKind {
    Running,
    Starting,
    Stopped,
    Unhealthy,
    BackingOff,
    Failed,
    Unknown,
}

fn status_kind(state: &str) -> StatusKind {
    match state {
        "running" => StatusKind::Running,
        "starting" => StatusKind::Starting,
        "stopped" => StatusKind::Stopped,
        "unhealthy" => StatusKind::Unhealthy,
        "backing_off" => StatusKind::BackingOff,
        "failed" => StatusKind::Failed,
        _ => StatusKind::Unknown,
    }
}

fn status_icon(state: &str) -> AnyElement {
    let mark = match status_kind(state) {
        StatusKind::Running => disc(style::allow(), true),
        StatusKind::Starting => disc(style::focus_border(), false),
        StatusKind::Stopped => square(style::muted()),
        StatusKind::Unhealthy => disc(style::danger(), false),
        StatusKind::BackingOff => wait_marks(),
        StatusKind::Failed => div()
            .text_xs()
            .text_color(style::danger())
            .child("×")
            .into_any_element(),
        StatusKind::Unknown => disc(style::muted(), false),
    };
    div()
        .w(px(12.))
        .h(px(12.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .child(mark)
        .into_any_element()
}

fn disc(color: Rgba, filled: bool) -> AnyElement {
    let mut mark = div().w(px(6.)).h(px(6.)).rounded_full();
    if filled {
        mark = mark.bg(color);
    } else {
        mark = mark.border_1().border_color(color);
    }
    mark.into_any_element()
}

fn square(color: Rgba) -> AnyElement {
    div().w(px(6.)).h(px(6.)).bg(color).into_any_element()
}

fn wait_marks() -> AnyElement {
    let dot = || div().w(px(2.)).h(px(2.)).rounded_full().bg(style::danger());
    div()
        .w(px(8.))
        .flex()
        .items_center()
        .justify_between()
        .child(dot())
        .child(dot())
        .child(dot())
        .into_any_element()
}

struct Fault {
    summary: String,
    body: String,
    exception: bool,
}

fn fault_from(log: &str) -> Fault {
    let lines: Vec<&str> = log.lines().filter(|line| !line.trim().is_empty()).collect();
    if lines.is_empty() {
        return Fault {
            summary: "No log lines.".to_string(),
            body: String::new(),
            exception: false,
        };
    }
    let Some(index) = lines.iter().rposition(|line| is_exception_line(line)) else {
        return Fault {
            summary: lines
                .last()
                .map(|line| line.trim().to_string())
                .unwrap_or_default(),
            body: if lines.len() > 1 {
                lines.join("\n")
            } else {
                String::new()
            },
            exception: false,
        };
    };
    let start = trace_start(&lines, index);
    Fault {
        summary: lines[index].trim().to_string(),
        body: lines[start..=index].join("\n"),
        exception: true,
    }
}

fn is_exception_line(line: &str) -> bool {
    if line.starts_with(' ') || line.starts_with('\t') {
        return false;
    }
    let Some((name, message)) = line.split_once(':') else {
        return false;
    };
    if !message.is_empty() && !message.starts_with(' ') {
        return false;
    }
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '.')
}

fn trace_start(lines: &[&str], exception: usize) -> usize {
    let mut start = exception;
    for index in (0..exception).rev() {
        let line = lines[index].trim_start();
        if line.starts_with("exit ") {
            return index + 1;
        }
        start = index;
        if line.starts_with("Traceback") {
            return index;
        }
    }
    start
}

fn fault_row(cx: &mut Context<Desk>, id: &str, logs: &str, open: bool) -> AnyElement {
    let fault = fault_from(logs);
    let stack: Vec<&str> = fault
        .body
        .lines()
        .filter(|line| line.trim() != fault.summary)
        .collect();
    let mut column = div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .text_xs()
                .text_color(if fault.exception {
                    style::danger()
                } else {
                    style::muted()
                })
                .child(fault.summary.clone()),
        );
    if !stack.is_empty() {
        let mark = if open { "▾" } else { "▸" };
        column = column.child(
            div()
                .id(SharedString::from(format!("fault-{id}")))
                .py(px(1.))
                .rounded_md()
                .text_xs()
                .text_color(style::muted())
                .cursor_pointer()
                .hover(|row| row.bg(style::row_hover()).text_color(style::text()))
                .child(format!("{mark}  Trace"))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|desk, _, _, cx| {
                        desk.toggle_trace();
                        cx.notify();
                    }),
                ),
        );
    }
    if open && !stack.is_empty() {
        let mut list = div()
            .id(SharedString::from(format!("trace-{id}")))
            .max_h(px(140.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .text_xs()
            .text_color(style::muted());
        for line in stack {
            list = list.child(div().child(line.to_string()));
        }
        column = column.child(list);
    }
    column.into_any_element()
}

fn resize_handle() -> impl IntoElement {
    style::resize_bar().on_drag(RailDrag, |_: &RailDrag, _, _, cx| cx.new(|_| DragGhost))
}

fn thread_tab(title: SharedString) -> impl IntoElement {
    div()
        .h(px(36.))
        .flex_shrink_0()
        .flex()
        .items_end()
        .px_3()
        .bg(style::canvas())
        .border_b_1()
        .border_color(style::border())
        .child(
            div()
                .mb(px(-1.))
                .max_w(px(480.))
                .px_3()
                .pt_2()
                .pb_2()
                .border_b_2()
                .border_color(style::focus_border())
                .text_sm()
                .text_color(style::text())
                .child(div().truncate().child(title)),
        )
}

fn status_bar(
    status: SharedString,
    model: SharedString,
    thinking: SharedString,
) -> impl IntoElement {
    div()
        .h(px(28.))
        .w_full()
        .flex_shrink_0()
        .px_3()
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .bg(style::window())
        .border_t_1()
        .border_color(style::border())
        .text_xs()
        .text_color(style::muted())
        .child(div().min_w(px(0.)).flex_1().truncate().child(status))
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap_3()
                .child(model)
                .child(thinking),
        )
}

struct PanelState {
    model: SharedString,
    thinking: SharedString,
    menu: Menu,
    ready: bool,
    focused: bool,
}

fn input_panel(
    cx: &mut Context<Desk>,
    composer: Entity<Composer>,
    state: PanelState,
) -> impl IntoElement {
    let PanelState {
        model,
        thinking,
        menu,
        ready,
        focused,
    } = state;
    let border = if focused {
        style::focus_border()
    } else {
        style::border()
    };
    let mut panel = div()
        .relative()
        .mx_4()
        .mb_3()
        .rounded_md()
        .border_1()
        .border_color(border)
        .bg(style::raised())
        .flex()
        .flex_col()
        .child(composer)
        .child(
            div()
                .px_2()
                .pb_2()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(style::icon_button(
                            "add-context",
                            "+",
                            false,
                            cx.listener(|desk, _, window, cx| {
                                desk.add_context(window, cx);
                            }),
                        ))
                        .child(style::icon_button(
                            "insert-slash",
                            "○",
                            false,
                            cx.listener(|desk, _, window, cx| {
                                desk.insert_slash(window, cx);
                            }),
                        )),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(style::tool_chip(
                            "model-chip",
                            model.clone(),
                            menu == Menu::Models,
                            cx.listener(|desk, _, _, cx| {
                                desk.toggle_menu(Menu::Models);
                                cx.notify();
                            }),
                        ))
                        .child(style::tool_chip(
                            "thinking-chip",
                            thinking.clone(),
                            menu == Menu::Thinking,
                            cx.listener(|desk, _, _, cx| {
                                desk.toggle_menu(Menu::Thinking);
                                cx.notify();
                            }),
                        ))
                        .child(style::icon_button(
                            "send-prompt",
                            "▶",
                            ready,
                            cx.listener(|desk, _, _, cx| {
                                desk.send_draft(cx);
                            }),
                        )),
                ),
        );
    if !focused {
        panel = panel.hover(|refine| refine.border_color(style::border_hover()));
    }
    panel
}

fn flyout(cx: &mut Context<Desk>, thinking: bool, names: Vec<String>) -> impl IntoElement {
    let mut menu = div()
        .id("flyout")
        .occlude()
        .absolute()
        .bottom(px(132.))
        .right(px(24.))
        .w(px(360.))
        .max_h(px(240.))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap_1()
        .p_2()
        .rounded_md()
        .border_1()
        .border_color(style::border())
        .bg(style::raised());
    for name in names {
        let picked = name.clone();
        let label: SharedString = name.clone().into();
        let row_id: SharedString =
            format!("{}-{name}", if thinking { "level" } else { "model" }).into();
        menu = menu.child(style::menu_row(
            row_id,
            label,
            cx.listener(move |desk, _, _, cx| {
                if thinking {
                    desk.choose_thinking(picked.clone());
                } else {
                    desk.choose_model(picked.clone());
                }
                cx.notify();
            }),
        ));
    }
    menu
}

fn shown_levels(levels: &[String]) -> Vec<String> {
    if !levels.is_empty() {
        return levels.to_vec();
    }
    ["none", "minimal", "low", "medium", "high", "xhigh", "max"]
        .into_iter()
        .map(str::to_string)
        .collect()
}

fn rail_width_at(x: f32) -> f32 {
    let gutter = f32::from(style::gutter());
    let handle_half = gutter / 2.;
    (x - gutter - handle_half).clamp(RAIL_MIN, RAIL_MAX)
}

const TOOL_DELAY: u8 = 2;

struct ToolFace {
    shown: HashMap<usize, usize>,
    wait: Option<(usize, usize, u8)>,
}

impl ToolFace {
    fn new() -> Self {
        Self {
            shown: HashMap::new(),
            wait: None,
        }
    }

    fn clear(&mut self) {
        self.shown.clear();
        self.wait = None;
    }

    fn note(&mut self, group: usize, latest: usize) {
        if let std::collections::hash_map::Entry::Vacant(slot) = self.shown.entry(group) {
            slot.insert(latest);
            return;
        }
        let ticks = self.wait.map(|(_, _, left)| left).unwrap_or(TOOL_DELAY);
        self.wait = Some((group, latest, ticks));
    }

    fn settle(&mut self) {
        if let Some((group, target, _)) = self.wait.take() {
            self.shown.insert(group, target);
        }
    }

    fn tick(&mut self) -> bool {
        let Some((group, target, ticks)) = self.wait else {
            return false;
        };
        if ticks <= 1 {
            self.shown.insert(group, target);
            self.wait = None;
            return true;
        }
        self.wait = Some((group, target, ticks - 1));
        false
    }

    fn label_at(&self, start: usize, len: usize) -> usize {
        if len == 0 {
            return 0;
        }
        let latest = start + len - 1;
        let index = self.shown.get(&start).copied().unwrap_or(latest);
        index.saturating_sub(start).min(len - 1)
    }
}

enum Block {
    Line(usize),
    Tools { start: usize, items: Vec<String> },
    Card(usize),
}

fn tool_group_start(lines: &[Entry]) -> usize {
    let mut index = lines.len();
    while index > 0 && matches!(&lines[index - 1], Entry::Tool(card) if card.id.is_empty()) {
        index -= 1;
    }
    index
}

fn transcript_blocks(lines: &[Entry]) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        if let Entry::Tool(card) = &lines[index] {
            if !card.id.is_empty() {
                blocks.push(Block::Card(index));
                index += 1;
                continue;
            }
            let start = index;
            let mut items = vec![card.title.clone()];
            index += 1;
            while index < lines.len() {
                let Entry::Tool(next) = &lines[index] else {
                    break;
                };
                if !next.id.is_empty() {
                    break;
                }
                items.push(next.title.clone());
                index += 1;
            }
            blocks.push(Block::Tools { start, items });
        } else {
            blocks.push(Block::Line(index));
            index += 1;
        }
    }
    blocks
}

fn tool_menu(
    cx: &mut Context<Desk>,
    start: usize,
    items: &[String],
    shown: usize,
    open: bool,
) -> AnyElement {
    let label = items.get(shown).map(String::as_str).unwrap_or("");
    let mark = if open { "▾" } else { "▸" };
    let caption: SharedString = format!("{mark}  {}", tool_caption(label, items.len())).into();
    let mut column = div().flex().flex_col().gap_1().child(
        div()
            .id(SharedString::from(format!("tool-head-{start}")))
            .max_w(px(640.))
            .px_2()
            .py_1()
            .rounded_md()
            .bg(style::chip())
            .text_sm()
            .text_color(style::muted())
            .cursor_pointer()
            .hover(|row| row.bg(style::row_hover()).text_color(style::text()))
            .child(div().truncate().child(caption))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |desk, _, _, cx| {
                    desk.toggle_tools(start);
                    cx.notify();
                }),
            ),
    );
    if open {
        let mut list = div()
            .id(SharedString::from(format!("tool-list-{start}")))
            .max_h(px(220.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_1()
            .pl_3();
        for text in items {
            list = list.child(
                div()
                    .text_sm()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .bg(style::chip())
                    .text_color(style::muted())
                    .child(text.to_string()),
            );
        }
        column = column.child(list);
    }
    column.into_any_element()
}

struct AgentRow {
    name: String,
    summary: String,
    tools: Vec<String>,
}

fn agent_rows(items: &[String]) -> Vec<AgentRow> {
    let mut rows = Vec::new();
    for text in items {
        if let Some(names) = text.strip_prefix("Spawn: ") {
            note_agent(&mut rows, "Harn", text, text);
            for name in names.split(", ") {
                let name = name.trim();
                if !name.is_empty() {
                    note_new_agent(&mut rows, name);
                }
            }
        } else if parent_tool(text) {
            note_agent(&mut rows, "Harn", text, text);
        } else if let Some((name, action)) = text.split_once(": ") {
            let name = name.trim();
            let action = action.trim();
            if !name.is_empty() && !action.is_empty() {
                note_agent(&mut rows, name, action, text);
            } else {
                note_agent(&mut rows, "Harn", text, text);
            }
        } else {
            note_agent(&mut rows, "Harn", text, text);
        }
    }
    rows
}

fn parent_tool(text: &str) -> bool {
    matches!(
        text,
        "List agents"
            | "Wait for agents"
            | "Agent status"
            | "Agent log"
            | "Cancel agent"
            | "Agents"
            | "Spawn agents"
    )
}

fn note_agent(rows: &mut Vec<AgentRow>, name: &str, summary: &str, tool: &str) {
    if let Some(row) = rows.iter_mut().find(|row| row.name == name) {
        row.summary = summary.to_string();
        row.tools.push(tool.to_string());
        return;
    }
    rows.push(AgentRow {
        name: name.to_string(),
        summary: summary.to_string(),
        tools: vec![tool.to_string()],
    });
}

fn note_new_agent(rows: &mut Vec<AgentRow>, name: &str) {
    if rows.iter().any(|row| row.name == name) {
        return;
    }
    rows.push(AgentRow {
        name: name.to_string(),
        summary: "Starting".to_string(),
        tools: Vec::new(),
    });
}

fn agent_board(
    cx: &mut Context<Desk>,
    start: usize,
    agents: &[AgentRow],
    open: Option<&(usize, String)>,
) -> AnyElement {
    let mut column = div().flex().flex_col().gap_1();
    for agent in agents {
        let shown = open.is_some_and(|(at, name)| *at == start && name == &agent.name);
        let mark = if shown { "▾" } else { "▸" };
        let name = agent.name.clone();
        let toggle_name = name.clone();
        let summary: SharedString = agent.summary.clone().into();
        column = column.child(
            div()
                .id(SharedString::from(format!("agent-{start}-{name}")))
                .flex()
                .items_center()
                .gap_2()
                .max_w(px(640.))
                .px_2()
                .py_1()
                .rounded_md()
                .bg(style::chip())
                .cursor_pointer()
                .hover(|row| row.bg(style::row_hover()))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_sm()
                        .text_color(style::text())
                        .child(format!("{mark}  {name}")),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .text_sm()
                        .text_color(style::muted())
                        .truncate()
                        .child(summary),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |desk, _, _, cx| {
                        desk.toggle_agent(start, toggle_name.clone());
                        cx.notify();
                    }),
                ),
        );
        if shown && !agent.tools.is_empty() {
            let mut list = div()
                .id(SharedString::from(format!("agent-tools-{start}-{name}")))
                .max_h(px(220.))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_1()
                .pl_3();
            for text in &agent.tools {
                list = list.child(
                    div()
                        .text_sm()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .bg(style::chip())
                        .text_color(style::muted())
                        .child(text.clone()),
                );
            }
            column = column.child(list);
        }
    }
    column.into_any_element()
}

fn tool_card(cx: &mut Context<Desk>, card: &ToolCard, open: bool) -> AnyElement {
    let mark = if open { "▾" } else { "▸" };
    let id = card.id.clone();
    let mut column = div()
        .w_full()
        .max_w(px(640.))
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap_1();
    if open {
        column = column
            .rounded_md()
            .border_1()
            .border_color(style::border())
            .bg(style::canvas())
            .p_1();
    }
    column = column.child(
        div()
            .id(SharedString::from(format!("tool-card-{id}")))
            .w_full()
            .min_w(px(0.))
            .px_2()
            .py_1()
            .rounded_md()
            .bg(style::chip())
            .text_sm()
            .text_color(style::text())
            .cursor_pointer()
            .hover(|row| row.bg(style::row_hover()))
            .child(
                div()
                    .w_full()
                    .min_w(px(0.))
                    .whitespace_normal()
                    .child(format!("{mark}  {}", card.title)),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |desk, _, _, cx| {
                    desk.toggle_card(id.clone());
                    cx.notify();
                }),
            ),
    );
    if open {
        column = column.child(tool_section(&card.id, "input", "Raw Input", &card.input));
        column = column.child(tool_section(&card.id, "output", "Output", &card.output));
    }
    column.into_any_element()
}

fn tool_section(card_id: &str, kind: &str, label: &str, text: &str) -> AnyElement {
    let lines = tool_text_lines(text);
    let mut body = div()
        .id(SharedString::from(format!("tool-{kind}-{card_id}")))
        .w_full()
        .min_w(px(0.))
        .max_h(px(180.))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .rounded_md()
        .bg(style::chip())
        .px_2()
        .py_1()
        .text_xs()
        .text_color(style::text());
    for (index, line) in lines.iter().enumerate() {
        body = body.child(
            div()
                .id(SharedString::from(format!(
                    "tool-{kind}-line-{card_id}-{index}"
                )))
                .w_full()
                .min_w(px(0.))
                .whitespace_normal()
                .child(line.clone()),
        );
    }
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap_1()
        .px_1()
        .child(
            div()
                .text_xs()
                .text_color(style::muted())
                .child(label.to_string()),
        )
        .child(body)
        .into_any_element()
}

/// One layout line per source line.
///
/// A single text child does not grow when the string contains newlines, so the
/// tail paints outside the card.
fn tool_text_lines(text: &str) -> Vec<String> {
    let source = if text.is_empty() { "(empty)" } else { text };
    source
        .split('\n')
        .map(|line| {
            if line.is_empty() {
                " ".to_string()
            } else {
                line.to_string()
            }
        })
        .collect()
}

fn tool_caption(text: &str, count: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut caption: String = flat.chars().take(96).collect();
    if count > 1 {
        caption.push_str("  ·  ");
        caption.push_str(&count.to_string());
    }
    caption
}

fn draw_entry(entry: &Entry) -> AnyElement {
    match entry {
        Entry::User(text) => div()
            .max_w(px(560.))
            .px_3()
            .py_2()
            .rounded_md()
            .bg(style::chip())
            .child(text.clone())
            .into_any_element(),
        Entry::Note(text) => div()
            .text_sm()
            .text_color(style::muted())
            .child(text.clone())
            .into_any_element(),
        Entry::Reply(source) => markdown::view(source).into_any_element(),
        Entry::Thinking(text) => div()
            .text_sm()
            .text_color(style::muted())
            .flex()
            .flex_col()
            .gap_1()
            .children(text.lines().map(|line| div().child(line.to_string())))
            .into_any_element(),
        Entry::Tool(card) => div()
            .text_sm()
            .px_2()
            .py_1()
            .rounded_md()
            .bg(style::chip())
            .text_color(style::muted())
            .child(card.title.clone())
            .into_any_element(),
    }
}

fn thinking_label(phase: u8) -> SharedString {
    match phase {
        0 => "Thinking.",
        1 => "Thinking..",
        _ => "Thinking...",
    }
    .into()
}

fn clip_preview(text: &str) -> String {
    let mut preview = String::new();
    for ch in text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(160)
    {
        preview.push(ch);
    }
    preview
}

fn composer_insert(composer: &Composer, mention: &Mention, path: &str) -> (String, usize) {
    insert_mention(composer.text(), mention, path)
}

fn describe(request: &PermissionRequest) -> String {
    if let Some(command) = &request.command {
        return format!("execute {command}");
    }
    if request.title.is_empty() {
        return request.kind.as_str().to_string();
    }
    request.title.clone()
}

struct Loaded {
    threads: Vec<ThreadRow>,
    opened: Result<OpenedThread, String>,
    models: Result<ModelList, String>,
}

enum Note {
    Status(String),
    Notice(ServerNotice),
    Decided(Decision),
    PromptDone,
    PromptFailed(String),
    DecideFailed(String),
    Loaded(Loaded),
    Threads(Vec<ThreadRow>),
    Opened(OpenedThread),
    Models(ModelList),
    Levels(Vec<String>),
    Thinking(String),
    Paths {
        query: String,
        paths: Vec<String>,
    },
    CallFailed(String),
    Deleted {
        id: String,
        opened: Option<OpenedThread>,
    },
    Services(Vec<ServiceStatus>),
    ServiceLogs {
        id: String,
        text: String,
    },
    Reviews(Vec<ReviewRow>),
    Jobs(JobList),
    JobSaved(JobList),
    ReviewDiff {
        id: String,
        text: String,
    },
    ReviewFailed {
        id: String,
        message: String,
    },
}

#[derive(Clone)]
struct Link {
    commands: Sender<Command>,
}

enum Command {
    Prompt(String),
    Decide(mancer_protocol::RequestId, Decision),
    Open(Option<String>),
    Refresh,
    Model(String),
    Thinking(String),
    Models,
    Paths(String),
    Delete(String),
    Services,
    ServiceLogs(String),
    ServiceStop(String),
    ServiceRestart(String),
    ReviewDiff(String),
    ReviewAccept(String),
    ReviewToss(String),
    Jobs,
    JobRun(String),
    JobPause(String),
    JobResume(String),
    JobSave(JobSave),
    JobRemove(String),
}

struct Slot {
    client: Mutex<Option<Arc<Client>>>,
    session: Mutex<Option<SessionId>>,
}

impl Link {
    fn start(path: PathBuf, notes: Sender<Note>) -> Self {
        let (commands_tx, commands_rx) = mpsc::channel();
        let slot = Arc::new(Slot {
            client: Mutex::new(None),
            session: Mutex::new(None),
        });
        let connect_slot = Arc::clone(&slot);
        let connect_notes = notes.clone();
        thread::spawn(move || connect_loop(connect_slot, connect_notes, path));
        thread::spawn(move || command_loop(slot, commands_rx, notes));
        Self {
            commands: commands_tx,
        }
    }

    fn prompt(&self, text: String) {
        let _ = self.commands.send(Command::Prompt(text));
    }

    fn decide(&self, id: mancer_protocol::RequestId, decision: Decision) {
        let _ = self.commands.send(Command::Decide(id, decision));
    }

    fn open(&self, id: Option<String>) {
        let _ = self.commands.send(Command::Open(id));
    }

    fn refresh(&self) {
        let _ = self.commands.send(Command::Refresh);
    }

    fn set_model(&self, model: String) {
        let _ = self.commands.send(Command::Model(model));
    }

    fn set_thinking(&self, level: String) {
        let _ = self.commands.send(Command::Thinking(level));
    }

    fn models(&self) {
        let _ = self.commands.send(Command::Models);
    }

    fn paths(&self, query: String) {
        let _ = self.commands.send(Command::Paths(query));
    }

    fn delete(&self, id: String) {
        let _ = self.commands.send(Command::Delete(id));
    }

    fn services(&self) {
        let _ = self.commands.send(Command::Services);
    }

    fn service_logs(&self, id: String) {
        let _ = self.commands.send(Command::ServiceLogs(id));
    }

    fn service_stop(&self, id: String) {
        let _ = self.commands.send(Command::ServiceStop(id));
    }

    fn service_restart(&self, id: String) {
        let _ = self.commands.send(Command::ServiceRestart(id));
    }

    fn review_diff(&self, id: String) {
        let _ = self.commands.send(Command::ReviewDiff(id));
    }

    fn review_accept(&self, id: String) {
        let _ = self.commands.send(Command::ReviewAccept(id));
    }

    fn review_toss(&self, id: String) {
        let _ = self.commands.send(Command::ReviewToss(id));
    }

    fn jobs(&self) {
        let _ = self.commands.send(Command::Jobs);
    }

    fn run_job(&self, id: String) {
        let _ = self.commands.send(Command::JobRun(id));
    }

    fn pause_job(&self, id: String) {
        let _ = self.commands.send(Command::JobPause(id));
    }

    fn resume_job(&self, id: String) {
        let _ = self.commands.send(Command::JobResume(id));
    }

    fn save_job(&self, draft: JobSave) {
        let _ = self.commands.send(Command::JobSave(draft));
    }

    fn remove_job(&self, id: String) {
        let _ = self.commands.send(Command::JobRemove(id));
    }
}

fn connect_loop(slot: Arc<Slot>, notes: Sender<Note>, path: PathBuf) {
    let mut reported_missing = false;
    loop {
        let connected = lock(&slot.client).is_some();
        if !connected {
            match Client::connect(&path).and_then(|client| {
                let session = client.session_start()?;
                Ok((client, session))
            }) {
                Ok((client, session)) => {
                    let client = Arc::new(client);
                    *lock(&slot.session) = Some(session.clone());
                    *lock(&slot.client) = Some(Arc::clone(&client));
                    reported_missing = false;
                    let _ = notes.send(Note::Status("Connected.".into()));
                    match client.threads(&session) {
                        Ok(threads) => {
                            let open_id = threads.first().map(|row| row.id.clone());
                            let opened = client
                                .open_thread(&session, open_id.as_deref())
                                .map_err(|error| error.to_string());
                            let models = client.models(&session).map_err(|error| error.to_string());
                            let _ = notes.send(Note::Loaded(Loaded {
                                threads,
                                opened,
                                models,
                            }));
                            match client.services(&session) {
                                Ok(services) => {
                                    let _ = notes.send(Note::Services(services));
                                }
                                Err(error) => {
                                    let _ = notes.send(Note::CallFailed(error.to_string()));
                                }
                            }
                            match client.jobs(&session) {
                                Ok(jobs) => {
                                    let _ = notes.send(Note::Jobs(jobs));
                                }
                                Err(error) => {
                                    let _ = notes.send(Note::CallFailed(error.to_string()));
                                }
                            }
                            match client.reviews(&session) {
                                Ok(rows) => {
                                    let _ = notes.send(Note::Reviews(rows));
                                }
                                Err(error) => {
                                    let _ = notes.send(Note::ReviewFailed {
                                        id: String::new(),
                                        message: error.to_string(),
                                    });
                                }
                            }
                        }
                        Err(error) => {
                            let _ = notes.send(Note::Status(error.to_string()));
                        }
                    }
                }
                Err(error) => {
                    let missing = matches!(error, mancer_protocol::ProtocolError::Io { .. });
                    let text = if missing {
                        "The daemon socket is missing. Start mancerd.".to_string()
                    } else {
                        error.to_string()
                    };
                    if !reported_missing || !missing {
                        let _ = notes.send(Note::Status(text));
                    }
                    reported_missing = missing;
                    thread::sleep(Duration::from_millis(500));
                }
            }
        } else {
            let client = lock(&slot.client).clone();
            let Some(client) = client else {
                continue;
            };
            match client.wait_event(Duration::from_millis(200)) {
                Ok(Some(notice)) => {
                    let _ = notes.send(Note::Notice(notice));
                }
                Ok(None) => {}
                Err(_) => {
                    *lock(&slot.client) = None;
                    *lock(&slot.session) = None;
                    reported_missing = true;
                    let _ = notes.send(Note::Status(
                        "The daemon socket is missing. Start mancerd.".into(),
                    ));
                }
            }
        }
    }
}

fn command_loop(slot: Arc<Slot>, commands: Receiver<Command>, notes: Sender<Note>) {
    while let Ok(command) = commands.recv() {
        let slot = Arc::clone(&slot);
        let notes = notes.clone();
        thread::spawn(move || run_command(&slot, command, &notes));
    }
}

fn run_command(slot: &Slot, command: Command, notes: &Sender<Note>) {
    let client = lock(&slot.client).clone();
    let session = lock(&slot.session).clone();
    let (Some(client), Some(session)) = (client, session) else {
        let note = match command {
            Command::Prompt(_) => Note::PromptFailed("The daemon has no session yet.".into()),
            Command::Decide(_, _) => Note::DecideFailed("The daemon has no session yet.".into()),
            _ => Note::CallFailed("The daemon has no session yet.".into()),
        };
        let _ = notes.send(note);
        return;
    };
    let note = match command {
        Command::Prompt(text) => match client.prompt(&session, &text) {
            Ok(()) => Note::PromptDone,
            Err(error) => Note::PromptFailed(error.to_string()),
        },
        Command::Decide(id, decision) => match client.decide(&session, &id, decision) {
            Ok(()) => Note::Decided(decision),
            Err(error) => Note::DecideFailed(error.to_string()),
        },
        Command::Open(id) => match client.open_thread(&session, id.as_deref()) {
            Ok(opened) => Note::Opened(opened),
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::Refresh => match client.threads(&session) {
            Ok(rows) => Note::Threads(rows),
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::Model(model) => match client.set_model(&session, &model) {
            Ok(levels) => Note::Levels(levels),
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::Thinking(level) => match client.set_thinking(&session, &level) {
            Ok(()) => Note::Thinking(level),
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::Models => match client.models(&session) {
            Ok(list) => Note::Models(list),
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::Paths(query) => match client.paths(&session, &query) {
            Ok(paths) => Note::Paths { query, paths },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::Delete(id) => match client.delete_thread(&session, &id) {
            Ok(opened) => Note::Deleted { id, opened },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::Services => match client.services(&session) {
            Ok(rows) => Note::Services(rows),
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::ServiceLogs(id) => match client.service_logs(&session, &id) {
            Ok(text) => Note::ServiceLogs { id, text },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::ServiceStop(id) => match client.service_stop(&session, &id) {
            Ok(()) => match client.services(&session) {
                Ok(rows) => Note::Services(rows),
                Err(error) => Note::CallFailed(error.to_string()),
            },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::ServiceRestart(id) => match client.service_restart(&session, &id) {
            Ok(()) => match client.services(&session) {
                Ok(rows) => Note::Services(rows),
                Err(error) => Note::CallFailed(error.to_string()),
            },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::ReviewDiff(id) => match client.review_diff(&session, &id) {
            Ok(text) => Note::ReviewDiff { id, text },
            Err(error) => Note::ReviewFailed {
                id,
                message: error.to_string(),
            },
        },
        Command::ReviewAccept(id) => match client.review_accept(&session, &id) {
            Ok(()) => match client.reviews(&session) {
                Ok(rows) => Note::Reviews(rows),
                Err(error) => Note::ReviewFailed {
                    id,
                    message: error.to_string(),
                },
            },
            Err(error) => Note::ReviewFailed {
                id,
                message: error.to_string(),
            },
        },
        Command::Jobs => match client.jobs(&session) {
            Ok(rows) => Note::Jobs(rows),
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::JobRun(id) => match client.job_run(&session, &id) {
            Ok(()) => match client.jobs(&session) {
                Ok(rows) => Note::Jobs(rows),
                Err(error) => Note::CallFailed(error.to_string()),
            },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::JobPause(id) => match client.job_pause(&session, &id) {
            Ok(()) => match client.jobs(&session) {
                Ok(rows) => Note::Jobs(rows),
                Err(error) => Note::CallFailed(error.to_string()),
            },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::JobResume(id) => match client.job_resume(&session, &id) {
            Ok(()) => match client.jobs(&session) {
                Ok(rows) => Note::Jobs(rows),
                Err(error) => Note::CallFailed(error.to_string()),
            },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::JobSave(draft) => match client.job_save(&session, &draft) {
            Ok(()) => match client.jobs(&session) {
                Ok(rows) => Note::JobSaved(rows),
                Err(error) => Note::CallFailed(error.to_string()),
            },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::JobRemove(id) => match client.job_remove(&session, &id) {
            Ok(()) => match client.jobs(&session) {
                Ok(rows) => Note::JobSaved(rows),
                Err(error) => Note::CallFailed(error.to_string()),
            },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::ReviewToss(id) => match client.review_toss(&session, &id) {
            Ok(()) => match client.reviews(&session) {
                Ok(rows) => Note::Reviews(rows),
                Err(error) => Note::ReviewFailed {
                    id,
                    message: error.to_string(),
                },
            },
            Err(error) => Note::ReviewFailed {
                id,
                message: error.to_string(),
            },
        },
    };
    let _ = notes.send(note);
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

#[cfg(test)]
mod tests {
    use mancer_protocol::{PermissionRequest, RequestId, ToolKind};

    use super::{
        Block, Entry, JobForm, JobKind, JobMenu, StatusKind, ToolFace, agent_rows, append_reply,
        append_thinking, clock_from, describe, fault_from, plain_tool, rail_width_at, shown_levels,
        status_kind, tool_caption, tool_text_lines, transcript_blocks, when_text,
    };
    use crate::style;

    #[test]
    fn a_clock_schedule_keeps_the_picked_time() -> Result<(), String> {
        let clock = clock_from("weekdays 08:15");
        if clock.kind != JobKind::Weekdays || clock.hour != 8 || clock.minute != 15 {
            return Err("weekdays did not keep 08:15".to_string());
        }
        let form = JobForm {
            previous: String::new(),
            kind: clock.kind,
            hour: clock.hour,
            minute: clock.minute,
            every: clock.every,
            rate: "1m".to_string(),
            catch_up: "once".to_string(),
            overlap: "skip".to_string(),
            menu: JobMenu::Closed,
        };
        let text = when_text(&form);
        if text != "weekdays 08:15" {
            return Err(format!("when was {text}"));
        }
        let every = clock_from("every 900s");
        if every.kind != JobKind::Every || every.every != "900s" {
            return Err("every did not keep 900s".to_string());
        }
        Ok(())
    }

    #[test]
    fn chunks_join_one_reply() -> Result<(), String> {
        let mut lines = Vec::new();
        append_reply(&mut lines, true, "Hello ");
        append_reply(&mut lines, true, "**there**");
        let Entry::Reply(text) = lines.first().ok_or("missing reply")? else {
            return Err("the line was a note".to_string());
        };
        if lines.len() != 1 || text != "Hello **there**" {
            return Err(format!("reply was {text}"));
        }
        Ok(())
    }

    #[test]
    fn thinking_joins_and_a_tool_stays_separate() -> Result<(), String> {
        let mut lines = Vec::new();
        append_thinking(&mut lines, true, "Look ");
        append_thinking(&mut lines, true, "at the file.");
        lines.push(plain_tool("shell call echo hello"));
        append_thinking(&mut lines, true, "Next.");
        if lines.len() != 3 {
            return Err(format!("line count was {}", lines.len()));
        }
        let Entry::Thinking(text) = &lines[0] else {
            return Err("the first line was not reasoning".to_string());
        };
        if text != "Look at the file." {
            return Err(text.clone());
        }
        let Entry::Tool(card) = &lines[1] else {
            return Err("the tool line was missing".to_string());
        };
        if card.title != "shell call echo hello" {
            return Err(card.title.clone());
        }
        Ok(())
    }

    #[test]
    fn a_tool_run_waits_then_shows_the_latest() -> Result<(), String> {
        let lines = vec![
            Entry::User("go".to_string()),
            plain_tool("shell call one"),
            plain_tool("grep call two"),
            Entry::Reply("done".to_string()),
            plain_tool("read call three"),
        ];
        let blocks = transcript_blocks(&lines);
        if blocks.len() != 4 {
            return Err(format!("block count was {}", blocks.len()));
        }
        let Block::Tools { start, items } = &blocks[1] else {
            return Err("the first tools were not grouped".to_string());
        };
        if *start != 1 || items.len() != 2 || items[1] != "grep call two" {
            return Err("the first group was wrong".to_string());
        }
        let Block::Tools { start, items } = &blocks[3] else {
            return Err("the later tool was grouped with the first run".to_string());
        };
        if *start != 4 || items.len() != 1 {
            return Err("the later group was wrong".to_string());
        }
        let mut face = ToolFace::new();
        face.note(1, 1);
        face.note(1, 2);
        if face.label_at(1, 2) != 0 {
            return Err("the label jumped before the delay".to_string());
        }
        if face.tick() {
            return Err("the first tick settled".to_string());
        }
        if !face.tick() || face.label_at(1, 2) != 1 {
            return Err("the label did not move to the latest tool".to_string());
        }
        if tool_caption("shell   call", 3) != "shell call  ·  3" {
            return Err("the caption was wrong".to_string());
        }
        Ok(())
    }

    #[test]
    fn a_tool_body_keeps_each_source_line() -> Result<(), String> {
        let lines = tool_text_lines("{\n  \"scope\": []\n}\n");
        if lines != ["{", "  \"scope\": []", "}", " "] {
            return Err(format!("lines were {lines:?}"));
        }
        if tool_text_lines("") != ["(empty)"] {
            return Err("an empty body was not marked".to_string());
        }
        Ok(())
    }

    #[test]
    fn each_agent_keeps_its_own_summary() -> Result<(), String> {
        let items = vec![
            "Spawn: create worktree file, check the file".to_string(),
            "List agents".to_string(),
            "create worktree file: Write WORKTREE_TEST.txt".to_string(),
            "Wait for agents".to_string(),
            "check the file: Read WORKTREE_TEST.txt".to_string(),
            "List agents".to_string(),
        ];
        let rows = agent_rows(&items);
        if rows.len() != 3 {
            return Err(format!("agent count was {}", rows.len()));
        }
        if rows[0].name != "Harn" || rows[0].summary != "List agents" {
            return Err(format!("harn was {} / {}", rows[0].name, rows[0].summary));
        }
        if rows[1].name != "create worktree file" || rows[1].summary != "Write WORKTREE_TEST.txt" {
            return Err(format!(
                "implementer was {} / {}",
                rows[1].name, rows[1].summary
            ));
        }
        if rows[2].name != "check the file" || rows[2].summary != "Read WORKTREE_TEST.txt" {
            return Err(format!("tester was {} / {}", rows[2].name, rows[2].summary));
        }
        Ok(())
    }

    #[test]
    fn a_service_log_keeps_the_exception_and_the_trace() -> Result<(), String> {
        let log = "\
ready
Traceback (most recent call last):
  File \"server.py\", line 4, in serve
    self.socket.bind(self.server_address)
    ~~~~~~~~~~~~~~~~^^^^^^^^^^^^^^^^^^^^^^^
OSError: [Errno 98] Address already in use
exit 1
Traceback (most recent call last):
  File \"server.py\", line 4, in serve
";
        let fault = fault_from(log);
        if !fault.exception || fault.summary != "OSError: [Errno 98] Address already in use" {
            return Err(fault.summary);
        }
        if fault.body.matches("Traceback").count() != 1 || !fault.body.contains("self.socket.bind")
        {
            return Err(fault.body);
        }
        if fault.body.contains("exit 1") {
            return Err(fault.body);
        }
        let plain = fault_from("listening\nexit 0\n");
        if plain.exception || plain.summary != "exit 0" || !plain.body.contains("listening") {
            return Err(plain.summary);
        }
        Ok(())
    }

    #[test]
    fn each_service_state_has_its_own_icon() -> Result<(), String> {
        let rows = [
            ("running", StatusKind::Running),
            ("starting", StatusKind::Starting),
            ("stopped", StatusKind::Stopped),
            ("unhealthy", StatusKind::Unhealthy),
            ("backing_off", StatusKind::BackingOff),
            ("failed", StatusKind::Failed),
        ];
        for (state, kind) in rows {
            if status_kind(state) != kind {
                return Err(state.to_string());
            }
        }
        if status_kind("other") != StatusKind::Unknown {
            return Err("an unknown state used a known icon".to_string());
        }
        Ok(())
    }

    #[test]
    fn a_tool_ask_shows_its_name() -> Result<(), String> {
        let request = PermissionRequest {
            id: RequestId::new("ask").map_err(|error| error.to_string())?,
            kind: ToolKind::Execute,
            title: "dispatch: This tool is not in the default read-only set.".to_string(),
            command: None,
            path: None,
        };
        let label = describe(&request);
        if label != request.title {
            return Err(label);
        }
        Ok(())
    }

    #[test]
    fn a_drag_stays_inside_the_rail_limits() -> Result<(), String> {
        let tracked = 240. + f32::from(style::gutter()) * 1.5;
        if rail_width_at(10.) != 180.
            || rail_width_at(900.) != 480.
            || rail_width_at(tracked) != 240.
        {
            return Err("the rail width left its limits".to_string());
        }
        let fallback = shown_levels(&[]);
        if fallback.first().map(String::as_str) != Some("none") || fallback.len() != 7 {
            return Err("the reasoning list was empty".to_string());
        }
        Ok(())
    }
}
