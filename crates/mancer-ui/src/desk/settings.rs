//! Settings pane. Appearance, editor, features, agents, and bots.

use crate::control::{button, icon_button};
use gpui::{Context, Entity, SharedString, Window, div, prelude::*, px};
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::setting::{
    NumberFieldOptions, SelectIndex, SettingField, SettingGroup, SettingItem, SettingPage, Settings,
};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, StyledExt as _};
use mancer_protocol::{
    AgentConfig, FeatureFlags, MAX_AGENT_ARGS, MAX_AGENTS, valid_agent_name, valid_agent_word,
};

use crate::prefs::{self, TextSize};

use super::bot_builder;
use super::{Desk, DeskEvent};

/// Which surface fills the main pane.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pane {
    Chat,
    Settings,
}

/// Which page is open inside Settings.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Section {
    Appearance,
    Bots,
    Style,
}

/// One agent row on the settings page.
pub(crate) struct AgentDraft {
    pub name: Entity<InputState>,
    pub program: Entity<InputState>,
    pub args: Vec<Entity<InputState>>,
    pub state: String,
    pub error: String,
}

const PRESETS: &[(&str, &str, &str, &str, &[&str])] = &[
    ("add-harn", "Harn", "harn", "harn", &["acp"]),
    (
        "add-claude",
        "Claude Code",
        "claude-code",
        "claude-agent-acp",
        &[],
    ),
    ("add-codex", "Codex", "codex", "codex-acp", &[]),
    ("add-cursor", "Cursor", "cursor", "agent", &["acp"]),
];

pub(super) struct SettingsState {
    pub(super) section: Section,
    pub(super) epoch: u64,
}

/// The settings page. A sidebar lists Appearance, Editor, Features, Agents, and Bots.
pub(super) fn view(cx: &mut Context<Desk>, state: SettingsState) -> impl gpui::IntoElement + use<> {
    let desk = cx.entity();
    let fonts = cx.text_system().all_font_names();
    let show_style = std::env::var_os("MANCER_STYLEGUIDE").is_some();
    let mut pages = vec![
        appearance_page(desk.clone(), &fonts),
        editor_page(desk.clone()),
        features_page(desk.clone()),
        agents_page(desk.clone()),
        bots_page(desk.clone()),
    ];
    if show_style {
        pages.push(style_settings_page(desk));
    }
    let index = page_index(state.section, show_style);
    div()
        .flex_1()
        .min_h(px(0.))
        .min_w(px(0.))
        .size_full()
        .child(
            Settings::new(SharedString::from(format!(
                "mancer-settings-{}",
                state.epoch
            )))
            .default_selected_index(SelectIndex {
                page_ix: index,
                group_ix: None,
            })
            .pages(pages),
        )
}

fn page_index(section: Section, show_style: bool) -> usize {
    match section {
        Section::Appearance => 0,
        Section::Bots => 4,
        Section::Style => {
            if show_style {
                5
            } else {
                0
            }
        }
    }
}

