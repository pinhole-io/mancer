//! The desk. State lives here. Views live in the child modules.

mod actions;
mod bot_builder;
mod bots;
mod browser;
mod code;
mod dock;
mod git;
mod notes;
mod page_host;
mod pane;
mod rail;
mod schedule;
mod services;
mod settings;
mod setup;
mod transcript;
mod view;
mod voice;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use gpui::ScrollHandle;
use gpui_kit::component::combobox::{ComboboxEvent, ComboboxState};
use gpui_kit::component::diff::DiffState;
use gpui_kit::component::input::{Copy, Cut, InputEvent, InputState, Paste, TextareaState};
use gpui_kit::component::message_scroller::MessageScrollerState;
use gpui_kit::component::searchable_list::{SearchableListItem, SearchableVec};
use gpui_kit::component::text::TextViewState;
use gpui_kit::component::time_field::{TimeFieldEvent, TimeFieldState};
use gpui_kit::component::tree::TreeEvent;
use gpui_kit::{
    App, AppContext as _, Bounds, Entity, EventEmitter, FocusHandle, Focusable as _, KeyBinding,
    Pixels, Point, SharedString, TitlebarOptions, WindowBounds, WindowOptions, actions, px, size,
};
use mancer_protocol::{
    AgentConfig, AskMode, BotId, BotSummary, ContextUsage, FeatureFlags, JobRun, JobStatus,
    LiveViewOpened, OpenTarget, PermissionRequest, PlanStep, QuestionRequest, RequestId, ReviewRow,
    ServiceStatus, SlashCommand, ThreadRow, TurnSource, default_socket_path,
};

use crate::mention::Mention;
use crate::session::Link;
use crate::workspace::{
    CodeEditor, EditorEvent, FileTree, GitState, SaveFile, SendInterrupt, TerminalEvent,
    TerminalView,
};
use bot_builder::BotBuilderPane;
use settings::{AgentDraft, Pane, RulePane, Section};
use transcript::{Entry, ToolFace};

const MAX_CONCURRENT_RUNS: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ChoiceItem {
    pub(super) value: String,
    pub(super) label: SharedString,
}

impl ChoiceItem {
    pub(super) fn new(value: impl Into<String>, label: impl Into<SharedString>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
        }
    }
}

impl SearchableListItem for ChoiceItem {
    type Value = String;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn value(&self) -> &Self::Value {
        &self.value
    }
}

pub(super) fn choice_vec(
    pairs: impl IntoIterator<Item = (String, String)>,
) -> SearchableVec<ChoiceItem> {
    SearchableVec::new(
        pairs
            .into_iter()
            .map(|(value, label)| ChoiceItem::new(value, label))
            .collect::<Vec<_>>(),
    )
}

pub(super) fn string_choice_vec(items: &[String]) -> SearchableVec<ChoiceItem> {
    SearchableVec::new(
        items
            .iter()
            .map(|value| ChoiceItem::new(value.clone(), value.clone()))
            .collect::<Vec<_>>(),
    )
}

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

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct QuestionKey(RequestId);

