//! Bot Builder tab in Settings (`bot/save` and `bot/delete`).

use gpui::{Context, Entity, MouseButton, SharedString, Window, div, prelude::*, px};
use mancer_protocol::{BotConfig, BotId, BotSummary, BotVmMode, valid_bot_id, valid_host_folder};

use crate::composer::Composer;
use crate::style::{self, Tone};

use super::bots::{presence_short, vm_mode_badge};
use super::settings::{Pane, Section, fill_field};
use super::{Desk, Menu};

pub(super) struct BotBuilderFields {
    pub(super) id: Entity<Composer>,
    pub(super) name: Entity<Composer>,
    pub(super) role_prompt: Entity<Composer>,
    pub(super) model: Entity<Composer>,
    pub(super) thinking: Entity<Composer>,
    pub(super) profile_id: Entity<Composer>,
    pub(super) credential_aliases: Entity<Composer>,
    pub(super) project: Entity<Composer>,
}

pub(super) struct BotBuilderPane {
    pub(super) fields: BotBuilderFields,
    pub(super) selected_id: Option<BotId>,
    pub(super) vm_mode: BotVmMode,
    pub(super) error: String,
    pub(super) saved_note: String,
}

impl BotBuilderPane {
    pub(super) fn new(fields: BotBuilderFields) -> Self {
        Self {
            fields,
            selected_id: None,
            vm_mode: BotVmMode::Coding,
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
                .child(labeled_slot("Model", builder.fields.model.clone()))
                .child(labeled_slot("Thinking", builder.fields.thinking.clone())),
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

impl Desk {
    pub(super) fn open_bot_builder_new(&mut self, cx: &mut Context<Self>) {
        self.pane = Pane::Settings;
        self.section = Section::Bots;
        self.menu = Menu::Closed;
        self.reset_bot_builder(cx);
        self.link.bots();
    }

    pub(super) fn open_bot_builder_for(&mut self, bot_id: &BotId, cx: &mut Context<Self>) {
        self.pane = Pane::Settings;
        self.section = Section::Bots;
        self.menu = Menu::Closed;
        self.select_bot_in_builder(bot_id, cx);
        self.link.bots();
    }

    pub(super) fn reset_bot_builder(&mut self, cx: &mut Context<Self>) {
        self.bot_builder.selected_id = None;
        self.bot_builder.vm_mode = BotVmMode::Coding;
        self.bot_builder.error.clear();
        self.bot_builder.saved_note.clear();
        fill_field(&self.bot_builder.fields.id, String::new(), cx);
        fill_field(&self.bot_builder.fields.name, String::new(), cx);
        fill_field(&self.bot_builder.fields.role_prompt, String::new(), cx);
        fill_field(&self.bot_builder.fields.model, String::new(), cx);
        fill_field(&self.bot_builder.fields.thinking, String::new(), cx);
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
        fill_field(&self.bot_builder.fields.model, config.model.clone(), cx);
        fill_field(
            &self.bot_builder.fields.thinking,
            config.thinking.clone(),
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
        let model = self.bot_builder.fields.model.read(cx).text().to_string();
        let thinking = self.bot_builder.fields.thinking.read(cx).text().to_string();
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
