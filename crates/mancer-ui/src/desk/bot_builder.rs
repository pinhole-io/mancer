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

pub(super) fn view(
    cx: &mut Context<Desk>,
    bots: &[BotSummary],
    builder: &BotBuilderPane,
) -> impl IntoElement + use<> {
    let mut roster = div()
        .id("settings-bots-list")
        .w(px(210.))
        .flex_shrink_0()
        .h_full()
        .border_r_1()
        .border_color(cx.theme().border)
        .p_2()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            button("bot-builder-new")
                .label("New bot")
                .icon(IconName::Plus)
                .small()
                .outline()
                .w_full()
                .on_click(cx.listener(|desk, _, window, cx| {
                    desk.reset_bot_builder(window, cx);
                    cx.notify();
                })),
        );

    if bots.is_empty() {
        roster = roster.child(
            div()
                .px_2()
                .py_1()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("No saved bots."),
        );
    }
    for bot in bots {
        let bot_id = bot.config.id.clone();
        let selected = builder.selected_id.as_ref() == Some(&bot_id);
        let label: SharedString = if bot.config.name.is_empty() {
            bot_id.as_str().to_string().into()
        } else {
            format!(
                "{} ({})",
                bot.config.name,
                vm_mode_badge(bot.config.vm_mode)
            )
            .into()
        };
        let state: SharedString = presence_short(&bot.presence).into();
        roster = roster.child(
            ListItem::new(SharedString::from(format!("settings-bot-row-{bot_id}")))
                .cursor_pointer()
                .selected(selected)
                .on_click(cx.listener(move |desk, _, window, cx| {
                    desk.select_bot_in_builder(&bot_id, window, cx);
                    cx.notify();
                }))
                .child(
                    h_flex()
                        .w_full()
                        .justify_between()
                        .gap_1()
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .text_xs()
                                .truncate()
                                .child(label),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(state),
                        ),
                ),
        );
    }

    let heading = if let Some(bot_id) = &builder.selected_id {
        format!("Edit bot ({bot_id})")
    } else {
        "Create bot".to_string()
    };

    let mut page = div()
        .id("settings-bots-form")
        .flex_1()
        .min_w(px(0.))
        .h_full()
        .overflow_y_scroll()
        .p_4()
        .flex()
        .flex_col()
        .gap_3()
        .child(
            div()
                .text_sm()
                .font_semibold()
                .text_color(cx.theme().foreground)
                .child(heading),
        )
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(
                    "Bots run in isolated VMs with optional host project mounts and vault credential aliases.",
                ),
        );

    if !builder.error.is_empty() {
        page = page.child(Alert::error("bot-builder-error", builder.error.clone()));
    }
    if !builder.saved_note.is_empty() {
        page = page.child(Alert::info("bot-builder-note", builder.saved_note.clone()));
    }

    let form = v_form()
        .columns(2)
        .small()
        .child(
            Field::new()
                .label("Bot ID")
                .child(crate::clipboard::primary_input(
                    builder.fields.id.clone(),
                    Input::new(&builder.fields.id).small(),
                )),
        )
        .child(
            Field::new()
                .label("Name")
                .child(crate::clipboard::primary_input(
                    builder.fields.name.clone(),
                    Input::new(&builder.fields.name).small(),
                )),
        )
        .child(
            Field::new()
                .col_span(2)
                .label("VM mode")
                .child(vm_mode_selector(cx, builder.vm_mode)),
        )
        .child(Field::new().col_span(2).label("Role prompt").child(
            crate::clipboard::primary_input(
                builder.fields.role_prompt.clone(),
                Textarea::new(&builder.fields.role_prompt).small(),
            ),
        ))
        .child(
            Field::new().label("Model").child(
                Combobox::new(&builder.fields.model_combo)
                    .small()
                    .search_placeholder("Search models...")
                    .menu_width(px(super::pane::MODEL_MENU_WIDTH))
                    .w_full()
                    .footer({
                        let desk = cx.entity();
                        move |_, cx| {
                            super::pane::manage_models_link("manage-bot-models", desk.clone(), cx)
                        }
                    }),
            ),
        )
        .child(
            Field::new().label("Thinking").child(
                Combobox::new(&builder.fields.thinking_combo)
                    .small()
                    .w_full(),
            ),
        )
        .child(
            Field::new()
                .label("Profile ID")
                .child(crate::clipboard::primary_input(
                    builder.fields.profile_id.clone(),
                    Input::new(&builder.fields.profile_id).small(),
                )),
        )
        .child(
            Field::new()
                .label("Credential aliases (comma-separated)")
                .child(crate::clipboard::primary_input(
                    builder.fields.credential_aliases.clone(),
                    Input::new(&builder.fields.credential_aliases).small(),
                )),
        )
        .child(
            Field::new()
                .col_span(2)
                .label("Host project path (optional)")
                .child(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .child(
                            crate::clipboard::primary_input(
                                builder.fields.project.clone(),
                                Input::new(&builder.fields.project).small(),
                            )
                            .flex_1()
                            .min_w(px(0.)),
                        )
                        .child(
                            button("bot-project-browse")
                                .label("Browse")
                                .small()
                                .outline()
                                .on_click(cx.listener(|desk, _, _, cx| {
                                    desk.pick_bot_project(cx);
                                })),
                        ),
                ),
        );

    let mut actions =
        h_flex()
            .pt_1()
            .gap_2()
            .child(
                button("bot-save")
                    .label("Save Bot")
                    .primary()
                    .on_click(cx.listener(|desk, _, _, cx| {
                        desk.save_bot_from_builder(cx);
                        cx.notify();
                    })),
            );

    if let Some(selected_id) = builder.selected_id.clone() {
        let open_id = selected_id.clone();
        actions = actions
            .child(
                button("bot-open-chat")
                    .label("Open Chat")
                    .outline()
                    .on_click(cx.listener(move |desk, _, _, cx| {
                        desk.open_bot(open_id.clone());
                        cx.notify();
                    })),
            )
            .child(
                button("bot-delete")
                    .label("Delete Bot")
                    .danger()
                    .on_click(cx.listener(move |desk, _, _, cx| {
                        desk.delete_bot_from_builder(selected_id.clone());
                        cx.notify();
                    })),
            );
    }

    page = page.child(form).child(actions);

    div()
        .flex_1()
        .min_w(px(0.))
        .min_h(px(0.))
        .h_full()
        .flex()
        .flex_row()
        .child(roster)
        .child(page)
}

