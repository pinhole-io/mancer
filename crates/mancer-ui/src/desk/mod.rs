//! The desk. State lives here. Views live in the child modules.

mod actions;
mod code;
mod notes;
mod pane;
mod rail;
mod schedule;
mod services;
mod settings;
mod transcript;
mod view;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use gpui::{
    App, Application, Bounds, Context, Entity, KeyBinding, Render, ScrollHandle, Timer,
    TitlebarOptions, Window, WindowBounds, WindowOptions, actions, div, prelude::*, px, size,
};
use mancer_protocol::{
    AgentConfig, JobRun, JobStatus, PermissionRequest, ReviewRow, ServiceStatus, ThreadRow,
    default_socket_path,
};

use crate::composer::{
    Backspace, Composer, ComposerEvent, InsertNewline, MoveLeft, MoveRight, Paste, Submit,
};
use crate::mention::Mention;
use crate::session::Link;
use crate::workspace::{CodeEditor, EditorEvent, FileTree, TerminalEvent, TerminalView};
use settings::{AgentDraft, Pane, Section};
use transcript::{Entry, ToolFace};

pub(super) struct RunHold {
    agent: String,
    thread: String,
    preview: String,
    lines: Vec<Entry>,
    tools: ToolFace,
    pending: Option<PermissionRequest>,
    held: String,
    tool_open: Option<usize>,
    open_tool: Option<String>,
    switched: bool,
}

pub(super) struct HeldPrompt {
    agent: String,
    thread: String,
    ticket: u64,
    text: String,
}

pub(super) struct SeenThread {
    preview: String,
    model: String,
    thinking: String,
    folder: String,
    lines: Vec<Entry>,
}

pub(super) const RAIL_MIN: f32 = 180.;
pub(super) const RAIL_MAX: f32 = 480.;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Menu {
    Closed,
    Models,
    Thinking,
    Agents,
}

pub(super) struct RailDrag;
pub(super) struct WorkspaceDrag;
pub(super) struct TreeDrag;
pub(super) struct TerminalDrag;

actions!(mancer_desk, [ToggleCode, ToggleTerminal]);

pub(super) struct DragGhost;

impl Render for DragGhost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

