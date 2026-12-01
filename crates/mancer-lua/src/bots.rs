use std::path::Path;

use mancer_protocol::{BotVmMode, valid_bot_id, valid_host_folder};

use crate::check::{bounded, optional_text};
use crate::error::LuaError;

const PROMPT_LIMIT: usize = 8 * 1024;
const NAME_LIMIT: usize = 128;
pub(crate) const BOT_CAP: usize = 32;

/// One bot declared with `mancer.bot`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotSpec {
    pub id: String,
    pub name: String,
    pub vm_mode: BotVmMode,
    pub role_prompt: String,
    pub wake_prompt: String,
    pub model: String,
    pub thinking: String,
    pub project: Option<String>,
    pub profile_id: Option<String>,
    pub credentials: Vec<String>,
}

pub(crate) struct BotDraft {
    pub id: String,
    pub name: Option<String>,
    pub vm_mode: String,
    pub role_prompt: Option<String>,
    pub wake_prompt: Option<String>,
    pub model: Option<String>,
    pub thinking: Option<String>,
    pub project: Option<String>,
    pub profile_id: Option<String>,
    pub credentials: Vec<String>,
}

impl BotSpec {
    pub(crate) fn from_draft(draft: BotDraft) -> Result<Self, LuaError> {
        if !valid_bot_id(&draft.id) {
            return Err(LuaError::Message("invalid bot id".to_string()));
        }
        let name = draft.name.unwrap_or_else(|| draft.id.clone());
        bounded(&name, NAME_LIMIT, "bot name")?;
        if name.contains(['\n', '\r']) || name.trim().is_empty() {
            return Err(LuaError::Message("invalid bot name".to_string()));
        }
        let vm_mode = match draft.vm_mode.as_str() {
            "coding" => BotVmMode::Coding,
            "browser" => BotVmMode::Browser,
            "hybrid" => BotVmMode::Hybrid,
            other => {
                return Err(LuaError::Message(format!(
                    "bot vm_mode must be coding, browser, or hybrid, got {other}"
                )));
            }
        };
        let role_prompt = clean_prompt(draft.role_prompt, "bot role_prompt")?;
        let wake_prompt = clean_prompt(draft.wake_prompt, "bot wake_prompt")?;
        let project = match draft.project {
            Some(folder) => {
                let folder = folder.trim().to_string();
                if folder.is_empty() {
                    None
                } else if valid_host_folder(&folder) {
                    Some(folder)
                } else {
                    return Err(LuaError::Message("invalid bot project".to_string()));
                }
            }
            None => None,
        };
        let mut credentials = Vec::new();
        for alias in draft.credentials {
            if !valid_alias(&alias) {
                return Err(LuaError::Message(
                    "invalid bot credential alias".to_string(),
                ));
            }
            if credentials.iter().any(|kept: &String| kept == &alias) {
                return Err(LuaError::Message(
                    "duplicate bot credential alias".to_string(),
                ));
            }
            credentials.push(alias);
        }
        Ok(Self {
            id: draft.id,
            name,
            vm_mode,
            role_prompt,
            wake_prompt,
            model: optional_text(draft.model, NAME_LIMIT, "bot model")?.unwrap_or_default(),
            thinking: optional_text(draft.thinking, NAME_LIMIT, "bot thinking")?
                .unwrap_or_default(),
            project,
            profile_id: optional_text(draft.profile_id, NAME_LIMIT, "bot profile_id")?,
            credentials,
        })
    }
}

pub(crate) fn is_bot_source(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "lua")
        && path
            .parent()
            .and_then(|parent| parent.file_name())
            .is_some_and(|name| name == "bots")
}

fn clean_prompt(value: Option<String>, label: &str) -> Result<String, LuaError> {
    let Some(value) = value else {
        return Ok(String::new());
    };
    bounded(&value, PROMPT_LIMIT, label)?;
    Ok(value.trim().to_string())
}

fn valid_alias(alias: &str) -> bool {
    (1..=64).contains(&alias.len())
        && alias
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | ':' | '-'))
}