fn appearance_page(desk: Entity<Desk>, fonts: &[String]) -> SettingPage {
    let names = crate::theme::catalog()
        .names()
        .into_iter()
        .map(|name| (SharedString::from(name.clone()), SharedString::from(name)))
        .collect::<Vec<_>>();
    let theme_desk = desk.clone();
    let size_desk = desk.clone();
    SettingPage::new("Appearance").group(
        SettingGroup::new()
            .item(
                SettingItem::new(
                    "Theme",
                    SettingField::scrollable_dropdown(
                        names,
                        |_| {
                            let saved = prefs::current().theme;
                            SharedString::from(crate::theme::catalog().resolve(&saved).name.clone())
                        },
                        move |value, app| {
                            prefs::update(|prefs| prefs.theme = value.to_string());
                            apply_window(app, &theme_desk);
                        },
                    )
                    .default_value("Mancer Dark"),
                )
                .description("Colors come from the theme file."),
            )
            .item(font_item(
                desk.clone(),
                "UI font",
                "Font for chat, menus, and labels. Theme default uses the theme file.",
                fonts,
                |prefs| prefs.font_family.as_str(),
                |prefs, family| prefs.font_family = family,
            ))
            .item(font_item(
                desk,
                "Mono font",
                "Font for code, the editor, and the terminal. Theme default uses the theme file.",
                fonts,
                |prefs| prefs.mono_font_family.as_str(),
                |prefs, family| prefs.mono_font_family = family,
            ))
            .item(
                SettingItem::new(
                    "Text size",
                    SettingField::dropdown(
                        vec![
                            ("small".into(), "Small".into()),
                            ("medium".into(), "Medium".into()),
                            ("large".into(), "Large".into()),
                        ],
                        |_| SharedString::from(prefs::current().text_size.as_str()),
                        move |value, app| {
                            prefs::update(|prefs| {
                                prefs.text_size = TextSize::parse(value.as_ref())
                            });
                            apply_window(app, &size_desk);
                        },
                    )
                    .default_value("medium"),
                )
                .description("Medium matches the size in the theme file."),
            ),
    )
}

fn font_choices(fonts: &[String]) -> Vec<(SharedString, SharedString)> {
    let mut items = vec![(SharedString::from(""), SharedString::from("Theme default"))];
    for name in fonts {
        items.push((
            SharedString::from(name.clone()),
            SharedString::from(name.clone()),
        ));
    }
    items
}

fn font_item(
    desk: Entity<Desk>,
    title: &'static str,
    sentence: &'static str,
    fonts: &[String],
    read: fn(&prefs::WindowPrefs) -> &str,
    write: fn(&mut prefs::WindowPrefs, String),
) -> SettingItem {
    SettingItem::new(
        title,
        SettingField::scrollable_dropdown(
            font_choices(fonts),
            move |_| SharedString::from(read(&prefs::current())),
            move |value, app| {
                prefs::update(|prefs| write(prefs, value.to_string()));
                apply_window(app, &desk);
            },
        )
        .default_value(""),
    )
    .description(sentence)
}

fn editor_page(desk: Entity<Desk>) -> SettingPage {
    SettingPage::new("Editor").group(
        SettingGroup::new()
            .item(bool_item(
                desk.clone(),
                "Line numbers",
                "Show a number on each line.",
                |prefs| prefs.line_numbers,
                |prefs, on| prefs.line_numbers = on,
                true,
            ))
            .item(bool_item(
                desk.clone(),
                "Soft wrap",
                "Wrap a long line onto the next row.",
                |prefs| prefs.soft_wrap,
                |prefs, on| prefs.soft_wrap = on,
                true,
            ))
            .item(bool_item(
                desk.clone(),
                "Folding",
                "Show a control that folds a block.",
                |prefs| prefs.folding,
                |prefs, on| prefs.folding = on,
                true,
            ))
            .item(
                SettingItem::new(
                    "Tab size",
                    SettingField::number_input(
                        NumberFieldOptions {
                            min: 1.0,
                            max: 8.0,
                            step: 1.0,
                        },
                        |_| f64::from(prefs::current().tab_size),
                        {
                            let desk = desk.clone();
                            move |value, app| {
                                let size = value.round().clamp(1.0, 8.0) as u8;
                                prefs::update(|prefs| prefs.tab_size = size);
                                apply_window(app, &desk);
                            }
                        },
                    )
                    .default_value(2.0),
                )
                .description("Spaces for one tab stop. The range is 1 to 8."),
            )
            .item(bool_item(
                desk.clone(),
                "Auto close",
                "Close a bracket or a quote as you type it.",
                |prefs| prefs.auto_close,
                |prefs, on| prefs.auto_close = on,
                true,
            ))
            .item(bool_item(
                desk,
                "Smart indent",
                "Indent a new line from the line above.",
                |prefs| prefs.smart_indent,
                |prefs, on| prefs.smart_indent = on,
                true,
            )),
    )
}

