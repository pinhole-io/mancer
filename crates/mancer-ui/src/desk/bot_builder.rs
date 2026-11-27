//! Bot Builder tab in Settings (`bot/save` and `bot/delete`).

use std::collections::BTreeMap;

use gpui::{Context, Entity, MouseButton, SharedString, Window, div, prelude::*, px};
use mancer_protocol::{
    BotConfig, BotId, BotSummary, BotVmMode, TurnSource, valid_bot_id, valid_host_folder,
};

use crate::composer::Composer;
use crate::style::{self, Tone};

use super::bots::{presence_short, vm_mode_badge};
use super::pane::menu_hits;
use super::schedule::float_under;
use super::settings::{Pane, Section, fill_field};
use super::{Desk, Menu};

const FALLBACK_THINKING: &[&str] = &["none", "minimal", "low", "medium", "high", "xhigh", "max"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BotMenu {
    Closed,
    Model,
    Thinking,
}

pub(super) struct BotBuilderFields {
    pub(super) id: Entity<Composer>,
    pub(super) name: Entity<Composer>,
    pub(super) role_prompt: Entity<Composer>,
    pub(super) profile_id: Entity<Composer>,
    pub(super) credential_aliases: Entity<Composer>,
    pub(super) project: Entity<Composer>,
}

pub(super) struct BotBuilderPane {
    pub(super) fields: BotBuilderFields,
    pub(super) selected_id: Option<BotId>,
    pub(super) vm_mode: BotVmMode,
    pub(super) model: String,
    pub(super) thinking: String,
    pub(super) menu: BotMenu,
    pub(super) models: Vec<String>,
    pub(super) catalog_levels: BTreeMap<String, Vec<String>>,
    pub(super) error: String,
    pub(super) saved_note: String,
}

impl BotBuilderPane {
    pub(super) fn new(fields: BotBuilderFields) -> Self {
        Self {
            fields,
            selected_id: None,
            vm_mode: BotVmMode::Coding,
            model: String::new(),
            thinking: String::new(),
            menu: BotMenu::Closed,
            models: Vec::new(),
            catalog_levels: BTreeMap::new(),
            error: String::new(),
            saved_note: String::new(),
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
    role_focused: bool,
    menu_search: Entity<Composer>,
    menu_query: &str,
) -> impl IntoElement {
    let mut roster = div()
        .id("settings-bots-list")
        .w(px(200.))
        .flex_shrink_0()
        .h_full()
        .border_r_1()
        .border_color(style::border())
        .p_2()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap_1()
        .child(style::button(
            "bot-builder-new",
            "+ New bot",
            Tone::Ghost,
            cx.listener(|desk, _, _, cx| {
                desk.reset_bot_builder(cx);
                cx.notify();
            }),
        ));

    if bots.is_empty() {
        roster = roster.child(div().px_2().py_1().child(style::meta("No saved bots.")));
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
        let row_bg = if selected {
            style::selected()
        } else {
            style::canvas()
        };
        let row_hover = if selected {
            style::selected_hover()
        } else {
            style::row_hover()
        };
        roster = roster.child(
            div()
                .id(SharedString::from(format!("settings-bot-row-{bot_id}")))
                .w_full()
                .px_2()
                .py_1()
                .rounded(px(6.))
                .bg(row_bg)
                .cursor_pointer()
                .hover(move |mark| mark.bg(row_hover))
                .flex()
                .items_center()
                .justify_between()
                .gap_1()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |desk, _, _, cx| {
                        desk.select_bot_in_builder(&bot_id, cx);
                        cx.notify();
                    }),
                )
                .child(
                    style::line_ink(label)
                        .flex_1()
                        .min_w(px(0.))
                        .text_xs()
                        .text_color(style::text())
                        .truncate(),
                )
                .child(style::meta(state)),
        );
    }

    let heading = if let Some(bot_id) = &builder.selected_id {
        format!("Edit bot ({bot_id})")
    } else {
        "Create bot".to_string()
    };

    let mut form = div()
        .id("settings-bots-form")
        .flex_1()
        .min_w(px(0.))
        .h_full()
        .overflow_y_scroll()
        .p_4()
        .flex()
        .flex_col()
        .gap_3()
        .child(style::title(heading))
        .child(style::meta(
            "Bots run in isolated VMs with optional host project mounts and vault credential aliases.",
        ));

    if !builder.error.is_empty() {
        form = form.child(style::alarm(builder.error.clone()));
    }
    if !builder.saved_note.is_empty() {
        form = form.child(style::meta(builder.saved_note.clone()));
    }

    form = form
        .child(
            div()
                .flex()
                .gap_2()
                .child(labeled_slot("Bot ID", builder.fields.id.clone()))
                .child(labeled_slot("Name", builder.fields.name.clone())),
        )
        .child(style::meta("VM mode"))
        .child(vm_mode_selector(cx, builder.vm_mode))
        .child(style::meta("Role prompt"))
        .child(style::composer_card(role_focused).child(builder.fields.role_prompt.clone()))
        .child(
            div()
                .flex()
                .gap_2()
                .child(labeled_select(
                    "Model",
                    bot_select(
                        cx,
                        "bot-model",
                        BotMenu::Model,
                        builder.menu == BotMenu::Model,
                        choice_label(&builder.model),
                        filtered_model_choices(&builder.models, &builder.model, menu_query),
                        Some(menu_search),
                    ),
                ))
                .child(labeled_select(
                    "Thinking",
                    bot_select(
                        cx,
                        "bot-thinking",
                        BotMenu::Thinking,
                        builder.menu == BotMenu::Thinking,
                        choice_label(&builder.thinking),
                        thinking_choices(&thinking_levels(builder), &builder.thinking),
                        None,
                    ),
                )),
        )
        .child(
            div()
                .flex()
                .gap_2()
                .child(labeled_slot(
                    "Profile ID",
                    builder.fields.profile_id.clone(),
                ))
                .child(labeled_slot(
                    "Credential aliases (comma-separated)",
                    builder.fields.credential_aliases.clone(),
                )),
        )
        .child(style::meta("Host project path (optional)"))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .child(builder.fields.project.clone()),
                )
                .child(style::button(
                    "bot-project-browse",
                    "Browse",
                    Tone::Ghost,
                    cx.listener(|desk, _, _, cx| {
                        desk.pick_bot_project(cx);
                    }),
                )),
        );

    let mut actions = div()
        .pt_1()
        .flex()
        .items_center()
        .gap_2()
        .child(style::button(
            "bot-save",
            "Save Bot",
            Tone::Primary,
            cx.listener(|desk, _, _, cx| {
                desk.save_bot_from_builder(cx);
                cx.notify();
            }),
        ));

    if let Some(selected_id) = builder.selected_id.clone() {
        let open_id = selected_id.clone();
        actions = actions
            .child(style::button(
                "bot-open-chat",
                "Open Chat",
                Tone::Ghost,
                cx.listener(move |desk, _, _, cx| {
                    desk.open_bot(open_id.clone());
                    cx.notify();
                }),
            ))
            .child(style::button(
                "bot-delete",
                "Delete Bot",
                Tone::Deny,
                cx.listener(move |desk, _, _, cx| {
                    desk.delete_bot_from_builder(selected_id.clone());
                    cx.notify();
                }),
            ));
    }
    form = form.child(actions);

    div()
        .flex_1()
        .min_w(px(0.))
        .min_h(px(0.))
        .h_full()
        .flex()
        .flex_row()
        .child(roster)
        .child(form)
}

