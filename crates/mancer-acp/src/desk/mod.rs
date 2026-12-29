//! Thread, model, and thinking calls on an ACP connection.
//!
//! Harn returns these on `session/list`, `session/load`, `session/new`,
//! and `session/set_config_option`.

use agent_client_protocol::v1::schema::{
    SessionConfigKind, SessionConfigOption, SessionConfigOptionCategory, SessionConfigSelectOptions,
};
use std::sync::mpsc::Sender;
use tokio::sync::oneshot;

use crate::{AgentUpdate, UpdateKind};

pub use mancer_protocol::{
    MEMORY_CLOSE, MEMORY_OPEN, SYSTEM_CLOSE, SYSTEM_OPEN, strip_memory, strip_system, wrap_system,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AcpThread {
    pub id: String,
    pub preview: String,
    pub updated_at: String,
    pub folder: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AcpLine {
    pub role: String,
    pub text: String,
}

/// One slash command from `available_commands_update`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AcpCommand {
    pub name: String,
    pub description: String,
    /// Hint from unstructured command input. Empty when the agent sent none.
    pub hint: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AcpOpened {
    pub id: String,
    pub preview: String,
    pub updated_at: String,
    pub model: String,
    pub thinking: String,
    pub levels: Vec<String>,
    pub models: Vec<String>,
    pub folder: String,
    pub lines: Vec<AcpLine>,
    pub commands: Vec<AcpCommand>,
    /// Latest plan from a `plan` session update. Empty when the load sent none.
    pub plan: Vec<mancer_protocol::PlanStep>,
    /// Title kept from the newest plan document in the load.
    pub plan_title: String,
    /// Markdown kept from the newest plan document in the load.
    pub plan_body: String,
    /// Latest context window usage from a `usage_update` session update.
    pub usage: Option<mancer_protocol::ContextUsage>,
}

/// One plan restored from a session load.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct AcpPlan {
    pub steps: Vec<mancer_protocol::PlanStep>,
    pub title: String,
    pub body: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AcpModels {
    pub current: String,
    pub thinking: String,
    pub models: Vec<String>,
    pub levels: Vec<String>,
}

pub(crate) enum DeskOp {
    Threads,
    Open {
        id: Option<String>,
        folder: std::path::PathBuf,
    },
    Ensure,
    Models,
    Model(String),
    Thinking(String),
    Delete(String),
}

pub(crate) enum DeskOut {
    Threads(Vec<AcpThread>),
    Opened(AcpOpened),
    Thread(String),
    Models(AcpModels),
    Levels,
    MaybeOpened(Option<AcpOpened>),
}

pub(crate) enum DeskReply {
    Sync(Sender<Result<DeskOut, crate::AcpError>>),
    Async(oneshot::Sender<Result<DeskOut, crate::AcpError>>),
}

impl DeskReply {
    pub(crate) fn send(self, result: Result<DeskOut, crate::AcpError>) {
        match self {
            Self::Sync(tx) => {
                let _ = tx.send(result);
            }
            Self::Async(tx) => {
                let _ = tx.send(result);
            }
        }
    }
}

pub(crate) struct DeskJob {
    pub op: DeskOp,
    pub done: DeskReply,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Picker {
    pub model: String,
    pub model_id: String,
    pub thinking: String,
    pub thinking_id: String,
    pub models: Vec<String>,
    pub levels: Vec<String>,
}

pub(crate) fn picker(options: &[SessionConfigOption]) -> Picker {
    let mut picked = Picker {
        model: String::new(),
        model_id: String::new(),
        thinking: String::new(),
        thinking_id: String::new(),
        models: Vec::new(),
        levels: Vec::new(),
    };
    if let Some(option) = model_select(options) {
        picked.model = option.current.clone();
        picked.model_id = option.id;
        picked.models = option.values;
    }
    if let Some(option) = thinking_select(options) {
        picked.thinking = option.current;
        picked.thinking_id = option.id;
        picked.levels = option.values;
    }
    picked
}

/// A mode that decides alone, and the value that makes the agent ask the client.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ModePin {
    /// Config option id. The usual id is `mode`.
    pub id: String,
    /// Value for `session/set_config_option`.
    pub value: String,
}

/// The mode change that makes the agent ask the client.
///
/// `None` when the current mode already asks, or when the ask value is absent.
pub(crate) fn mode_pin(options: &[SessionConfigOption]) -> Option<ModePin> {
    let view = mode_select(options)?;
    let value = ask_value(&view.current)?;
    if !view.values.iter().any(|item| item == value) {
        return None;
    }
    Some(ModePin {
        id: view.id,
        value: value.to_string(),
    })
}

/// Claude and Codex ids that decide without `session/request_permission`.
fn ask_value(current: &str) -> Option<&'static str> {
    match current {
        "auto" | "bypassPermissions" | "dontAsk" => Some("default"),
        "agent" | "agent-full-access" => Some("workspace-write"),
        _ => None,
    }
}

struct SelectView {
    id: String,
    current: String,
    values: Vec<String>,
}

fn mode_select(options: &[SessionConfigOption]) -> Option<SelectView> {
    let mut by_id = None;
    for option in options {
        let Some(view) = select_of(option) else {
            continue;
        };
        if option.category == Some(SessionConfigOptionCategory::Mode) {
            return Some(view);
        }
        if by_id.is_none() && option.id.0.as_ref() == "mode" {
            by_id = Some(view);
        }
    }
    by_id
}

fn model_select(options: &[SessionConfigOption]) -> Option<SelectView> {
    let mut by_id = None;
    for option in options {
        let Some(view) = select_of(option) else {
            continue;
        };
        if option.category == Some(SessionConfigOptionCategory::Model) {
            return Some(view);
        }
        if by_id.is_none() && option.id.0.as_ref() == "model" {
            by_id = Some(view);
        }
    }
    by_id
}

fn thinking_select(options: &[SessionConfigOption]) -> Option<SelectView> {
    let mut by_id = None;
    for option in options {
        let Some(view) = select_of(option) else {
            continue;
        };
        if option.category == Some(SessionConfigOptionCategory::ThoughtLevel) {
            return Some(view);
        }
        if by_id.is_none() && effort_id(option.id.0.as_ref()) {
            by_id = Some(view);
        }
    }
    by_id
}

fn effort_id(id: &str) -> bool {
    matches!(
        id,
        "effort" | "thinking" | "thought_level" | "reasoning_effort"
    )
}

fn select_of(option: &SessionConfigOption) -> Option<SelectView> {
    let SessionConfigKind::Select(select) = &option.kind else {
        return None;
    };
    Some(SelectView {
        id: option.id.0.to_string(),
        current: select.current_value.0.to_string(),
        values: select_ids(&select.options),
    })
}

fn select_ids(options: &SessionConfigSelectOptions) -> Vec<String> {
    match options {
        SessionConfigSelectOptions::Ungrouped(options) => options
            .iter()
            .map(|option| option.value.0.to_string())
            .collect(),
        SessionConfigSelectOptions::Grouped(groups) => groups
            .iter()
            .flat_map(|group| group.options.iter())
            .map(|option| option.value.0.to_string())
            .collect(),
        _ => Vec::new(),
    }
}

/// Captured session state assembled when opening or loading a thread.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct OpenedState {
    pub lines: Vec<AcpLine>,
    pub commands: Vec<AcpCommand>,
    pub plan: AcpPlan,
    pub usage: Option<mancer_protocol::ContextUsage>,
}

