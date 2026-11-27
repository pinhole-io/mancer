//! The desk. State lives here. Views live in the child modules.

mod actions;
mod bot_builder;
mod bots;
mod code;
mod notes;
mod pane;
mod rail;
mod schedule;
mod services;
mod settings;
mod transcript;
mod view;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use gpui::{
    App, Application, Bounds, Context, Entity, KeyBinding, Render, ScrollHandle, Timer,
    TitlebarOptions, Window, WindowBounds, WindowOptions, actions, div, prelude::*, px, size,
};
use mancer_protocol::{
    AgentConfig, BotId, BotSummary, JobRun, JobStatus, LiveViewOpened, OpenTarget,
    PermissionRequest, RequestId, ReviewRow, ServiceStatus, ThreadRow, TurnSource,
    default_socket_path,
};

use crate::composer::{
    Backspace, Composer, ComposerEvent, InsertNewline, MoveLeft, MoveRight, Paste, Submit,
};
use crate::mention::Mention;
use crate::session::Link;
use crate::workspace::{CodeEditor, EditorEvent, FileTree, TerminalEvent, TerminalView};
use bot_builder::{BotBuilderFields, BotBuilderPane};
use settings::{AgentDraft, Pane, Section};
use transcript::{Entry, ToolFace};

const MAX_CONCURRENT_RUNS: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ApprovalKey(RequestId);

impl PartialOrd for ApprovalKey {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for ApprovalKey {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.as_str().cmp(other.0.as_str())
    }
}

struct ActiveRun {
    title: String,
    lines: Vec<Entry>,
    tools: ToolFace,
    held: String,
    tool_open: Option<usize>,
    open_tool: Option<String>,
    agent_open: Option<(usize, String)>,
    parked: bool,
    seeded_from_history: bool,
}

struct HeldPrompt {
    target: Option<TurnSource>,
    ticket: u64,
    text: String,
}