fn vm_mode_selector(cx: &mut Context<Desk>, active: BotVmMode) -> impl IntoElement + use<> {
    ButtonGroup::new("bot-vm-mode")
        .small()
        .outline()
        .child(
            button("vm-coding")
                .label("Coding (code)")
                .selected(active == BotVmMode::Coding),
        )
        .child(
            button("vm-browser")
                .label("Browser (browser)")
                .selected(active == BotVmMode::Browser),
        )
        .child(
            button("vm-hybrid")
                .label("Hybrid (hybrid)")
                .selected(active == BotVmMode::Hybrid),
        )
        .on_click(cx.listener(|desk, clicks: &Vec<usize>, _, cx| {
            if let Some(index) = clicks.first().copied() {
                desk.bot_builder.vm_mode = match index {
                    1 => BotVmMode::Browser,
                    2 => BotVmMode::Hybrid,
                    _ => BotVmMode::Coding,
                };
                cx.notify();
            }
        }))
}

pub(super) fn filtered_model_choices(
    models: &[String],
    selected: &str,
    query: &str,
) -> Vec<(String, String)> {
    let mut names = models.to_vec();
    if !selected.is_empty() && !names.iter().any(|model| model == selected) {
        names.insert(0, selected.to_string());
    }
    let mut rows = Vec::new();
    let needle = query.trim().to_ascii_lowercase();
    if needle.is_empty() || "default".contains(&needle) {
        rows.push((String::new(), "Default".to_string()));
    }
    for model in menu_hits(&names, query) {
        rows.push((model.clone(), model));
    }
    rows
}