fn features_page(desk: Entity<Desk>) -> SettingPage {
    SettingPage::new("Features").group(
        SettingGroup::new()
            .item(feature_item(
                desk.clone(),
                "Services",
                "Run project services and allow start.",
                |flags| flags.services,
                |flags, on| flags.services = on,
            ))
            .item(feature_item(
                desk.clone(),
                "Reviews",
                "Open, accept, and toss review diffs.",
                |flags| flags.reviews,
                |flags, on| flags.reviews = on,
            ))
            .item(feature_item(
                desk.clone(),
                "Jobs",
                "Run the scheduler and allow a job save.",
                |flags| flags.jobs,
                |flags, on| flags.jobs = on,
            ))
            .item(feature_item(
                desk,
                "Bots",
                "Wake a saved bot.",
                |flags| flags.bots,
                |flags, on| flags.bots = on,
            )),
    )
}

fn agents_page(desk: Entity<Desk>) -> SettingPage {
    SettingPage::new("Agents").resettable(false).group(
        SettingGroup::new().item(
            SettingItem::render(move |_options, _window, app| {
                desk.update(app, |desk, cx| {
                    let names = desk
                        .drafts
                        .iter()
                        .map(|draft| draft.name.read(cx).value().trim().to_string())
                        .collect::<Vec<_>>();
                    let error = desk.settings_error.clone();
                    let from_cli = desk.settings_from_cli;
                    agents(cx, &desk.drafts, &names, from_cli, &error)
                })
            })
            .keywords(["agents", "roster"]),
        ),
    )
}

fn bots_page(desk: Entity<Desk>) -> SettingPage {
    SettingPage::new("Bots").resettable(false).group(
        SettingGroup::new().item(
            SettingItem::render(move |_options, _window, app| {
                desk.update(app, |desk, cx| {
                    bot_builder::view(cx, &desk.bots, &desk.bot_builder)
                })
            })
            .keywords(["bots"]),
        ),
    )
}

fn style_settings_page(desk: Entity<Desk>) -> SettingPage {
    SettingPage::new("Style")
        .resettable(false)
        .group(
            SettingGroup::new().item(SettingItem::render(move |_options, _window, app| {
                desk.update(app, |desk, cx| style_page(cx, desk.guide.as_ref()))
            })),
        )
}

fn bool_item(
    desk: Entity<Desk>,
    title: &'static str,
    sentence: &'static str,
    read: fn(&prefs::WindowPrefs) -> bool,
    write: fn(&mut prefs::WindowPrefs, bool),
    default_on: bool,
) -> SettingItem {
    SettingItem::new(
        title,
        SettingField::switch(
            move |_| read(&prefs::current()),
            move |on, app| {
                prefs::update(|prefs| write(prefs, on));
                apply_window(app, &desk);
            },
        )
        .default_value(default_on),
    )
    .description(sentence)
}

fn feature_item(
    desk: Entity<Desk>,
    title: &'static str,
    sentence: &'static str,
    read: fn(&FeatureFlags) -> bool,
    write: fn(&mut FeatureFlags, bool),
) -> SettingItem {
    SettingItem::new(
        title,
        SettingField::switch(
            {
                let desk = desk.clone();
                move |app| read(&desk.read(app).features)
            },
            move |on, app| {
                desk.update(app, |desk, cx| {
                    write(&mut desk.features, on);
                    let flags = desk.features;
                    desk.link.features_set(flags);
                    cx.emit(DeskEvent::SyncFeatures);
                    cx.notify();
                });
            },
        )
        .default_value(true),
    )
    .description(sentence)
}

fn apply_window(app: &mut gpui::App, desk: &Entity<Desk>) {
    crate::theme::apply_mancer_theme(app);
    desk.update(app, |desk, cx| {
        desk.editor.update(cx, |_, cx| cx.notify());
        cx.notify();
    });
}