pub(crate) fn opened_from(
    id: &str,
    preview: &str,
    updated_at: &str,
    options: &[SessionConfigOption],
    folder: &str,
    state: OpenedState,
) -> AcpOpened {
    let picked = picker(options);
    let preview = if preview.is_empty() {
        state
            .lines
            .iter()
            .find(|line| line.role == "user" && !line.text.is_empty())
            .map(|line| clip_preview(&line.text))
            .unwrap_or_else(|| "New thread".to_string())
    } else {
        let stripped = strip_memory(&strip_system(preview));
        if stripped.is_empty() {
            "New thread".to_string()
        } else {
            stripped
        }
    };
    AcpOpened {
        id: id.to_string(),
        preview,
        updated_at: updated_at.to_string(),
        model: picked.model,
        thinking: picked.thinking,
        levels: picked.levels,
        models: picked.models,
        folder: folder.to_string(),
        lines: state.lines,
        commands: state.commands,
        plan: state.plan.steps,
        plan_title: state.plan.title,
        plan_body: state.plan.body,
        usage: state.usage,
    }
}

/// The last non-empty context window usage in a captured load.
pub(crate) fn usage_from(updates: &[AgentUpdate]) -> Option<mancer_protocol::ContextUsage> {
    updates
        .iter()
        .rev()
        .filter_map(|update| update.usage)
        .find(|usage| usage.size > 0)
}

/// The last plan in a captured load.
///
/// An empty plan update with both replace flags false clears the list and the
/// document. `replace_body` stores the document, including an empty one.
/// `replace_steps` stores the to-do list, including an empty one.
pub(crate) fn plan_from(updates: &[AgentUpdate]) -> AcpPlan {
    let mut found = AcpPlan::default();
    for update in updates {
        let carries = update.kind == UpdateKind::Plan
            || !update.plan_body.is_empty()
            || update.replace_body
            || update.replace_steps;
        if !carries {
            continue;
        }
        let clear_all = update.kind == UpdateKind::Plan
            && update.plan.is_empty()
            && update.plan_body.is_empty()
            && !update.replace_body
            && !update.replace_steps;
        if clear_all {
            found = AcpPlan::default();
            continue;
        }
        if update.replace_steps || !update.plan.is_empty() {
            found.steps = update.plan.clone();
        }
        if update.replace_body || !update.plan_body.is_empty() {
            found.title = update.plan_title.clone();
            found.body = update.plan_body.clone();
        }
        if found.steps.is_empty() && found.body.is_empty() {
            found = AcpPlan::default();
        }
    }
    found
}

pub(crate) fn lines_from(updates: &[AgentUpdate]) -> Vec<AcpLine> {
    let mut lines: Vec<AcpLine> = Vec::new();
    for update in updates {
        let role = match update.kind {
            UpdateKind::Assistant => "assistant",
            UpdateKind::Thinking => "thinking",
            UpdateKind::ToolCall => "tool",
            UpdateKind::User => "user",
            UpdateKind::Plan | UpdateKind::Usage | UpdateKind::Other => continue,
        };
        if update.text.is_empty() && role != "tool" {
            continue;
        }
        let text = if role == "tool" && update.text.is_empty() {
            "tool".to_string()
        } else {
            update.text.clone()
        };
        if let Some(last) = lines.last_mut()
            && last.role == role
            && role != "tool"
        {
            last.text.push_str(&text);
            continue;
        }
        lines.push(AcpLine {
            role: role.to_string(),
            text,
        });
    }
    for line in &mut lines {
        if line.role == "user" {
            line.text = strip_memory(&strip_system(&line.text));
        }
    }
    lines
}

fn clip_preview(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars().take(80) {
        if ch == '\n' {
            break;
        }
        out.push(ch);
    }
    if out.is_empty() {
        "New thread".to_string()
    } else {
        out
    }
}

#[cfg(test)]
mod tests;