fn labeled_select(label: &'static str, field: impl IntoElement) -> gpui::Div {
    div()
        .flex_1()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap_1()
        .child(style::meta(label))
        .child(field)
}

fn labeled_slot(label: &'static str, field: Entity<Composer>) -> gpui::Div {
    div()
        .flex_1()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap_1()
        .child(style::meta(label))
        .child(field)
}

fn vm_mode_selector(cx: &mut Context<Desk>, active: BotVmMode) -> gpui::Div {
    let modes = [
        ("vm-coding", "Coding (code)", BotVmMode::Coding),
        ("vm-browser", "Browser (browser)", BotVmMode::Browser),
        ("vm-hybrid", "Hybrid (hybrid)", BotVmMode::Hybrid),
    ];
    let mut row = div().flex().flex_wrap().items_center().gap_2();
    for (id, label, mode) in modes {
        let on = active == mode;
        let tone = if on { Tone::Primary } else { Tone::Ghost };
        row = row.child(style::button(
            id,
            label,
            tone,
            cx.listener(move |desk, _, _, cx| {
                desk.bot_builder.vm_mode = mode;
                cx.notify();
            }),
        ));
    }
    row
}

fn bot_select(
    cx: &mut Context<Desk>,
    id: &'static str,
    menu: BotMenu,
    open: bool,
    shown: String,
    choices: Vec<(String, String)>,
    search: Option<Entity<Composer>>,
) -> impl IntoElement {
    let shown: SharedString = shown.into();
    let mut field = div().relative().child(style::select_face(
        id,
        shown,
        open,
        cx.listener(move |desk, _, window, cx| {
            desk.toggle_bot_menu(menu, window, cx);
        }),
    ));
    if open {
        let mut list = div()
            .id(SharedString::from(format!("{id}-list")))
            .max_h(px(240.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .p_1()
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation());
        if let Some(search) = search {
            list = list.child(search);
        }
        if choices.is_empty() {
            list = list.child(div().px_2().py_1().child(style::meta("No matches.")));
        }
        for (value, label) in choices {
            let picked = value.clone();
            let row_id = if value.is_empty() {
                format!("{id}-default")
            } else {
                format!("{id}-{value}")
            };
            list = list.child(div().flex_shrink_0().child(style::menu_row(
                SharedString::from(row_id),
                label.into(),
                cx.listener(move |desk, _, _, cx| {
                    desk.pick_bot_choice(menu, picked.clone());
                    cx.notify();
                }),
            )));
        }
        field = field.child(float_under(list));
    }
    field
}

pub(super) fn choice_label(value: &str) -> String {
    if value.is_empty() {
        "Default".to_string()
    } else {
        value.to_string()
    }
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

pub(super) fn thinking_choices(levels: &[String], selected: &str) -> Vec<(String, String)> {
    let mut levels = if levels.is_empty() {
        FALLBACK_THINKING
            .iter()
            .map(|level| (*level).to_string())
            .collect::<Vec<_>>()
    } else {
        levels.to_vec()
    };
    if !selected.is_empty() && !levels.iter().any(|level| level == selected) {
        levels.insert(0, selected.to_string());
    }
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
    pub(super) fn open_bot_builder_new(&mut self, cx: &mut Context<Self>) {
        self.pane = Pane::Settings;
        self.section = Section::Bots;
        self.menu = Menu::Closed;
        self.reset_bot_builder(cx);
        self.request_bot_catalog();
        self.link.bots();
    }

    pub(super) fn open_bot_builder_for(&mut self, bot_id: &BotId, cx: &mut Context<Self>) {
        self.pane = Pane::Settings;
        self.section = Section::Bots;
        self.menu = Menu::Closed;
        self.select_bot_in_builder(bot_id, cx);
        self.request_bot_catalog();
        self.link.bots();
    }

    pub(super) fn request_bot_catalog(&self) {
        self.link.models(TurnSource::Chief {
            thread_id: "main".to_string(),
        });
    }

    pub(super) fn toggle_bot_menu(
        &mut self,
        menu: BotMenu,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu = Menu::Closed;
        self.bot_builder.menu = if self.bot_builder.menu == menu {
            BotMenu::Closed
        } else {
            menu
        };
        self.clear_menu_query(cx);
        if self.bot_builder.menu == BotMenu::Model {
            self.menu_search.read(cx).focus(window);
        }
        cx.notify();
    }

    pub(super) fn pick_bot_choice(&mut self, menu: BotMenu, value: String) {
        match menu {
            BotMenu::Model => {
                self.bot_builder.model = value;
                let levels = thinking_levels(&self.bot_builder);
                if !self.bot_builder.thinking.is_empty()
                    && !levels
                        .iter()
                        .any(|level| level == &self.bot_builder.thinking)
                {
                    self.bot_builder.thinking.clear();
                }
            }
            BotMenu::Thinking => self.bot_builder.thinking = value,
            BotMenu::Closed => {}
        }
        self.bot_builder.menu = BotMenu::Closed;
    }

    pub(super) fn pick_bot_menu_match(&mut self) -> bool {
        match self.bot_builder.menu {
            BotMenu::Model => {
                if let Some((value, _)) = filtered_model_choices(
                    &self.bot_builder.models,
                    &self.bot_builder.model,
                    &self.menu_query,
                )
                .into_iter()
                .next()
                {
                    self.pick_bot_choice(BotMenu::Model, value);
                    true
                } else {
                    false
                }
            }
            BotMenu::Thinking => {
                if let Some((value, _)) = thinking_choices(
                    &thinking_levels(&self.bot_builder),
                    &self.bot_builder.thinking,
                )
                .into_iter()
                .next()
                {
                    self.pick_bot_choice(BotMenu::Thinking, value);
                    true
                } else {
                    false
                }
            }
            BotMenu::Closed => false,
        }
    }

    pub(super) fn reset_bot_builder(&mut self, cx: &mut Context<Self>) {
        self.bot_builder.selected_id = None;
        self.bot_builder.vm_mode = BotVmMode::Coding;
        self.bot_builder.model.clear();
        self.bot_builder.thinking.clear();
        self.bot_builder.menu = BotMenu::Closed;
        self.bot_builder.error.clear();
        self.bot_builder.saved_note.clear();
        fill_field(&self.bot_builder.fields.id, String::new(), cx);
        fill_field(&self.bot_builder.fields.name, String::new(), cx);
        fill_field(&self.bot_builder.fields.role_prompt, String::new(), cx);
        fill_field(&self.bot_builder.fields.profile_id, String::new(), cx);
        fill_field(
            &self.bot_builder.fields.credential_aliases,
            String::new(),
            cx,
        );
        fill_field(&self.bot_builder.fields.project, String::new(), cx);
    }

    pub(super) fn select_bot_in_builder(&mut self, bot_id: &BotId, cx: &mut Context<Self>) {
        let Some(config) = self
            .bots
            .iter()
            .find(|bot| &bot.config.id == bot_id)
            .map(|bot| bot.config.clone())
        else {
            return;
        };
        self.load_bot_into_builder(&config, cx);
    }

    pub(super) fn load_bot_into_builder(&mut self, config: &BotConfig, cx: &mut Context<Self>) {
        self.bot_builder.selected_id = Some(config.id.clone());
        self.bot_builder.vm_mode = config.vm_mode;
        self.bot_builder.model = config.model.clone();
        self.bot_builder.thinking = config.thinking.clone();
        self.bot_builder.menu = BotMenu::Closed;
        self.bot_builder.error.clear();
        self.bot_builder.saved_note.clear();
        fill_field(
            &self.bot_builder.fields.id,
            config.id.as_str().to_string(),
            cx,
        );
        fill_field(&self.bot_builder.fields.name, config.name.clone(), cx);
        fill_field(
            &self.bot_builder.fields.role_prompt,
            config.role_prompt.clone(),
            cx,
        );
        fill_field(
            &self.bot_builder.fields.profile_id,
            config.profile_id.clone().unwrap_or_default(),
            cx,
        );
        fill_field(
            &self.bot_builder.fields.credential_aliases,
            format_credential_aliases(&config.credential_aliases),
            cx,
        );
        fill_field(
            &self.bot_builder.fields.project,
            config.project.clone().unwrap_or_default(),
            cx,
        );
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
                fill_field(&desk.bot_builder.fields.project, text, cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn save_bot_from_builder(&mut self, cx: &mut Context<Self>) {
        let id = self.bot_builder.fields.id.read(cx).text().to_string();
        let name = self.bot_builder.fields.name.read(cx).text().to_string();
        let role_prompt = self
            .bot_builder
            .fields
            .role_prompt
            .read(cx)
            .text()
            .to_string();
        let model = self.bot_builder.model.clone();
        let thinking = self.bot_builder.thinking.clone();
        let profile_id = self
            .bot_builder
            .fields
            .profile_id
            .read(cx)
            .text()
            .to_string();
        let credential_aliases = self
            .bot_builder
            .fields
            .credential_aliases
            .read(cx)
            .text()
            .to_string();
        let project = self.bot_builder.fields.project.read(cx).text().to_string();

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
                self.bot_builder.error = message;
            }
        }
    }

    pub(super) fn delete_bot_from_builder(&mut self, bot_id: BotId) {
        self.bot_builder.error.clear();
        self.bot_builder.saved_note = "Deleting...".to_string();
        self.link.bot_delete(bot_id);
    }

    pub(super) fn role_prompt_focused(&self, window: &Window, cx: &Context<Self>) -> bool {
        self.bot_builder
            .fields
            .role_prompt
            .read(cx)
            .is_focused(window)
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
    fn thinking_choices_use_catalog_levels_and_keep_a_saved_value() {
        let rows = thinking_choices(&["low".to_string(), "high".to_string()], "max");
        assert_eq!(rows[0].1, "Default");
        assert_eq!(rows[1].0, "max");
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
