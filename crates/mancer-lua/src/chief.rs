use crate::check::{bounded, optional_text};
use crate::error::LuaError;

/// Tool names the Chief desk can register.
pub const CHIEF_TOOLS: &[&str] = &[
    "bots_list",
    "bots_status",
    "bots_create",
    "bots_delegate",
    "bots_wake",
    "bots_pause",
    "agents_list",
    "sessions_list",
    "sessions_delegate",
    "automations_list",
    "automations_save",
    "automations_pause",
    "automations_resume",
    "services_list",
    "services_start",
    "services_stop",
    "services_restart",
    "reviews_list",
    "reviews_diff",
    "plans_read",
    "plans_save",
    "research",
    "ideas_start",
    "ideas_read",
    "ideas_expand",
    "ideas_followups",
    "ideas_outcome",
    "ideas_topics_list",
    "ideas_topics_save",
];

pub const DEFAULT_MAX_ROUNDS: u32 = 16;
const SYSTEM_LIMIT: usize = 16 * 1024;
const NAME_LIMIT: usize = 128;

/// How `mancer.chief` combines its system text with the built-in Chief prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SystemMode {
    #[default]
    Append,
    Replace,
}

/// Chief defaults from `mancer.chief`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChiefSpec {
    pub system: Option<String>,
    pub system_mode: SystemMode,
    pub model: Option<String>,
    pub thinking: Option<String>,
    pub max_rounds: u32,
    pub tools: Option<Vec<String>>,
}

impl Default for ChiefSpec {
    fn default() -> Self {
        Self {
            system: None,
            system_mode: SystemMode::Append,
            model: None,
            thinking: None,
            max_rounds: DEFAULT_MAX_ROUNDS,
            tools: None,
        }
    }
}

pub(crate) struct ChiefDraft {
    pub system: Option<String>,
    pub system_mode: Option<String>,
    pub model: Option<String>,
    pub thinking: Option<String>,
    pub max_rounds: Option<u32>,
    pub tools: Option<Vec<String>>,
}

impl ChiefSpec {
    pub(crate) fn from_draft(draft: ChiefDraft) -> Result<Self, LuaError> {
        let system = match draft.system {
            Some(value) => {
                let value = value.trim().to_string();
                if value.is_empty() {
                    None
                } else {
                    bounded(&value, SYSTEM_LIMIT, "chief system")?;
                    Some(value)
                }
            }
            None => None,
        };
        let system_mode = match draft.system_mode.as_deref() {
            None => SystemMode::Append,
            Some("append") => SystemMode::Append,
            Some("replace") => SystemMode::Replace,
            Some(other) => {
                return Err(LuaError::Message(format!(
                    "chief system_mode must be append or replace, got {other}"
                )));
            }
        };
        let max_rounds = match draft.max_rounds {
            None => DEFAULT_MAX_ROUNDS,
            Some(value) => value.clamp(1, 64),
        };
        let tools = match draft.tools {
            None => None,
            Some(names) => Some(checked_tools(names)?),
        };
        Ok(Self {
            system,
            system_mode,
            model: optional_text(draft.model, NAME_LIMIT, "chief model")?,
            thinking: optional_text(draft.thinking, NAME_LIMIT, "chief thinking")?,
            max_rounds,
            tools,
        })
    }
}

fn checked_tools(names: Vec<String>) -> Result<Vec<String>, LuaError> {
    let mut tools = Vec::new();
    for name in names {
        if !CHIEF_TOOLS.contains(&name.as_str()) {
            return Err(LuaError::Message(format!("unknown chief tool {name}")));
        }
        if tools.iter().any(|kept: &String| kept == &name) {
            return Err(LuaError::Message(format!("duplicate chief tool {name}")));
        }
        tools.push(name);
    }
    Ok(tools)
}