fn style_page(
    cx: &mut Context<Desk>,
    guide: Option<&crate::guide::GuideShowcase>,
) -> impl gpui::IntoElement + use<> {
    let content = match guide {
        Some(showcase) => crate::guide::view(cx, showcase).into_any_element(),
        None => div().into_any_element(),
    };
    div()
        .flex_1()
        .min_w(px(0.))
        .min_h(px(0.))
        .h_full()
        .flex()
        .flex_col()
        .child(content)
}

fn agents(
    cx: &mut Context<Desk>,
    drafts: &[AgentDraft],
    names: &[String],
    from_cli: bool,
    error: &str,
) -> impl gpui::IntoElement + use<> {
    let mut body = div()
        .id("settings-agents")
        .flex_1()
        .min_w(px(0.))
        .h_full()
        .overflow_y_scroll()
        .p_4()
        .flex()
        .flex_col()
        .gap_4()
        .child(
            div()
                .text_sm()
                .font_semibold()
                .text_color(cx.theme().foreground)
                .child("Agents"),
        )
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(
                    "Each row is one program and its arguments. The page does not store API keys.",
                ),
        )
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("A missing claude-agent-acp or codex-acp is installed with npm."),
        )
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(
                    "Claude Code runs claude-agent-acp. Log in with that CLI before the first prompt.",
                ),
        )
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("Codex runs codex-acp. Log in with Codex before the first prompt."),
        )
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("Cursor runs agent acp. Log in with agent login before the first prompt."),
        );
    if from_cli {
        body = body.child(Alert::warning(
            "settings-cli-warning",
            "This list comes from --agent. Stop mancerd and start it without --agent.",
        ));
    }
    if !error.is_empty() {
        body = body.child(Alert::error("settings-error", error.to_string()));
    }
    let mut rows = div().flex().flex_col().gap_2();
    for (index, draft) in drafts.iter().enumerate() {
        rows = rows.child(agent_row(cx, index, draft, from_cli));
    }
    body = body.child(rows);
    if !from_cli {
        body = body.child(preset_row(cx, names));
        body = body.child(
            div().child(
                button("save-agents")
                    .label("Save")
                    .primary()
                    .on_click(cx.listener(|desk, _, _, cx| {
                        desk.save_agents(cx);
                        cx.notify();
                    })),
            ),
        );
    }
    body
}

fn preset_row(cx: &mut Context<Desk>, names: &[String]) -> impl gpui::IntoElement + use<> {
    let mut row = div().flex().flex_wrap().items_center().gap_2();
    for (id, label, name, program, args) in PRESETS {
        if names.iter().any(|current| current == name) {
            continue;
        }
        let name = (*name).to_string();
        let program = (*program).to_string();
        let args = args
            .iter()
            .map(|arg| (*arg).to_string())
            .collect::<Vec<_>>();
        row = row.child(
            button(*id)
                .label(*label)
                .small()
                .outline()
                .on_click(cx.listener(move |desk, _, window, cx| {
                    let words = args.iter().map(String::as_str).collect::<Vec<_>>();
                    desk.add_preset(&name, &program, &words, window, cx);
                    cx.notify();
                })),
        );
    }
    row = row.child(
        button("add-agent")
            .label("Add agent")
            .icon(IconName::Plus)
            .small()
            .ghost()
            .on_click(cx.listener(|desk, _, window, cx| {
                desk.add_agent(window, cx);
                cx.notify();
            })),
    );
    row
}