impl PartialOrd for QuestionKey {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for QuestionKey {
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
    received_chunk: bool,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TurnOutcome {
    Done,
    Failed,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct TakeoverState {
    bot_id: BotId,
    thread_id: Option<String>,
    reason: String,
    view_url: String,
    ws_url: Option<String>,
}

enum ThreadStart {
    Choice {
        choice: NewChatChoice,
        retire: Option<TurnSource>,
    },
    Draft(String),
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
            Self::Chief => "Chief".to_string(),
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
            Self::Chief => OpenTarget::Chief {
                thread_id: Some(bots::MAIN_THREAD_ID.to_string()),
            },
            Self::Bot { bot_id, .. } => OpenTarget::Bot {
                bot_id: bot_id.clone(),
                thread_id: Some(bots::MAIN_THREAD_ID.to_string()),
            },
            Self::Agent(name) => OpenTarget::Agent {
                agent: Some(name.clone()),
                thread_id: None,
            },
        }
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

pub(super) enum DeskEvent {
    SyncDocks,
    OpenSettings,
    CloseSettings,
    SyncFeatures,
    OpenDiff,
    OpenPlan,
    ShowChat,
    /// Show `path` as a tab in the center, next to the thread and settings.
    OpenFile(String),
    /// Open `url` in the built-in browser tab.
    OpenPreview(String),
    CloseDialog,
    NotifySuccess(SharedString),
    NotifyError(SharedString),
    SystemNotice(crate::notify::SystemNotice),
}

actions!(
    mancer_desk,
    [ToggleCode, ToggleTerminal, ToggleGit, ResetLayout]
);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DiffSource {
    Review,
    Git,
}

pub(super) struct JobFields {
    pub(super) name: Entity<InputState>,
    pub(super) project: Entity<InputState>,
    pub(super) prompt: Entity<TextareaState>,
    pub(super) time: Entity<TimeFieldState>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum JobKind {
    Daily,
    Weekdays,
    Hourly,
    Every,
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
    pub(super) diff_state: Entity<DiffState>,
    pub(super) diff_synced_sig: u64,
    pub(super) diff_parse_error: Option<String>,
}

/// One thread's plan: the markdown document and the task list.
#[derive(Clone, Debug, Default)]
pub(super) struct ThreadPlan {
    pub title: String,
    pub body: String,
    pub steps: Vec<PlanStep>,
}

/// A clicked `http` or `https` link, waiting for preview or the default browser.
#[derive(Clone, Debug)]
pub(super) struct LinkChoice {
    pub(super) url: String,
    pub(super) position: Point<Pixels>,
}

pub(super) struct Desk {
    composer: Entity<TextareaState>,
    search: Entity<InputState>,
    /// Search box on the Models settings page. This is not the thread filter.
    model_query: Entity<InputState>,
    model_combo: Entity<ComboboxState<SearchableVec<ChoiceItem>>>,
    thinking_combo: Entity<ComboboxState<SearchableVec<ChoiceItem>>>,
    build_combo: Entity<ComboboxState<SearchableVec<ChoiceItem>>>,
    /// Model chosen on the plan tab. Empty follows `model`.
    build_model: String,
    schedule: SchedulePane,
    link: Link,
    scroller: Entity<MessageScrollerState>,
    reply_views: HashMap<usize, Entity<TextViewState>>,
    scroller_target: Option<TurnSource>,
    scroller_sigs: Vec<u64>,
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
    drafts_dirty: bool,
    saving_agents: bool,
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
    /// Reasoning levels for each catalog id. Empty until the server sends them.
    catalog_levels: BTreeMap<String, Vec<String>>,
    pickers_dirty: bool,
    paths: Vec<String>,
    service: ServicePane,
    review: ReviewPane,
    trace_open: bool,
    path_query: Option<String>,
    mention: Option<Mention>,
    slash: Option<Mention>,
    /// The row the arrow keys highlight in the open `/` or `@` list.
    suggest_index: usize,
    /// Row count from the previous list, used to ease the next height change.
    suggest_rows: usize,
    /// How far the list moved, in pixels. Positive means it got shorter.
    suggest_shift: f32,
    /// The list signature that started `suggest_shift`.
    suggest_motion: String,
    suggest_at: Instant,
    /// The token hidden by Escape. The list stays closed until that token changes.
    suggest_dismissed: Option<Mention>,
    suggest_scroll: ScrollHandle,
    commands: HashMap<TurnSource, Vec<SlashCommand>>,
    plans: HashMap<TurnSource, ThreadPlan>,
    usages: HashMap<TurnSource, ContextUsage>,
    /// Markdown view for the open plan document.
    plan_view: Option<(TurnSource, String, Entity<TextViewState>)>,
    lines: Vec<Entry>,
    lua_issues: Vec<String>,
    tools: ToolFace,
    tool_open: Option<usize>,
    open_tool: Option<String>,
    agent_open: Option<(usize, String)>,
    thinking_open: HashSet<usize>,
    approvals: BTreeMap<ApprovalKey, PermissionRequest>,
    deciding: HashSet<RequestId>,
    questions: BTreeMap<QuestionKey, QuestionRequest>,
    answering: HashSet<RequestId>,
    question_input: Entity<InputState>,
    question_input_id: Option<RequestId>,
    runs: HashMap<TurnSource, ActiveRun>,
    turn_outcomes: HashMap<TurnSource, TurnOutcome>,
    window_active: bool,
    opening: bool,
    phase: u8,
    section: Section,
    features: FeatureFlags,
    ask_mode: AskMode,
    rule_pane: RulePane,
    thread_start: Option<ThreadStart>,
    workspace_error: String,
    /// `folder`, `branch`, or `checkout`.
    workspace_mode: String,
    workspace_remote: bool,
    workspace_branch: String,
    workspace_repos: Vec<String>,
    workspace_touched: bool,
    worktree_config: Option<mancer_protocol::WorktreeConfig>,
    worktree_notice: String,
    pane: Pane,
    setup_open: bool,
    setup_focus: FocusHandle,
    /// Full-window image preview target when the user clicks an image in a reply.
    lightbox_image: Option<String>,
    lightbox_focus: FocusHandle,
    /// Choice card shown after the user clicks a link in a reply or plan.
    link_choice: Option<LinkChoice>,
    link_choice_focus: FocusHandle,
    setup_checked: bool,
    setup_saving: bool,
    setup_advance_agents: bool,
    setup_forced: bool,
    setup_step: setup::SetupStep,
    setup_error: String,
    key_present: bool,
    key_choice: String,
    openai_key: Entity<InputState>,
    gateway_url: Entity<InputState>,
    gateway_key: Entity<InputState>,
    code_open: bool,
    terminal_open: bool,
    git_open: bool,
    /// The surface list is open over the desk.
    surface_open: bool,
    diff_source: DiffSource,
    pub(crate) git: GitState,
    tree: FileTree,
    editor: Entity<CodeEditor>,
    terminal: Entity<TerminalView>,
    voice: voice::VoiceState,
    voice_devices: Vec<String>,
    voice_devices_loading: bool,
    voice_devices_task: Option<gpui::Task<()>>,
    voice_task: Option<gpui::Task<()>>,
    pub(crate) guide: Option<crate::guide::GuideShowcase>,
}

impl EventEmitter<DeskEvent> for Desk {}

gpui_kit::assets::icon_assets!(
    ExtraIcons,
    [Clock, Code, FileDiff, GitBranch, MicOff, Pencil]
);

struct MancerAssets;

impl gpui::AssetSource for MancerAssets {
    fn load(&self, path: &str) -> gpui::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        if let Some(bytes) = ExtraIcons.load(path)? {
            return Ok(Some(bytes));
        }
        gpui_kit::assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        let mut items = gpui_kit::assets::Assets.list(path)?;
        items.extend(ExtraIcons.list(path)?);
        Ok(items)
    }
}

pub(crate) fn launch() {
    // WebKit looks for its helper under /usr. Expose the local build there
    // before GPUI starts threads.
    page_host::expose_page_helpers();
    let mut app = gpui_kit::application().with_assets(MancerAssets);
    match crate::image_http::ImageHttpClient::new() {
        Ok(http) => app = app.with_http_client(std::sync::Arc::new(http)),
        Err(error) => eprintln!("mancer: image http client disabled: {error}"),
    }
    app.run(|cx: &mut App| {
        cx.set_app_identity("mancer", "Mancer");
        gpui_kit::init(cx);
        crate::theme::apply_mancer_theme(cx);
        dock::register_all_panels(cx);
        cx.bind_keys(app_key_bindings(cx));
        let (notes_tx, notes_rx) = mpsc::channel();
        let link = Link::start(socket_path(), notes_tx);
        let bounds = Bounds::centered(None, size(px(1100.), px(760.)), cx);
        let desk_holder: std::rc::Rc<std::cell::RefCell<Option<Entity<Desk>>>> =
            std::rc::Rc::new(std::cell::RefCell::new(None));
        let holder_for_window = desk_holder.clone();
        let (window_handle, _workspace) = match gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Mancer".into()),
                    ..Default::default()
                }),
                app_id: Some("mancer".to_string()),
                ..Default::default()
            },
            cx,
            move |window, cx| {
                let desk = cx.new(|cx| Desk::build_for_window(link, window, cx));
                *holder_for_window.borrow_mut() = Some(desk.clone());
                cx.set_global(dock::DeskGlobal(desk.clone()));
                cx.new(|cx| dock::MancerWorkspace::new(desk, window, cx))
            },
        ) {
            Ok(pair) => pair,
            Err(error) => {
                eprintln!("mancer: {error}");
                return;
            }
        };
        let Some(desk) = desk_holder.borrow_mut().take() else {
            return;
        };
        let Some(root_window) = window_handle.downcast::<gpui_kit::base::Root>() else {
            eprintln!("mancer: open_window did not mount Root");
            return;
        };
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let _ = root_window.update(cx, |_, window, cx| {
            bind_suggestion_keys(&desk, cx);
            desk.update(cx, |desk, cx| {
                desk.window_active = window.is_window_active();
                cx.observe_window_activation(window, |desk, window, _cx| {
                    desk.window_active = window.is_window_active();
                })
                .detach();
                let focus = desk.composer.focus_handle(cx);
                focus.focus(window, cx);

                let composer = desk.composer.clone();
                cx.subscribe_in(
                    &composer,
                    window,
                    |desk, composer, event: &InputEvent, window, cx| match event {
                        InputEvent::PressEnter {
                            secondary: false,
                            shift: false,
                        } => {
                            let text = composer.read(cx).value().to_string();
                            desk.send_prompt(text, window, cx);
                        }
                        InputEvent::Change => {
                            let (text, cursor) = {
                                let read = composer.read(cx);
                                (read.value().to_string(), read.cursor())
                            };
                            desk.on_draft(&text, cursor, cx);
                        }
                        _ => {}
                    },
                )
                .detach();

                let search = desk.search.clone();
                cx.subscribe_in(
                    &search,
                    window,
                    |desk, search, event: &InputEvent, _, cx| {
                        if matches!(event, InputEvent::Change) {
                            desk.filter = search.read(cx).value().to_string();
                            cx.notify();
                        }
                    },
                )
                .detach();

                let model_combo = desk.model_combo.clone();
                cx.subscribe(
                    &model_combo,
                    |desk, _, event: &ComboboxEvent<SearchableVec<ChoiceItem>>, cx| {
                        if let ComboboxEvent::Change(values) = event
                            && let Some(model) = values.first().cloned()
                        {
                            desk.choose_model(model);
                            cx.notify();
                        }
                    },
                )
                .detach();

                let thinking_combo = desk.thinking_combo.clone();
                cx.subscribe(
                    &thinking_combo,
                    |desk, _, event: &ComboboxEvent<SearchableVec<ChoiceItem>>, cx| {
                        if let ComboboxEvent::Change(values) = event
                            && let Some(level) = values.first().cloned()
                        {
                            desk.choose_thinking(level);
                            cx.notify();
                        }
                    },
                )
                .detach();

                let build_combo = desk.build_combo.clone();
                cx.subscribe(
                    &build_combo,
                    |desk, _, event: &ComboboxEvent<SearchableVec<ChoiceItem>>, cx| {
                        if let ComboboxEvent::Change(values) = event
                            && let Some(model) = values.first().cloned()
                        {
                            if model == desk.model {
                                desk.build_model.clear();
                            } else {
                                desk.build_model = model;
                            }
                            cx.notify();
                        }
                    },
                )
                .detach();

                let bot_model = desk.bot_builder.fields.model_combo.clone();
                cx.subscribe_in(
                    &bot_model,
                    window,
                    |desk, _, event: &ComboboxEvent<SearchableVec<ChoiceItem>>, window, cx| {
                        if let ComboboxEvent::Change(values) = event {
                            let value = values.first().cloned().unwrap_or_default();
                            desk.on_bot_model_picked(value, window, cx);
                        }
                    },
                )
                .detach();

                let bot_thinking = desk.bot_builder.fields.thinking_combo.clone();
                cx.subscribe(
                    &bot_thinking,
                    |desk, _, event: &ComboboxEvent<SearchableVec<ChoiceItem>>, cx| {
                        if let ComboboxEvent::Change(values) = event {
                            desk.bot_builder.thinking = values.first().cloned().unwrap_or_default();
                            desk.bot_builder.pickers_dirty = true;
                            cx.notify();
                        }
                    },
                )
                .detach();

                let job_time = desk.schedule.job_fields.time.clone();
                cx.subscribe(&job_time, |desk, _, event: &TimeFieldEvent, cx| {
                    let TimeFieldEvent::Change(time) = event;
                    if let Some(form) = desk.schedule.job_form.as_mut() {
                        form.hour = u8::try_from(time.hour()).unwrap_or(8);
                        form.minute = u8::try_from(time.minute()).unwrap_or(0);
                        cx.notify();
                    }
                })
                .detach();

                let editor = desk.editor.clone();
                cx.subscribe(&editor, |desk, _, event: &EditorEvent, cx| {
                    desk.on_editor(event, cx);
                })
                .detach();
                if let Some(tree_state) = desk.tree.state.clone() {
                    cx.subscribe(&tree_state, |desk, _, event: &TreeEvent, cx| {
                        desk.on_tree_event(event, cx);
                    })
                    .detach();
                }
                let terminal = desk.terminal.clone();
                cx.subscribe(&terminal, |desk, terminal, event: &TerminalEvent, cx| {
                    desk.on_terminal(&terminal, event, cx);
                })
                .detach();
            });
        });
        let weak_desk = desk.downgrade();
        cx.spawn(async move |cx| {
            let mut tick = 0u8;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let mut batch = Vec::new();
                while let Ok(note) = notes_rx.try_recv() {
                    batch.push(note);
                }
                tick = tick.wrapping_add(1);
                let pulse = tick.is_multiple_of(20);
                let tool_tick = tick.is_multiple_of(25);
                let focus = crate::instance::focus_pending();
                if batch.is_empty() && !pulse && !tool_tick && !focus {
                    continue;
                }
                let applied = cx.update(|cx| {
                    if focus {
                        raise_open_window(cx);
                    }
                    let window_active = root_window.is_active(cx).unwrap_or(false);
                    weak_desk.update(cx, |desk, cx| {
                        desk.window_active = window_active;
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
                    })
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

fn raise_open_window(cx: &mut App) {
    if cx.windows().is_empty() {
        return;
    }
    for handle in cx.windows() {
        let _ = handle.update(cx, |_, window, _| window.activate_window());
    }
    crate::instance::clear_focus();
    let _ = crate::instance::raise_via_compositor();
}

fn bind_suggestion_keys(desk: &Entity<Desk>, cx: &mut App) {
    let desk = desk.clone();
    cx.intercept_keystrokes(move |event, window, cx| {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let key = event.keystroke.key.as_str();
        if key == "escape" {
            let closed = desk.update(cx, |desk, cx| {
                if desk.link_choice.is_some() {
                    desk.close_link_choice(cx);
                    return true;
                }
                if !desk.surface_open {
                    return false;
                }
                desk.surface_open = false;
                cx.notify();
                true
            });
            if closed {
                cx.stop_propagation();
                return;
            }
        }
        if !matches!(key, "up" | "down" | "enter" | "escape") {
            return;
        }
        let handled = desk.update(cx, |desk, cx| desk.on_suggest_key(key, window, cx));
        if handled {
            cx.stop_propagation();
        }
    })
    .detach();
}

pub(crate) fn app_key_bindings(cx: &gpui::App) -> Vec<KeyBinding> {
    [
        bind_key("secondary-b", Box::new(ToggleCode), None, cx),
        bind_key("secondary-`", Box::new(ToggleTerminal), None, cx),
        bind_key("secondary-shift-g", Box::new(ToggleGit), None, cx),
        bind_key("secondary-s", Box::new(SaveFile), Some("CodeEditor"), cx),
        // Standard CUA and hardware clipboard keys for gpui-kit inputs.
        bind_key("ctrl-insert", Box::new(Copy), Some("Input"), cx),
        bind_key("copy", Box::new(Copy), Some("Input"), cx),
        bind_key("shift-insert", Box::new(Paste), Some("Input"), cx),
        bind_key("paste", Box::new(Paste), Some("Input"), cx),
        bind_key("shift-delete", Box::new(Cut), Some("Input"), cx),
        bind_key("cut", Box::new(Cut), Some("Input"), cx),
        // Read-only selectable views (`TextView`, `Diff`).
        bind_key("ctrl-insert", Box::new(Copy), Some("TextView"), cx),
        bind_key("copy", Box::new(Copy), Some("TextView"), cx),
        bind_key("ctrl-insert", Box::new(Copy), Some("Diff"), cx),
        bind_key("copy", Box::new(Copy), Some("Diff"), cx),
        // Terminal clipboard shortcuts (Ctrl+C remains SIGINT, overriding Root's ctrl-c Copy).
        bind_key("ctrl-c", Box::new(SendInterrupt), Some("Terminal"), cx),
        bind_key("ctrl-shift-c", Box::new(Copy), Some("Terminal"), cx),
        bind_key("ctrl-insert", Box::new(Copy), Some("Terminal"), cx),
        bind_key("copy", Box::new(Copy), Some("Terminal"), cx),
        bind_key("ctrl-shift-v", Box::new(Paste), Some("Terminal"), cx),
        bind_key("shift-insert", Box::new(Paste), Some("Terminal"), cx),
        bind_key("paste", Box::new(Paste), Some("Terminal"), cx),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn bind_key(
    keystrokes: &str,
    action: Box<dyn gpui::Action>,
    context: Option<&str>,
    cx: &gpui::App,
) -> Option<KeyBinding> {
    let context_predicate = context.and_then(|ctx| {
        gpui::KeyBindingContextPredicate::parse(ctx)
            .ok()
            .map(std::rc::Rc::new)
    });
    match KeyBinding::load(keystrokes, action, context_predicate, false, None, cx) {
        Ok(binding) => Some(binding),
        Err(error) => {
            eprintln!("mancer: invalid keybinding {keystrokes}: {error}");
            None
        }
    }
}

fn socket_path() -> PathBuf {
    match std::env::var_os("MANCER_SOCKET") {
        Some(value) => PathBuf::from(value),
        None => default_socket_path(),
    }
}