pub(super) fn thinking_choices(levels: &[String], _selected: &str) -> Vec<(String, String)> {
    let levels = if levels.is_empty() {
        FALLBACK_THINKING
            .iter()
            .map(|level| (*level).to_string())
            .collect::<Vec<_>>()
    } else {
        levels.to_vec()
    };
    let mut rows = vec![(String::new(), "Default".to_string())];
    for level in levels {
        rows.push((level.clone(), level));
    }
    rows
}

fn thinking_levels(builder: &BotBuilderPane) -> Vec<String> {
    builder
        .catalog_levels
        .get(&builder.model)
        .filter(|levels| !levels.is_empty())
        .cloned()
        .unwrap_or_else(|| {
            FALLBACK_THINKING
                .iter()
                .map(|level| (*level).to_string())
                .collect()
        })
}

impl Desk {
    pub(super) fn sync_bot_builder_states(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(project) = self.bot_builder.pending_project.take() {
            self.bot_builder
                .fields
                .project
                .update(cx, |s, cx| s.set_value(project, window, cx));
        }
        if self.bot_builder.fields_dirty {
            self.bot_builder.fields_dirty = false;
            self.bot_builder
                .fields
                .id
                .update(cx, |s, cx| s.set_value("", window, cx));
            self.bot_builder
                .fields
                .name
                .update(cx, |s, cx| s.set_value("", window, cx));
            self.bot_builder
                .fields
                .role_prompt
                .update(cx, |s, cx| s.set_value("", window, cx));
            self.bot_builder
                .fields
                .profile_id
                .update(cx, |s, cx| s.set_value("", window, cx));
            self.bot_builder
                .fields
                .credential_aliases
                .update(cx, |s, cx| s.set_value("", window, cx));
            self.bot_builder
                .fields
                .project
                .update(cx, |s, cx| s.set_value("", window, cx));
        }
        if self.bot_builder.pickers_dirty {
            self.bot_builder.pickers_dirty = false;
            let reject_thinking = self
                .bot_builder
                .catalog_levels
                .get(&self.bot_builder.model)
                .is_some_and(|levels| {
                    !levels.is_empty()
                        && !self.bot_builder.thinking.is_empty()
                        && !levels
                            .iter()
                            .any(|level| level == &self.bot_builder.thinking)
                });
            if reject_thinking {
                self.bot_builder.thinking.clear();
            }
            let allowed = super::pane::listed_models(
                &self.bot_builder.models,
                &crate::prefs::current().picker_models,
            );
            let model_source = super::pane::compatible_models(
                &allowed,
                &self.bot_builder.catalog_levels,
                &self.bot_builder.thinking,
            );
            let model_items = choice_vec(filtered_model_choices(
                &model_source,
                &self.bot_builder.model,
                "",
            ));
            let selected_model = self.bot_builder.model.clone();
            self.bot_builder.fields.model_combo.update(cx, |combo, cx| {
                combo.set_items(model_items, window, cx);
                combo.set_selected_values(&[selected_model], window, cx);
            });

            let levels = thinking_levels(&self.bot_builder);
            let thinking_items = choice_vec(thinking_choices(&levels, &self.bot_builder.thinking));
            let selected_thinking = self.bot_builder.thinking.clone();
            self.bot_builder
                .fields
                .thinking_combo
                .update(cx, |combo, cx| {
                    combo.set_items(thinking_items, window, cx);
                    combo.set_selected_values(&[selected_thinking], window, cx);
                });
        }
    }

    pub(super) fn on_bot_model_picked(
        &mut self,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.bot_builder.model = value;
        let levels = thinking_levels(&self.bot_builder);
        if !self.bot_builder.thinking.is_empty()
            && !levels
                .iter()
                .any(|level| level == &self.bot_builder.thinking)
        {
            self.bot_builder.thinking.clear();
        }
        self.bot_builder.pickers_dirty = true;
        self.sync_bot_builder_states(window, cx);
        cx.notify();
    }

