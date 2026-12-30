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

mod desk_asset;
mod launch_bind;

pub(super) use desk_asset::{Desk, LinkChoice, ReviewPane, ThreadPlan};
#[cfg(test)]
pub(crate) use launch_bind::app_key_bindings;
pub(crate) use launch_bind::launch;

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

#[derive(Clone, Debug, PartialEq, Eq)]
enum TurnOutcome {
    Done,
    /// The thread log does not store turn errors, so the desk keeps the message.
    Failed(SharedString),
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

gpui_kit::assets::icon_assets!(
    ExtraIcons,
    [
        Archive,
        Clock,
        Code,
        Database,
        FileBraces,
        FileCode,
        FileCog,
        FileDiff,
        FileImage,
        FileLock,
        FileTerminal,
        FolderGit,
        GitBranch,
        MicOff,
        Pencil,
    ]
);