pub(super) struct JobFields {
    name: Entity<Composer>,
    project: Entity<Composer>,
    prompt: Entity<Composer>,
    hour_scroll: ScrollHandle,
    minute_scroll: ScrollHandle,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum JobKind {
    Daily,
    Weekdays,
    Hourly,
    Every,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum JobMenu {
    Closed,
    Kind,
    Time,
    Every,
    Rate,
    CatchUp,
    Overlap,
}

#[derive(Clone)]
pub(super) struct JobForm {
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

pub(super) struct ThreadPane {
    pub(super) threads: Vec<ThreadRow>,
    pub(super) thread_id: String,
    pub(super) agent: String,
    pub(super) chosen: bool,
    pub(super) keep_choice: bool,
    pub(super) folder: String,
    pub(super) seen: HashMap<(String, String), SeenThread>,
}

pub(super) struct SchedulePane {
    pub(super) job_fields: JobFields,
    pub(super) job_form: Option<JobForm>,
    pub(super) jobs: Vec<JobStatus>,
    pub(super) runs: Vec<JobRun>,
    pub(super) runs_open: bool,
}

pub(super) struct ServicePane {
    pub(super) services: Vec<ServiceStatus>,
    pub(super) service_id: Option<String>,
    pub(super) service_logs: String,
}

pub(super) struct ReviewPane {
    pub(super) reviews: Vec<ReviewRow>,
    pub(super) review_id: Option<String>,
    pub(super) review_diff: String,
    pub(super) review_error: String,
}

pub(super) struct Desk {
    composer: Entity<Composer>,
    search: Entity<Composer>,
    menu_search: Entity<Composer>,
    menu_query: String,
    schedule: SchedulePane,
    link: Link,
    scroll: ScrollHandle,
    preview: String,
    thread: ThreadPane,
    picking: bool,
    retargeting: bool,
    queued: Option<HeldPrompt>,
    retire: Option<(String, String)>,
    quiet_delete: Option<(String, String)>,
    start_error: String,
    roster: Vec<AgentConfig>,
    drafts: Vec<AgentDraft>,
    draft_seq: u64,
    open_ticket: u64,
    settings_error: String,
    settings_from_cli: bool,
    expect_roster: bool,
    filter: String,
    model: String,
    thinking: String,
    models: Vec<String>,
    levels: Vec<String>,
    menu: Menu,
    rail_width: f32,
    paths: Vec<String>,
    service: ServicePane,
    review: ReviewPane,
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
    run: Option<RunHold>,
    opening: bool,
    follow: bool,
    deciding: bool,
    sending: bool,
    phase: u8,
    section: Section,
    pane: Pane,
    code_open: bool,
    terminal_open: bool,
    workspace_width: f32,
    tree_width: f32,
    terminal_height: f32,
    tree: FileTree,
    editor: Entity<CodeEditor>,
    terminal: Entity<TerminalView>,
}

pub(crate) fn launch() {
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
            KeyBinding::new("secondary-b", ToggleCode, None),
            KeyBinding::new("secondary-`", ToggleTerminal, None),
        ]);
        let (notes_tx, notes_rx) = mpsc::channel();
        let link = Link::start(socket_path(), notes_tx);
        let bounds = Bounds::centered(None, size(px(1100.), px(760.)), cx);
        let window = match cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Mancer".into()),
                    ..Default::default()
                }),
                app_id: Some("mancer".to_string()),
                ..Default::default()
            },
            |window, cx| {
                cx.new(|cx| {
                    let composer = cx.new(Composer::new);
                    let search = cx.new(Composer::search);
                    let menu_search = cx.new(Composer::query);
                    let job_fields = JobFields {
                        name: cx.new(|cx| Composer::line("name", cx)),
                        project: cx.new(|cx| Composer::line("project", cx)),
                        prompt: cx.new(|cx| Composer::line("prompt", cx)),
                        hour_scroll: ScrollHandle::new(),
                        minute_scroll: ScrollHandle::new(),
                    };
                    composer.read(cx).focus(window);
                    Desk::new(composer, search, menu_search, job_fields, link, cx)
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
            let menu_search = desk.menu_search.clone();
            cx.subscribe(
                &menu_search,
                |desk, _, event: &ComposerEvent, cx| match event {
                    ComposerEvent::Edit { text, .. } => {
                        desk.menu_query = text.clone();
                        cx.notify();
                    }
                    ComposerEvent::Submit(_) => desk.pick_menu_match(cx),
                },
            )
            .detach();
            let editor = desk.editor.clone();
            cx.subscribe(&editor, |desk, _, event: &EditorEvent, cx| {
                desk.on_editor(event, cx);
            })
            .detach();
            let terminal = desk.terminal.clone();
            cx.subscribe(&terminal, |desk, terminal, event: &TerminalEvent, cx| {
                desk.on_terminal(&terminal, event, cx);
            })
            .detach();
        });
        cx.spawn(async move |cx| {
            let mut tick = 0u8;
            loop {
                Timer::after(Duration::from_millis(16)).await;
                let mut batch = Vec::new();
                while let Ok(note) = notes_rx.try_recv() {
                    batch.push(note);
                }
                tick = tick.wrapping_add(1);
                let pulse = tick.is_multiple_of(20);
                let tool_tick = tick.is_multiple_of(25);
                if batch.is_empty() && !pulse && !tool_tick {
                    continue;
                }
                let applied = cx.update(|cx| {
                    desk.update(cx, |desk, cx| {
                        let fresh = !batch.is_empty();
                        if fresh {
                            desk.apply(batch, cx);
                        }
                        let settled = tool_tick && desk.tick_tools();
                        if pulse && desk.generating() {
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
