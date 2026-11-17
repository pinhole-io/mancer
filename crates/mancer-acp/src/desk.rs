//! Thread, model, and thinking calls on an ACP connection.
//!
//! Harn returns these on `session/list`, `session/load`, `session/new`,
//! and `session/set_config_option`.

use agent_client_protocol::v1::schema::{
    SessionConfigKind, SessionConfigOption, SessionConfigSelectOptions,
};
use std::sync::mpsc::Sender;

use crate::{AgentUpdate, UpdateKind};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AcpThread {
    pub id: String,
    pub preview: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AcpLine {
    pub role: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AcpOpened {
    pub id: String,
    pub preview: String,
    pub updated_at: String,
    pub model: String,
    pub thinking: String,
    pub levels: Vec<String>,
    pub lines: Vec<AcpLine>,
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
    Open(Option<String>),
    Models,
    Model(String),
    Thinking(String),
    Delete(String),
}

pub(crate) enum DeskOut {
    Threads(Vec<AcpThread>),
    Opened(AcpOpened),
    Models(AcpModels),
    Levels(Vec<String>),
    MaybeOpened(Option<AcpOpened>),
}

pub(crate) struct DeskJob {
    pub op: DeskOp,
    pub done: Sender<Result<DeskOut, crate::AcpError>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Picker {
    pub model: String,
    pub thinking: String,
    pub models: Vec<String>,
    pub levels: Vec<String>,
}

pub(crate) fn picker(options: &[SessionConfigOption]) -> Picker {
    let mut picked = Picker {
        model: String::new(),
        thinking: String::new(),
        models: Vec::new(),
        levels: Vec::new(),
    };
    for option in options {
        let SessionConfigKind::Select(select) = &option.kind else {
            continue;
        };
        let values = select_ids(&select.options);
        match option.id.0.as_ref() {
            "model" => {
                picked.model = select.current_value.0.to_string();
                picked.models = values;
            }
            "thinking" => {
                picked.thinking = select.current_value.0.to_string();
                picked.levels = values;
            }
            _ => {}
        }
    }
    picked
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

pub(crate) fn opened_from(
    id: &str,
    preview: &str,
    updated_at: &str,
    options: &[SessionConfigOption],
    lines: Vec<AcpLine>,
) -> AcpOpened {
    let picked = picker(options);
    let preview = if preview.is_empty() {
        lines
            .iter()
            .find(|line| line.role == "user" && !line.text.is_empty())
            .map(|line| clip_preview(&line.text))
            .unwrap_or_else(|| "New thread".to_string())
    } else {
        preview.to_string()
    };
    AcpOpened {
        id: id.to_string(),
        preview,
        updated_at: updated_at.to_string(),
        model: picked.model,
        thinking: picked.thinking,
        levels: picked.levels,
        lines,
    }
}

pub(crate) fn lines_from(updates: &[AgentUpdate]) -> Vec<AcpLine> {
    let mut lines: Vec<AcpLine> = Vec::new();
    for update in updates {
        let role = match update.kind {
            UpdateKind::Assistant => "assistant",
            UpdateKind::Thinking => "thinking",
            UpdateKind::ToolCall => "tool",
            UpdateKind::User => "user",
            UpdateKind::Plan | UpdateKind::Other => continue,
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
mod tests {
    use super::*;
    use agent_client_protocol::v1::schema::{SessionConfigOption, SessionConfigSelectOption};

    #[test]
    fn a_model_option_fills_the_picker() {
        let options = vec![
            SessionConfigOption::select(
                "model",
                "Model",
                "openai:gpt-6-luna",
                vec![
                    SessionConfigSelectOption::new("openai:gpt-6-luna", "luna"),
                    SessionConfigSelectOption::new("openai:gpt-6-terra", "terra"),
                ],
            ),
            SessionConfigOption::select(
                "thinking",
                "Thinking",
                "low",
                vec![
                    SessionConfigSelectOption::new("none", "none"),
                    SessionConfigSelectOption::new("low", "low"),
                ],
            ),
        ];
        let picked = picker(&options);
        assert_eq!(picked.model, "openai:gpt-6-luna");
        assert_eq!(picked.models.len(), 2);
        assert_eq!(picked.thinking, "low");
        assert_eq!(picked.levels, vec!["none".to_string(), "low".to_string()]);
    }

    #[test]
    fn chunks_of_one_reply_join() {
        let updates = vec![
            AgentUpdate::text(UpdateKind::User, "hi".to_string()),
            AgentUpdate::text(UpdateKind::Assistant, "hel".to_string()),
            AgentUpdate::text(UpdateKind::Assistant, "lo".to_string()),
        ];
        let lines = lines_from(&updates);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[1].text, "hello");
    }
}