struct SeenThread {
    title: String,
    model: String,
    thinking: String,
    folder: Option<String>,
    lines: Vec<Entry>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct TakeoverState {
    bot_id: BotId,
    thread_id: Option<String>,
    reason: String,
    view_url: String,
    ws_url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum NewChatChoice {
    Chief,
    Bot { bot_id: BotId, name: String },
    Agent(String),
}

impl NewChatChoice {
    pub(super) fn menu_label(&self) -> String {
        match self {
            Self::Chief => "+ Chief".to_string(),
            Self::Bot { bot_id, name } => {
                if name.is_empty() || name == bot_id.as_str() {
                    format!("bot:{bot_id}")
                } else {
                    format!("{name} (bot:{bot_id})")
                }
            }
            Self::Agent(name) => name.clone(),
        }
    }

    pub(super) fn start_label(&self) -> String {
        match self {
            Self::Chief => "Chief".to_string(),
            Self::Bot { bot_id, name } => {
                if name.is_empty() || name == bot_id.as_str() {
                    format!("Bot: {bot_id}")
                } else {
                    format!("{name} (bot:{bot_id})")
                }
            }
            Self::Agent(name) => name.clone(),
        }
    }

    pub(super) fn row_key(&self) -> String {
        match self {
            Self::Chief => "chief".to_string(),
            Self::Bot { bot_id, .. } => format!("bot-{bot_id}"),
            Self::Agent(name) => format!("agent-{name}"),
        }
    }

    pub(super) fn to_open_target(&self) -> OpenTarget {
        match self {
            Self::Chief => OpenTarget::Chief { thread_id: None },
            Self::Bot { bot_id, .. } => OpenTarget::Bot {
                bot_id: bot_id.clone(),
                thread_id: None,
            },
            Self::Agent(name) => OpenTarget::Agent {
                agent: Some(name.clone()),
                thread_id: None,
            },
        }
    }

    pub(super) fn matches_query(&self, query: &str) -> bool {
        let needle = query.trim().to_lowercase();
        needle.is_empty()
            || self.menu_label().to_lowercase().contains(&needle)
            || self.start_label().to_lowercase().contains(&needle)
    }

    pub(super) fn matches_current(
        &self,
        target: Option<&TurnSource>,
        pending: Option<&OpenTarget>,
    ) -> bool {
        match self {
            Self::Chief => {
                matches!(target, Some(TurnSource::Chief { .. }))
                    || matches!(pending, Some(OpenTarget::Chief { .. }))
            }
            Self::Bot { bot_id, .. } => {
                matches!(target, Some(TurnSource::Bot { bot_id: active, .. }) if active == bot_id)
                    || matches!(pending, Some(OpenTarget::Bot { bot_id: active, .. }) if active == bot_id)
            }
            Self::Agent(name) => {
                matches!(target, Some(TurnSource::Agent { agent, .. }) if agent == name)
                    || matches!(pending, Some(OpenTarget::Agent { agent: Some(agent), .. }) if agent == name)
            }
        }
    }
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
    pub(super) name: Entity<Composer>,
    pub(super) project: Entity<Composer>,
    pub(super) prompt: Entity<Composer>,
    pub(super) hour_scroll: ScrollHandle,
    pub(super) minute_scroll: ScrollHandle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum JobKind {
    Daily,
    Weekdays,
    Hourly,
    Every,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum JobMenu {
    Closed,
    Kind,
    Time,
    Every,
    Rate,
    CatchUp,
    Overlap,
    Target,
}

#[derive(Clone)]
pub(super) struct JobForm {
    pub(super) previous: String,
    pub(super) kind: JobKind,
    pub(super) hour: u8,
    pub(super) minute: u8,
    pub(super) every: String,
    pub(super) rate: String,
    pub(super) catch_up: String,
    pub(super) overlap: String,
    pub(super) agent: String,
    pub(super) worktree: bool,
    pub(super) menu: JobMenu,
}

struct ThreadPane {
    default_project: Option<String>,
    threads: Vec<ThreadRow>,
    target: Option<TurnSource>,
    pending_target: Option<OpenTarget>,
    chosen: bool,
    keep_choice: bool,
    folder: Option<String>,
    seen: HashMap<TurnSource, SeenThread>,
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
    retire: Option<TurnSource>,
    quiet_delete: Option<TurnSource>,
    start_error: String,
    roster: Vec<AgentConfig>,
    drafts: Vec<AgentDraft>,
    draft_seq: u64,
    open_ticket: u64,
    settings_error: String,
    settings_from_cli: bool,
    expect_roster: bool,
    bots: Vec<BotSummary>,
    takeovers: BTreeMap<BotId, TakeoverState>,
    live_views: BTreeMap<BotId, LiveViewOpened>,
    bot_builder: BotBuilderPane,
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
    approvals: BTreeMap<ApprovalKey, PermissionRequest>,
    deciding: HashSet<RequestId>,
    runs: HashMap<TurnSource, ActiveRun>,
    opening: bool,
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
                    let bot_fields = BotBuilderFields {
                        id: cx.new(|cx| Composer::line("bot-id (a-z, 0-9, -)", cx)),
                        name: cx.new(|cx| Composer::line("Display name", cx)),
                        role_prompt: cx.new(|cx| {
                            Composer::area("Role instructions (Shift+Enter for newline)", cx)
                        }),
                        model: cx.new(|cx| Composer::line("model (optional)", cx)),
                        thinking: cx.new(|cx| {
                            Composer::line("thinking (optional, e.g. low, medium, high)", cx)
                        }),
                        profile_id: cx.new(|cx| Composer::line("profile id (optional)", cx)),
                        credential_aliases: cx.new(|cx| {
                            Composer::line("credential aliases, comma-separated (optional)", cx)
                        }),
                        project: cx.new(|cx| Composer::line("/abs/host/project (optional)", cx)),
                    };
                    composer.read(cx).focus(window);
                    Desk::new(
                        composer,
                        search,
                        menu_search,
                        job_fields,
                        bot_fields,
                        link,
                        cx,
                    )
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