    pub(super) fn open_bot_builder_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pane = Pane::Settings;
        self.section = Section::Bots;
        self.reset_bot_builder(window, cx);
        self.request_bot_catalog();
        self.link.bots();
        cx.emit(DeskEvent::OpenSettings);
    }

    pub(super) fn open_bot_builder_for(
        &mut self,
        bot_id: &BotId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pane = Pane::Settings;
        self.section = Section::Bots;
        self.select_bot_in_builder(bot_id, window, cx);
        self.request_bot_catalog();
        self.link.bots();
        cx.emit(DeskEvent::OpenSettings);
    }

    pub(super) fn request_bot_catalog(&self) {
        self.link.models(TurnSource::Chief {
            thread_id: "main".to_string(),
        });
    }

    pub(super) fn reset_bot_builder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.bot_builder.selected_id = None;
        self.bot_builder.vm_mode = BotVmMode::Coding;
        self.bot_builder.model.clear();
        self.bot_builder.thinking.clear();
        self.bot_builder.error.clear();
        self.bot_builder.saved_note.clear();
        self.bot_builder.fields_dirty = true;
        self.bot_builder.pickers_dirty = true;
        self.sync_bot_builder_states(window, cx);
    }

    pub(super) fn select_bot_in_builder(
        &mut self,
        bot_id: &BotId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(config) = self
            .bots
            .iter()
            .find(|bot| &bot.config.id == bot_id)
            .map(|bot| bot.config.clone())
        else {
            return;
        };
        self.load_bot_into_builder(&config, window, cx);
    }

    pub(super) fn load_bot_into_builder(
        &mut self,
        config: &BotConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.bot_builder.selected_id = Some(config.id.clone());
        self.bot_builder.vm_mode = config.vm_mode;
        self.bot_builder.model = config.model.clone();
        self.bot_builder.thinking = config.thinking.clone();
        self.bot_builder.error.clear();
        self.bot_builder.saved_note.clear();
        self.bot_builder.fields_dirty = false;
        self.bot_builder.pickers_dirty = true;
        self.bot_builder.fields.id.update(cx, |s, cx| {
            s.set_value(config.id.as_str().to_string(), window, cx)
        });
        self.bot_builder
            .fields
            .name
            .update(cx, |s, cx| s.set_value(config.name.clone(), window, cx));
        self.bot_builder.fields.role_prompt.update(cx, |s, cx| {
            s.set_value(config.role_prompt.clone(), window, cx)
        });
        self.bot_builder.fields.profile_id.update(cx, |s, cx| {
            s.set_value(config.profile_id.clone().unwrap_or_default(), window, cx)
        });
        self.bot_builder
            .fields
            .credential_aliases
            .update(cx, |s, cx| {
                s.set_value(
                    format_credential_aliases(&config.credential_aliases),
                    window,
                    cx,
                )
            });
        self.bot_builder.fields.project.update(cx, |s, cx| {
            s.set_value(config.project.clone().unwrap_or_default(), window, cx)
        });
        self.sync_bot_builder_states(window, cx);
    }

    pub(super) fn pick_bot_project(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose a host project folder".into()),
        });
        cx.spawn(async move |desk, cx| {
            let chosen = match receiver.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                _ => None,
            };
            let Some(path) = chosen else {
                return;
            };
            let text = path.to_string_lossy().into_owned();
            let _ = desk.update(cx, |desk, cx| {
                desk.bot_builder.pending_project = Some(text);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn save_bot_from_builder(&mut self, cx: &mut Context<Self>) {
        let id = self.bot_builder.fields.id.read(cx).value().to_string();
        let name = self.bot_builder.fields.name.read(cx).value().to_string();
        let role_prompt = self
            .bot_builder
            .fields
            .role_prompt
            .read(cx)
            .value()
            .to_string();
        let model = self.bot_builder.model.clone();
        let thinking = self.bot_builder.thinking.clone();
        let profile_id = self
            .bot_builder
            .fields
            .profile_id
            .read(cx)
            .value()
            .to_string();
        let credential_aliases = self
            .bot_builder
            .fields
            .credential_aliases
            .read(cx)
            .value()
            .to_string();
        let project = self.bot_builder.fields.project.read(cx).value().to_string();

        let draft = RawBotDraft {
            id: &id,
            name: &name,
            role_prompt: &role_prompt,
            vm_mode: self.bot_builder.vm_mode,
            model: &model,
            thinking: &thinking,
            profile_id: &profile_id,
            credential_aliases: &credential_aliases,
            project: &project,
        };
        match validate_bot_draft(draft) {
            Ok(config) => {
                self.bot_builder.error.clear();
                self.bot_builder.saved_note = "Saving...".to_string();
                self.link.bot_save(config);
            }
            Err(message) => {
                self.bot_builder.saved_note.clear();
                self.bot_builder.error = message.clone();
                cx.emit(DeskEvent::NotifyError(message.into()));
            }
        }
    }

    pub(super) fn delete_bot_from_builder(&mut self, bot_id: BotId) {
        self.bot_builder.error.clear();
        self.bot_builder.saved_note = "Deleting...".to_string();
        self.link.bot_delete(bot_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_choices_keep_default_and_filter() {
        let models = vec![
            "openai:gpt-6-luna".to_string(),
            "anthropic:opus".to_string(),
        ];
        let all = filtered_model_choices(&models, "", "");
        assert_eq!(all[0], (String::new(), "Default".to_string()));
        assert_eq!(all.len(), 3);

        let saved = filtered_model_choices(&models, "claude-sonnet-4-6", "");
        assert_eq!(saved[1].0, "claude-sonnet-4-6");

        let filtered = filtered_model_choices(&models, "", "opus");
        assert_eq!(
            filtered,
            vec![("anthropic:opus".to_string(), "anthropic:opus".to_string())]
        );
    }

    #[test]
    fn thinking_choices_use_published_levels_only() {
        let rows = thinking_choices(&["low".to_string(), "high".to_string()], "max");
        assert_eq!(rows[0].1, "Default");
        assert!(rows.iter().all(|(value, _)| value != "max"));
        assert!(rows.iter().any(|(value, _)| value == "high"));
    }

    #[test]
    fn credential_aliases_split_trim_and_deduplicate() {
        let parsed = parse_credential_aliases(" github, linear , , github, slack ");
        assert_eq!(
            parsed,
            vec![
                "github".to_string(),
                "linear".to_string(),
                "slack".to_string()
            ]
        );
        assert_eq!(format_credential_aliases(&parsed), "github, linear, slack");
        assert!(parse_credential_aliases(" ,  ").is_empty());
    }

    #[test]
    fn bot_draft_validates_id_and_optional_fields() -> Result<(), String> {
        let valid = validate_bot_draft(RawBotDraft {
            id: " qa-runner ",
            name: " QA Runner ",
            role_prompt: " Verify login flow ",
            vm_mode: BotVmMode::Hybrid,
            model: " gpt-5 ",
            thinking: " medium ",
            profile_id: " chrome-dev ",
            credential_aliases: "github, staging",
            project: " /tmp/workspace ",
        })?;
        assert_eq!(valid.id.as_str(), "qa-runner");
        assert_eq!(valid.name, "QA Runner");
        assert_eq!(valid.vm_mode, BotVmMode::Hybrid);
        assert_eq!(valid.profile_id.as_deref(), Some("chrome-dev"));
        assert_eq!(valid.credential_aliases, vec!["github", "staging"]);
        assert_eq!(valid.project.as_deref(), Some("/tmp/workspace"));

        let minimal = validate_bot_draft(RawBotDraft {
            id: "browser-1",
            name: "",
            role_prompt: "",
            vm_mode: BotVmMode::Browser,
            model: "",
            thinking: "",
            profile_id: "   ",
            credential_aliases: "",
            project: "",
        })?;
        assert_eq!(minimal.name, "browser-1");
        assert!(minimal.profile_id.is_none());
        assert!(minimal.project.is_none());
        assert!(minimal.credential_aliases.is_empty());

        assert!(
            validate_bot_draft(RawBotDraft {
                id: "chief",
                name: "Chief",
                role_prompt: "",
                vm_mode: BotVmMode::Coding,
                model: "",
                thinking: "",
                profile_id: "",
                credential_aliases: "",
                project: "",
            })
            .is_err()
        );
        assert!(
            validate_bot_draft(RawBotDraft {
                id: "qa-1",
                name: "QA",
                role_prompt: "",
                vm_mode: BotVmMode::Coding,
                model: "",
                thinking: "",
                profile_id: "",
                credential_aliases: "",
                project: "relative/path",
            })
            .is_err()
        );
        Ok(())
    }
}