fn agent_row(
    cx: &mut Context<Desk>,
    index: usize,
    draft: &AgentDraft,
    from_cli: bool,
) -> impl gpui::IntoElement + use<> {
    let mut line = div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .items_center()
        .gap_2()
        .child(field_slot(draft.name.clone()))
        .child(field_slot(draft.program.clone()));
    for (arg_index, field) in draft.args.iter().enumerate() {
        line = line.child(field_slot(field.clone()));
        if !from_cli {
            let row = index;
            line = line.child(
                icon_button(SharedString::from(format!("drop-arg-{index}-{arg_index}")))
                    .icon(IconName::Minus)
                    .xsmall()
                    .ghost()
                    .on_click(cx.listener(move |desk, _, _, cx| {
                        desk.remove_argument(row, arg_index);
                        cx.notify();
                    })),
            );
        }
    }
    if !draft.state.is_empty() {
        line = line.child(
            div()
                .flex_none()
                .max_w(px(88.))
                .truncate()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(draft.state.clone()),
        );
    }
    if !from_cli {
        let row = index;
        line = line
            .child(
                icon_button(SharedString::from(format!("add-arg-{index}")))
                    .icon(IconName::Plus)
                    .xsmall()
                    .ghost()
                    .on_click(cx.listener(move |desk, _, window, cx| {
                        desk.add_argument(row, window, cx);
                        cx.notify();
                    })),
            )
            .child(
                icon_button(SharedString::from(format!("drop-agent-{index}")))
                    .icon(IconName::Close)
                    .xsmall()
                    .danger()
                    .ghost()
                    .on_click(cx.listener(move |desk, _, _, cx| {
                        desk.remove_draft(row);
                        cx.notify();
                    })),
            );
    }
    let mut block = div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap_1()
        .child(line);
    if !draft.error.is_empty() {
        block = block.child(Alert::error(
            SharedString::from(format!("agent-error-{index}")),
            draft.error.clone(),
        ));
    }
    block
}

fn field_slot(field: Entity<InputState>) -> gpui::Div {
    crate::clipboard::primary_input(field.clone(), Input::new(&field).small())
        .flex_1()
        .min_w(px(0.))
}

