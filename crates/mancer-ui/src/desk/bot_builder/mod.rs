//! Bot Builder tab in Settings (`bot/save` and `bot/delete`).

use crate::control::button;
use std::collections::BTreeMap;

use gpui::{Context, Entity, SharedString, Window, div, prelude::*, px};
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{ButtonGroup, ButtonVariants as _};
use gpui_kit::component::combobox::{Combobox, ComboboxState};
use gpui_kit::component::form::{Field, v_form};
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::searchable_list::SearchableVec;
use gpui_kit::component::{
    ActiveTheme as _, IconName, Selectable as _, Sizable as _, StyledExt as _, h_flex,
};
use mancer_protocol::{
    BotConfig, BotId, BotSummary, BotVmMode, TurnSource, valid_bot_id, valid_host_folder,
};

use super::bots::{presence_short, vm_mode_badge};
use super::pane::menu_hits;
use super::settings::{Pane, Section};
use super::{ChoiceItem, Desk, DeskEvent, choice_vec};

mod bot;
mod view_choice;

pub(super) use view_choice::{filtered_model_choices, thinking_choices, view};

const FALLBACK_THINKING: &[&str] = &["none", "minimal", "low", "medium", "high", "xhigh", "max"];

pub(super) struct BotBuilderFields {
    pub(super) id: Entity<InputState>,
    pub(super) name: Entity<InputState>,
    pub(super) role_prompt: Entity<TextareaState>,
    pub(super) profile_id: Entity<InputState>,
    pub(super) credential_aliases: Entity<InputState>,
    pub(super) project: Entity<InputState>,
    pub(super) model_combo: Entity<ComboboxState<SearchableVec<ChoiceItem>>>,
    pub(super) thinking_combo: Entity<ComboboxState<SearchableVec<ChoiceItem>>>,
}

pub(super) struct BotBuilderPane {
    pub(super) fields: BotBuilderFields,
    pub(super) selected_id: Option<BotId>,
    pub(super) vm_mode: BotVmMode,
    pub(super) model: String,
    pub(super) thinking: String,
    pub(super) models: Vec<String>,
    pub(super) catalog_levels: BTreeMap<String, Vec<String>>,
    pub(super) error: String,
    pub(super) saved_note: String,
    pub(super) fields_dirty: bool,
    pub(super) pickers_dirty: bool,
    pub(super) pending_project: Option<String>,
}

impl BotBuilderPane {
    pub(super) fn new(fields: BotBuilderFields) -> Self {
        Self {
            fields,
            selected_id: None,
            vm_mode: BotVmMode::Coding,
            model: String::new(),
            thinking: String::new(),
            models: Vec::new(),
            catalog_levels: BTreeMap::new(),
            error: String::new(),
            saved_note: String::new(),
            fields_dirty: false,
            pickers_dirty: true,
            pending_project: None,
        }
    }
}

pub(super) struct RawBotDraft<'a> {
    pub(super) id: &'a str,
    pub(super) name: &'a str,
    pub(super) role_prompt: &'a str,
    pub(super) vm_mode: BotVmMode,
    pub(super) model: &'a str,
    pub(super) thinking: &'a str,
    pub(super) profile_id: &'a str,
    pub(super) credential_aliases: &'a str,
    pub(super) project: &'a str,
}

pub(super) fn parse_credential_aliases(raw: &str) -> Vec<String> {
    let mut aliases = Vec::new();
    for part in raw.split(',') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !aliases.iter().any(|existing: &String| existing == trimmed) {
            aliases.push(trimmed.to_string());
        }
    }
    aliases
}

pub(super) fn format_credential_aliases(aliases: &[String]) -> String {
    aliases.join(", ")
}

pub(super) fn validate_bot_draft(raw: RawBotDraft<'_>) -> Result<BotConfig, String> {
    let id_text = raw.id.trim();
    if !valid_bot_id(id_text) {
        return Err(
            "invalid bot id (use 1–32 chars of a-z, 0-9, and -, excluding chief/owner/mine)"
                .to_string(),
        );
    }
    let id = BotId::new(id_text).map_err(|error| error.to_string())?;
    let name_trimmed = raw.name.trim();
    let name = if name_trimmed.is_empty() {
        id_text.to_string()
    } else {
        name_trimmed.to_string()
    };
    let project_trimmed = raw.project.trim();
    let project = if project_trimmed.is_empty() {
        None
    } else {
        if !valid_host_folder(project_trimmed) {
            return Err("project path must be an absolute directory path without '..'".to_string());
        }
        Some(project_trimmed.to_string())
    };
    let profile_trimmed = raw.profile_id.trim();
    let profile_id = (!profile_trimmed.is_empty()).then(|| profile_trimmed.to_string());

    Ok(BotConfig {
        id,
        name,
        role_prompt: raw.role_prompt.trim().to_string(),
        vm_mode: raw.vm_mode,
        model: raw.model.trim().to_string(),
        thinking: raw.thinking.trim().to_string(),
        profile_id,
        credential_aliases: parse_credential_aliases(raw.credential_aliases),
        project,
    })
}

#[cfg(test)]
mod tests;