impl Desk {
    pub(super) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pane = Pane::Settings;
        self.settings_error.clear();
        self.expect_roster = true;
        if !self.roster.is_empty() {
            let roster = self.roster.clone();
            self.fill_drafts(&roster, window, cx);
        }
        self.link.config_get();
        self.link.features();
        self.link.bots();
        cx.emit(DeskEvent::OpenSettings);
    }

    pub(super) fn show_agents(
        &mut self,
        section: mancer_protocol::AgentSection,
        cx: &mut Context<Self>,
    ) {
        let refresh = self.expect_roster || self.settings_error == "agents are updating";
        self.roster = section.agents;
        self.settings_from_cli = section.from_cli;
        if refresh {
            self.drafts_dirty = true;
            self.expect_roster = false;
            self.settings_error.clear();
            if self.saving_agents {
                self.saving_agents = false;
                cx.emit(DeskEvent::NotifySuccess("Agents saved.".into()));
            }
        }
    }

    pub(super) fn fill_drafts(
        &mut self,
        agents: &[AgentConfig],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut drafts = Vec::new();
        for agent in agents {
            let program = agent.argv.first().map(String::as_str).unwrap_or("");
            let args = agent
                .argv
                .iter()
                .skip(1)
                .map(String::as_str)
                .collect::<Vec<_>>();
            drafts.push(self.make_draft(
                &agent.name,
                program,
                args,
                &agent.state,
                &agent.error,
                window,
                cx,
            ));
        }
        self.drafts = drafts;
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn make_draft<'a>(
        &mut self,
        name: &str,
        program: &str,
        args: impl IntoIterator<Item = &'a str>,
        state: &str,
        error: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AgentDraft {
        let name_val = name.to_string();
        let program_val = program.to_string();
        let name_state = cx.new(|cx| InputState::new(window, cx).placeholder("name"));
        name_state.update(cx, |s, cx| s.set_value(name_val, window, cx));

        let program_state = cx.new(|cx| InputState::new(window, cx).placeholder("program"));
        program_state.update(cx, |s, cx| s.set_value(program_val, window, cx));

        let mut arg_states = Vec::new();
        for arg in args {
            let val = arg.to_string();
            let field = cx.new(|cx| InputState::new(window, cx).placeholder("argument"));
            field.update(cx, |s, cx| s.set_value(val, window, cx));
            arg_states.push(field);
        }
        self.draft_seq = self.draft_seq.saturating_add(1);
        AgentDraft {
            name: name_state,
            program: program_state,
            args: arg_states,
            state: state.to_string(),
            error: error.to_string(),
        }
    }

    pub(super) fn add_preset(
        &mut self,
        name: &str,
        program: &str,
        args: &[&str],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings_from_cli || self.drafts.len() >= MAX_AGENTS {
            return;
        }
        if self
            .drafts
            .iter()
            .any(|draft| draft.name.read(cx).value().trim() == name)
        {
            return;
        }
        let draft = self.make_draft(name, program, args.iter().copied(), "", "", window, cx);
        self.drafts.push(draft);
    }

    pub(super) fn add_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_from_cli || self.drafts.len() >= MAX_AGENTS {
            self.settings_error = "too many agents".to_string();
            return;
        }
        let draft = self.make_draft("", "", std::iter::empty(), "", "", window, cx);
        self.drafts.push(draft);
    }

    pub(super) fn remove_draft(&mut self, index: usize) {
        if self.settings_from_cli {
            return;
        }
        if index < self.drafts.len() {
            self.drafts.remove(index);
        }
    }

    pub(super) fn add_argument(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let full = self
            .drafts
            .get(index)
            .is_some_and(|draft| draft.args.len() + 1 >= MAX_AGENT_ARGS);
        if full {
            self.settings_error = "too many arguments".to_string();
            return;
        }
        if self.drafts.get(index).is_none() {
            return;
        }
        let field = cx.new(|cx| InputState::new(window, cx).placeholder("argument"));
        if let Some(draft) = self.drafts.get_mut(index) {
            draft.args.push(field);
        }
    }

    pub(super) fn remove_argument(&mut self, index: usize, arg: usize) {
        let Some(draft) = self.drafts.get_mut(index) else {
            return;
        };
        if arg < draft.args.len() {
            draft.args.remove(arg);
        }
    }

    pub(super) fn save_agents(&mut self, cx: &mut Context<Self>) {
        if self.settings_from_cli {
            self.settings_error = "stop mancerd and start it without --agent".to_string();
            return;
        }
        match collect_agents(&self.drafts, cx) {
            Ok(agents) => {
                self.settings_error.clear();
                self.expect_roster = true;
                self.saving_agents = true;
                self.link.config_set(agents);
            }
            Err(message) => {
                self.settings_error = message.clone();
                cx.emit(DeskEvent::NotifyError(message.into()));
            }
        }
    }
}

pub(super) fn collect_agents(
    drafts: &[AgentDraft],
    cx: &Context<Desk>,
) -> Result<Vec<AgentConfig>, String> {
    if drafts.is_empty() {
        return Err("the list needs at least one agent".to_string());
    }
    if drafts.len() > MAX_AGENTS {
        return Err("too many agents".to_string());
    }
    let mut seen = Vec::new();
    let mut agents = Vec::new();
    for draft in drafts {
        let name = draft.name.read(cx).value().trim().to_string();
        if !valid_agent_name(&name) {
            return Err("invalid agent name".to_string());
        }
        if seen.iter().any(|current: &String| current == &name) {
            return Err("duplicate agent name".to_string());
        }
        seen.push(name.clone());
        let program = draft.program.read(cx).value().trim().to_string();
        if !valid_agent_word(&program) {
            return Err("invalid argument".to_string());
        }
        let mut argv = vec![program];
        for field in &draft.args {
            let word = field.read(cx).value().trim().to_string();
            if word.is_empty() {
                continue;
            }
            if !valid_agent_word(&word) {
                return Err("invalid argument".to_string());
            }
            argv.push(word);
        }
        if argv.len() > MAX_AGENT_ARGS {
            return Err("too many arguments".to_string());
        }
        agents.push(AgentConfig {
            name,
            argv,
            state: String::new(),
            error: String::new(),
        });
    }
    Ok(agents)
}
