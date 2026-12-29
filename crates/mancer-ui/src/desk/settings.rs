//! Settings pane. Appearance, editor, features, permissions, rules, models, agents, and bots.

use crate::control::{button, icon_button, menu_rows};
use gpui::{
    AnyElement, Context, Entity, Focusable as _, SharedString, Window, div, prelude::*, px,
};
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _, StyledExt as _,
};
use mancer_protocol::{
    AgentConfig, AskMode, FeatureFlags, MAX_AGENT_ARGS, MAX_AGENTS, PromptRule, RuleApply,
    valid_agent_name, valid_agent_word,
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
    Editor,
    Features,
    Voice,
    Permissions,
    Rules,
    Models,
    Agents,
    Bots,
    Worktrees,
    Setup,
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
}

const NAV: &[(&str, Section)] = &[
    ("Appearance", Section::Appearance),
    ("Editor", Section::Editor),
    ("Features", Section::Features),
    ("Voice", Section::Voice),
    ("Permissions", Section::Permissions),
    ("Rules", Section::Rules),
    ("Models", Section::Models),
    ("Agents", Section::Agents),
    ("Bots", Section::Bots),
    ("Worktrees", Section::Worktrees),
    ("Setup", Section::Setup),
];

/// The settings page. A sidebar lists Appearance, Editor, Features, Models, Agents, and Bots.
pub(super) fn view(
    desk: &mut Desk,
    cx: &mut Context<Desk>,
    state: SettingsState,
) -> impl gpui::IntoElement + use<> {
    let show_style = std::env::var_os("MANCER_STYLEGUIDE").is_some();
    let section = match state.section {
        Section::Style if !show_style => Section::Appearance,
        other => other,
    };
    let fonts = cx.text_system().all_font_names();
    div()
        .flex_1()
        .min_h(px(0.))
        .min_w(px(0.))
        .size_full()
        .flex()
        .flex_row()
        .child(nav(cx, section, show_style))
        .child(page(desk, cx, section, &fonts))
}

fn nav(cx: &mut Context<Desk>, section: Section, show_style: bool) -> impl gpui::IntoElement {
    let mut column = div()
        .id("settings-nav")
        .w(px(200.))
        .h_full()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap_1()
        .p_2()
        .border_r_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().sidebar);
    for (label, page) in NAV {
        column = column.child(nav_row(cx, label, *page, section));
    }
    if show_style {
        column = column.child(nav_row(cx, "Style", Section::Style, section));
    }
    column
}

fn nav_row(
    cx: &mut Context<Desk>,
    label: &'static str,
    page: Section,
    current: Section,
) -> impl gpui::IntoElement {
    let active = page == current;
    let id: SharedString = format!("settings-nav-{label}").into();
    div()
        .id(id)
        .w_full()
        .h(px(32.))
        .px_2()
        .flex()
        .items_center()
        .rounded(cx.theme().radius)
        .text_sm()
        .cursor_pointer()
        .when(active, |row| {
            row.bg(cx.theme().list_active)
                .text_color(cx.theme().foreground)
        })
        .when(!active, |row| {
            row.text_color(cx.theme().muted_foreground)
                .hover(|row| row.bg(cx.theme().list_hover))
        })
        .on_click(cx.listener(move |desk, _, _, cx| {
            if page == Section::Setup {
                desk.open_setup();
                cx.notify();
                return;
            }
            desk.section = page;
            if page == Section::Models && desk.bot_builder.models.is_empty() {
                desk.request_bot_catalog();
            }
            if page == Section::Worktrees {
                desk.link.worktree_get();
            }
            if page == Section::Permissions {
                desk.link.permissions();
            }
            if page == Section::Rules {
                desk.link.rules();
            }
            if page == Section::Voice {
                desk.refresh_voice_devices(cx);
            }
            cx.notify();
        }))
        .child(label)
}

fn page(desk: &mut Desk, cx: &mut Context<Desk>, section: Section, fonts: &[String]) -> AnyElement {
    match section {
        Section::Appearance => appearance(cx, fonts, false).into_any_element(),
        Section::Editor => editor(cx).into_any_element(),
        Section::Features => features(cx, desk.features, false).into_any_element(),
        Section::Voice => {
            voice(cx, &desk.voice_devices, desk.voice_devices_loading, false).into_any_element()
        }
        Section::Permissions => permissions_page(desk, cx).into_any_element(),
        Section::Rules => rules_page(desk, cx).into_any_element(),
        Section::Models => models_page(desk, cx).into_any_element(),
        Section::Agents => {
            let names = desk
                .drafts
                .iter()
                .map(|draft| draft.name.read(cx).value().trim().to_string())
                .collect::<Vec<_>>();
            let error = desk.settings_error.clone();
            let from_cli = desk.settings_from_cli;
            agents(cx, &desk.drafts, &names, from_cli, &error, false).into_any_element()
        }
        Section::Bots => bot_builder::view(cx, &desk.bots, &desk.bot_builder).into_any_element(),
        Section::Worktrees => worktrees_page(desk, cx).into_any_element(),
        Section::Setup => div()
            .p_4()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child("Setup is open over the desk.")
            .into_any_element(),
        Section::Style => style_page(cx, desk.guide.as_ref()).into_any_element(),
    }
}

fn worktrees_page(desk: &Desk, cx: &mut Context<Desk>) -> impl gpui::IntoElement {
    let config = desk.worktree_config.clone().unwrap_or_default();
    let on = |flag: bool| {
        if flag {
            "on".to_string()
        } else {
            "off".to_string()
        }
    };
    let rows = [
        ("Default", config.default_mode),
        (
            "Directory",
            if config.dir.is_empty() {
                "~/.mancer/worktrees".to_string()
            } else {
                config.dir
            },
        ),
        ("Prefix", config.prefix),
        ("Submodules", config.submodules),
        ("Project scripts", on(config.allow_project_scripts)),
        ("Delete with the last thread", on(config.delete_with_thread)),
        ("Delete after merge", on(config.delete_merged)),
        ("Idle days", config.idle_days.to_string()),
        ("Settle days", config.settle_days.to_string()),
        ("Delete unchanged", on(config.delete_unchanged)),
        ("Keep dirty trees", on(config.keep_dirty)),
    ];
    let mut column = div()
        .id("settings-worktrees")
        .flex_1()
        .min_w(px(0.))
        .overflow_y_scroll()
        .p_4()
        .flex()
        .flex_col()
        .gap_2();
    column = column.child(
        div()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child("These values come from config.lua."),
    );
    for (label, value) in rows {
        column = column.child(
            div()
                .flex()
                .gap_2()
                .text_sm()
                .child(div().w(px(220.)).child(label))
                .child(value),
        );
    }
    if !desk.worktree_notice.is_empty() {
        column = column.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(desk.worktree_notice.clone()),
        );
    }
    column.child(
        button("worktree-delete-now")
            .label("Delete now")
            .small()
            .outline()
            .on_click(cx.listener(|desk, _, _, cx| {
                desk.worktree_notice.clear();
                desk.link.worktree_cleanup();
                cx.notify();
            })),
    )
}

pub(super) fn appearance(cx: &mut Context<Desk>, fonts: &[String], bare: bool) -> gpui::AnyElement {
    let names = theme_choices();
    let font_names = font_choices(fonts);
    let theme = theme_label();
    let ui_font = SharedString::from(prefs::current().font_family.clone());
    let mono_font = SharedString::from(prefs::current().mono_font_family.clone());
    let size = SharedString::from(prefs::current().text_size.as_str());
    let desk = cx.entity();
    let reset_desk = desk.clone();
    let body = div()
        .flex()
        .flex_col()
        .child(choice_row(
            cx,
            ChoiceSpec {
                title: "Theme",
                sentence: "Colors come from the theme file.",
                id: "settings-theme",
                options: names,
                current: theme,
                scrollable: true,
            },
            {
                let desk = desk.clone();
                move |value, _, cx| {
                    prefs::update(|prefs| prefs.theme = value.to_string());
                    apply_window(cx, &desk);
                }
            },
        ))
        .child(choice_row(
            cx,
            ChoiceSpec {
                title: "UI font",
                sentence: "Font for chat, menus, and labels. Theme default uses the theme file.",
                id: "settings-ui-font",
                options: font_names.clone(),
                current: ui_font,
                scrollable: true,
            },
            {
                let desk = desk.clone();
                move |value, _, cx| {
                    prefs::update(|prefs| prefs.font_family = value.to_string());
                    apply_window(cx, &desk);
                }
            },
        ))
        .child(choice_row(
            cx,
            ChoiceSpec {
                title: "Mono font",
                sentence: "Font for code, the editor, and the terminal. Theme default uses the theme file.",
                id: "settings-mono-font",
                options: font_names,
                current: mono_font,
                scrollable: true,
            },
            {
                let desk = desk.clone();
                move |value, _, cx| {
                    prefs::update(|prefs| prefs.mono_font_family = value.to_string());
                    apply_window(cx, &desk);
                }
            },
        ))
        .child(choice_row(
            cx,
            ChoiceSpec {
                title: "Text size",
                sentence: "Medium matches the size in the theme file.",
                id: "settings-text-size",
                options: vec![
                    ("small".into(), "Small".into()),
                    ("medium".into(), "Medium".into()),
                    ("large".into(), "Large".into()),
                ],
                current: size,
                scrollable: false,
            },
            {
                let desk = desk;
                move |value, _, cx| {
                    prefs::update(|prefs| prefs.text_size = TextSize::parse(value.as_ref()));
                    apply_window(cx, &desk);
                }
            },
        ));
    if bare {
        return body.into_any_element();
    }
    scroll_page(
        cx,
        "Appearance",
        appearance_dirty(),
        move |_, cx| {
            prefs::update(|prefs| {
                prefs.theme = crate::theme::DARK_NAME.to_string();
                prefs.font_family.clear();
                prefs.mono_font_family.clear();
                prefs.text_size = TextSize::Medium;
            });
            apply_window(cx, &reset_desk);
        },
        body,
    )
    .into_any_element()
}

fn editor(cx: &mut Context<Desk>) -> impl gpui::IntoElement {
    let desk = cx.entity();
    let reset_desk = desk.clone();
    let prefs = prefs::current();
    let size = prefs.tab_size;
    let body = div()
        .flex()
        .flex_col()
        .child(editor_switch(
            cx,
            "Line numbers",
            "Show a number on each line.",
            "settings-line-numbers",
            prefs.line_numbers,
            |prefs, on| prefs.line_numbers = on,
            desk.clone(),
        ))
        .child(editor_switch(
            cx,
            "Soft wrap",
            "Wrap a long line onto the next row.",
            "settings-soft-wrap",
            prefs.soft_wrap,
            |prefs, on| prefs.soft_wrap = on,
            desk.clone(),
        ))
        .child(editor_switch(
            cx,
            "Folding",
            "Show a control that folds a block.",
            "settings-folding",
            prefs.folding,
            |prefs, on| prefs.folding = on,
            desk.clone(),
        ))
        .child(tab_size_row(cx, size, desk.clone()))
        .child(editor_switch(
            cx,
            "Auto close",
            "Close a bracket or a quote as you type it.",
            "settings-auto-close",
            prefs.auto_close,
            |prefs, on| prefs.auto_close = on,
            desk.clone(),
        ))
        .child(editor_switch(
            cx,
            "Smart indent",
            "Indent a new line from the line above.",
            "settings-smart-indent",
            prefs.smart_indent,
            |prefs, on| prefs.smart_indent = on,
            desk,
        ));
    scroll_page(
        cx,
        "Editor",
        editor_dirty(),
        move |_, cx| {
            prefs::update(|prefs| {
                prefs.line_numbers = true;
                prefs.soft_wrap = true;
                prefs.folding = true;
                prefs.auto_close = true;
                prefs.smart_indent = true;
                prefs.tab_size = 2;
            });
            apply_window(cx, &reset_desk);
        },
        body,
    )
}

pub(super) fn features(
    cx: &mut Context<Desk>,
    flags: FeatureFlags,
    bare: bool,
) -> gpui::AnyElement {
    let desk = cx.entity();
    let body = div()
        .flex()
        .flex_col()
        .child(feature_row(
            cx,
            "Services",
            "Start and stop project services. Off stops a service that is running.",
            "settings-services",
            flags.services,
            |flags, on| flags.services = on,
            desk.clone(),
        ))
        .child(feature_row(
            cx,
            "Reviews",
            "Open a diff, accept it, or toss it. Off blocks those actions. Files stay on disk.",
            "settings-reviews",
            flags.reviews,
            |flags, on| flags.reviews = on,
            desk.clone(),
        ))
        .child(feature_row(
            cx,
            "Jobs",
            "Run saved jobs on a schedule. Off pauses the scheduler. Saved jobs stay.",
            "settings-jobs",
            flags.jobs,
            |flags, on| flags.jobs = on,
            desk.clone(),
        ))
        .child(feature_row(
            cx,
            "Bots",
            "Wake a saved bot. Off pauses every bot. Saved bots stay.",
            "settings-bots",
            flags.bots,
            |flags, on| flags.bots = on,
            desk,
        ));
    if bare {
        return body.into_any_element();
    }
    scroll_page(cx, "Features", false, |_, _| {}, body).into_any_element()
}

pub(super) fn voice_device_choices(
    devices: &[String],
    current: &str,
) -> Vec<(SharedString, SharedString)> {
    let mut items = vec![(SharedString::from(""), SharedString::from("System default"))];
    for name in devices {
        items.push((
            SharedString::from(name.clone()),
            SharedString::from(name.clone()),
        ));
    }
    let current = current.trim();
    if !current.is_empty() && !devices.iter().any(|name| name == current) {
        items.push((
            SharedString::from(current.to_string()),
            SharedString::from(format!("{current} (unavailable)")),
        ));
    }
    items
}

fn voice_dirty() -> bool {
    !prefs::current().voice_device.is_empty()
}

pub(super) fn voice(
    cx: &mut Context<Desk>,
    devices: &[String],
    loading: bool,
    bare: bool,
) -> gpui::AnyElement {
    let current = prefs::current().voice_device;
    let options = voice_device_choices(devices, &current);
    let desk = cx.entity();
    let reset_desk = desk.clone();
    let refresh_desk = desk.clone();
    let device_note = if loading {
        "Scanning input devices..."
    } else if devices.is_empty() {
        "No microphone input devices were detected."
    } else {
        "Scan again after connecting or removing a microphone."
    };
    let refresh_label = if loading { "Scanning..." } else { "Refresh" };
    let body = div()
        .flex()
        .flex_col()
        .child(choice_row(
            cx,
            ChoiceSpec {
                title: "Microphone",
                sentence: "Input device for composer voice recording. System default uses the host default.",
                id: "settings-voice-device",
                options,
                current: SharedString::from(current),
                scrollable: true,
            },
            move |value, _, cx| {
                prefs::update(|prefs| prefs.voice_device = value.to_string());
                desk.update(cx, |_, cx| cx.notify());
            },
        ))
        .child(field_row(
            cx,
            "Input devices",
            device_note,
            button("settings-voice-refresh")
                .label(refresh_label)
                .outline()
                .small()
                .disabled(loading)
                .on_click(move |_, _, cx| {
                    refresh_desk.update(cx, |desk, cx| {
                        desk.refresh_voice_devices(cx);
                    });
                }),
        ))
        .child(
            div()
                .pt_3()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("Voice transcription uses the SuperGlue gateway or an OpenAI, Groq, or xAI key from the environment or ~/.mancer/credentials."),
        );
    if bare {
        return body.into_any_element();
    }
    scroll_page(
        cx,
        "Voice",
        voice_dirty(),
        move |_, cx| {
            prefs::update(|prefs| prefs.voice_device.clear());
            reset_desk.update(cx, |_, cx| cx.notify());
        },
        body,
    )
    .into_any_element()
}

const ASK_CHOICES: &[(&str, &str)] = &[
    ("everything", "Everything"),
    ("files", "File changes"),
    ("network", "Network"),
    ("files_and_network", "Files and network"),
    ("allow_all", "Allow all"),
];

fn permissions_page(desk: &Desk, cx: &mut Context<Desk>) -> impl gpui::IntoElement {
    let entity = cx.entity();
    let current = SharedString::from(desk.ask_mode.as_str());
    let options = ASK_CHOICES
        .iter()
        .map(|(value, label)| (SharedString::from(*value), SharedString::from(*label)))
        .collect();
    let body = div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child("Choose when a tool opens a permission card. A shell command asks only for Everything. A human lock still asks. A deny rule still blocks the tool."),
        )
        .child(choice_row(
            cx,
            ChoiceSpec {
                title: "When to ask",
                sentence: "File changes cover write, patch, and delete. Network covers fetch.",
                id: "settings-ask-mode",
                options,
                current,
                scrollable: false,
            },
            move |value, _, cx| {
                let Some(mode) = AskMode::parse(value.as_ref()) else {
                    return;
                };
                entity.update(cx, |desk, cx| {
                    desk.ask_mode = mode;
                    desk.link.permissions_set(mode);
                    cx.notify();
                });
            },
        ));
    scroll_page(cx, "Permissions", false, |_, _| {}, body)
}

/// The open rule editor on the Rules page.
pub(super) struct RulePane {
    pub(super) rules: Vec<PromptRule>,
    pub(super) loaded: bool,
    pub(super) error: String,
    pub(super) open: bool,
    pub(super) mode: RuleApply,
    pub(super) origin: String,
    pub(super) editable: bool,
    pub(super) id: Entity<InputState>,
    pub(super) extra: Entity<InputState>,
    pub(super) body: Entity<TextareaState>,
}

impl RulePane {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Desk>) -> Self {
        Self {
            rules: Vec::new(),
            loaded: false,
            error: String::new(),
            open: false,
            mode: RuleApply::Always,
            origin: String::new(),
            editable: true,
            id: cx.new(|cx| InputState::new(window, cx).placeholder("name")),
            extra: cx.new(|cx| InputState::new(window, cx).placeholder("description or paths")),
            body: cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(2, 8)
                    .placeholder("Rule text")
            }),
        }
    }
}

const RULE_CHOICES: &[(&str, &str)] = &[
    ("always", "Always apply"),
    ("choice", "LLM choice"),
    ("paths", "Paths"),
];

fn rules_page(desk: &Desk, cx: &mut Context<Desk>) -> impl gpui::IntoElement {
    let entity = cx.entity();
    let pane = &desk.rule_pane;
    let mut body = div().flex().flex_col().gap_1().child(
        div()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child("A rule joins the prompt for every Harn agent."),
    );
    if !pane.error.is_empty() {
        body = body.child(Alert::error("settings-rules-error", pane.error.clone()));
    }
    if !pane.loaded {
        body = body.child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child("The rule list is loading."),
        );
    } else if pane.rules.is_empty() && !pane.open {
        body = body.child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child("No rules yet."),
        );
    }
    for (index, rule) in pane.rules.iter().enumerate() {
        let selected = pane.open && pane.origin == rule.id && pane.editable == rule.editable;
        let label = format!("{}  {}", rule.id, rule_mode_label(rule.mode));
        let shown = if rule.editable {
            label
        } else {
            format!("{label}  project")
        };
        let picked = rule.clone();
        let row_desk = entity.clone();
        body = body.child(
            div()
                .id(SharedString::from(format!("settings-rule-{index}")))
                .w_full()
                .px_2()
                .py_0p5()
                .rounded(cx.theme().radius)
                .text_sm()
                .cursor_pointer()
                .when(selected, |row| row.bg(cx.theme().list_active))
                .when(!selected, |row| {
                    row.hover(|row| row.bg(cx.theme().list_hover))
                })
                .on_click(move |_, window, cx| {
                    let picked = picked.clone();
                    row_desk.update(cx, |desk, cx| {
                        desk.open_rule(&picked, window, cx);
                        cx.notify();
                    });
                })
                .child(shown),
        );
    }
    body = body.child(
        div().child(
            button("settings-add-rule")
                .label("Add rule")
                .icon(IconName::Plus)
                .small()
                .ghost()
                .on_click(cx.listener(|desk, _, window, cx| {
                    desk.add_rule(window, cx);
                    cx.notify();
                })),
        ),
    );
    if pane.open {
        body = body.child(rule_editor(desk, cx));
    }
    scroll_page(cx, "Rules", false, |_, _| {}, body)
}

fn rule_editor(desk: &Desk, cx: &mut Context<Desk>) -> impl gpui::IntoElement {
    let pane = &desk.rule_pane;
    let mut column = div()
        .id("settings-rule-editor")
        .debug_selector(|| "settings-rule-editor".to_string())
        .w_full()
        .flex()
        .flex_col()
        .gap_2()
        .pt_1();
    if pane.editable {
        let id_state = pane.id.clone();
        let body_state = pane.body.clone();
        let mut top = div()
            .w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(
                field_slot(id_state.clone())
                    .id("settings-rule-name")
                    .debug_selector(|| "settings-rule-name".to_string())
                    .w(px(180.))
                    .flex_none(),
            )
            .child(rule_mode_button(cx, pane.mode));
        if pane.mode == RuleApply::Choice || pane.mode == RuleApply::Paths {
            let extra_state = pane.extra.clone();
            top = top.child(
                crate::clipboard::primary_input(
                    extra_state.clone(),
                    Input::new(&extra_state).small(),
                )
                .id("settings-rule-extra")
                .debug_selector(|| "settings-rule-extra".to_string())
                .flex_1()
                .min_w(px(160.)),
            );
        }
        column = column.child(top).child(
            crate::clipboard::primary_input(body_state.clone(), Textarea::new(&body_state).small())
                .w_full(),
        );
        let mut actions = div().flex().items_center().gap_2().child(
            button("settings-save-rule")
                .label("Save")
                .small()
                .primary()
                .on_click(cx.listener(|desk, _, _, cx| {
                    desk.save_rule(cx);
                    cx.notify();
                })),
        );
        if !pane.origin.is_empty() {
            actions = actions.child(
                button("settings-remove-rule")
                    .label("Remove")
                    .small()
                    .outline()
                    .on_click(cx.listener(|desk, _, _, cx| {
                        desk.remove_rule();
                        cx.notify();
                    })),
            );
        }
        column = column.child(actions);
    } else if let Some(rule) = pane
        .rules
        .iter()
        .find(|rule| rule.id == pane.origin && !rule.editable)
    {
        column = column
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("A project rule stays in the project folder."),
            )
            .child(
                div()
                    .text_sm()
                    .child(format!("{}  {}", rule.id, rule_mode_label(rule.mode))),
            );
        if rule.mode == RuleApply::Choice && !rule.description.is_empty() {
            column = column.child(div().text_sm().child(rule.description.clone()));
        }
        if rule.mode == RuleApply::Paths && !rule.paths.is_empty() {
            column = column.child(div().text_sm().child(rule.paths.join(", ")));
        }
        column = column.child(div().text_sm().child(rule.body.clone()));
    }
    column
}

fn rule_mode_button(cx: &mut Context<Desk>, mode: RuleApply) -> impl gpui::IntoElement + use<> {
    let current = SharedString::from(mode.as_str());
    let label = SharedString::from(rule_mode_label(mode));
    let options = RULE_CHOICES
        .iter()
        .map(|(value, label)| (SharedString::from(*value), SharedString::from(*label)))
        .collect::<Vec<_>>();
    let desk = cx.entity();
    div()
        .id("settings-rule-mode-wrap")
        .debug_selector(|| "settings-rule-mode".to_string())
        .child(
            button("settings-rule-mode")
                .label(label)
                .dropdown_caret(true)
                .outline()
                .small()
                .accessibility_label(format!("Mode: {}", rule_mode_label(mode)))
                .dropdown_menu_with_anchor(gpui::Anchor::TopLeft, move |menu, _, _| {
                    let desk = desk.clone();
                    menu_rows(
                        menu,
                        &options,
                        current.as_ref(),
                        false,
                        move |value, _, cx| {
                            let Some(mode) = RuleApply::parse(value.as_ref()) else {
                                return;
                            };
                            desk.update(cx, |desk, cx| {
                                desk.rule_pane.mode = mode;
                                cx.notify();
                            });
                        },
                    )
                }),
        )
}

fn rule_mode_label(mode: RuleApply) -> &'static str {
    match mode {
        RuleApply::Always => "Always apply",
        RuleApply::Choice => "LLM choice",
        RuleApply::Paths => "Paths",
    }
}

fn models_page(desk: &Desk, cx: &mut Context<Desk>) -> impl gpui::IntoElement {
    let entity = cx.entity();
    let reset_desk = entity.clone();
    let query = desk.model_query.read(cx).value().to_string();
    let allow = prefs::current().picker_models;
    let rows = super::pane::model_settings_rows(&desk.bot_builder.models, &[], &allow);
    let shown = super::pane::menu_hits(&rows, &query);
    let query_state = desk.model_query.clone();
    let mut body = div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child("Checked models stay in the Mancer picker. An agent keeps its own list. An empty list shows every Mancer model."),
        )
        .child(crate::clipboard::primary_input(
            query_state.clone(),
            Input::new(&query_state).small(),
        ));
    if rows.is_empty() {
        body = body.child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child("The model catalog is loading."),
        );
    } else if shown.is_empty() {
        body = body.child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child("No models match the search."),
        );
    } else {
        for id in shown {
            let checked = allow.iter().any(|model| model == &id);
            let toggle_id = id.clone();
            let desk_for_check = entity.clone();
            body = body.child(
                Checkbox::new(SharedString::from(format!("settings-model-{id}")))
                    .checked(checked)
                    .label(SharedString::from(id))
                    .cursor_pointer()
                    .on_click(move |_, _, cx| {
                        desk_for_check.update(cx, |desk, cx| {
                            toggle_picker_model(desk, &toggle_id);
                            cx.notify();
                        });
                    }),
            );
        }
    }
    let show_reset = !allow.is_empty();
    scroll_page(
        cx,
        "Models",
        show_reset,
        move |_, cx| {
            reset_desk.update(cx, |desk, cx| {
                prefs::update(|prefs| prefs.picker_models.clear());
                desk.pickers_dirty = true;
                desk.bot_builder.pickers_dirty = true;
                cx.notify();
            });
        },
        body,
    )
}

fn toggle_picker_model(desk: &mut Desk, id: &str) {
    prefs::update(|prefs| {
        if let Some(index) = prefs.picker_models.iter().position(|model| model == id) {
            prefs.picker_models.remove(index);
        } else {
            prefs.picker_models.push(id.to_string());
        }
    });
    desk.pickers_dirty = true;
    desk.bot_builder.pickers_dirty = true;
}

fn scroll_page<R, E>(
    cx: &mut Context<Desk>,
    title: &'static str,
    show_reset: bool,
    reset: R,
    body: E,
) -> impl gpui::IntoElement
where
    R: Fn(&gpui::ClickEvent, &mut gpui::App) + 'static,
    E: gpui::IntoElement,
{
    div()
        .id(SharedString::from(format!("settings-page-{title}")))
        .flex_1()
        .min_w(px(0.))
        .min_h(px(0.))
        .h_full()
        .overflow_y_scroll()
        .p_4()
        .flex()
        .flex_col()
        .gap_1()
        .child(page_head(cx, title, show_reset, reset))
        .child(body)
}

fn page_head<R>(
    cx: &mut Context<Desk>,
    title: &'static str,
    show_reset: bool,
    reset: R,
) -> impl gpui::IntoElement + use<R>
where
    R: Fn(&gpui::ClickEvent, &mut gpui::App) + 'static,
{
    div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .pb_2()
        .child(
            div()
                .text_sm()
                .font_semibold()
                .text_color(cx.theme().foreground)
                .child(title),
        )
        .when(show_reset, |row| {
            row.child(
                icon_button(SharedString::from(format!("settings-reset-{title}")))
                    .icon(IconName::Undo2)
                    .xsmall()
                    .ghost()
                    .tooltip("Reset")
                    .on_click(cx.listener(move |_, event, _, cx| reset(event, cx))),
            )
        })
}

struct ChoiceSpec {
    title: &'static str,
    sentence: &'static str,
    id: &'static str,
    options: Vec<(SharedString, SharedString)>,
    current: SharedString,
    scrollable: bool,
}

fn choice_row<P>(
    cx: &mut Context<Desk>,
    spec: ChoiceSpec,
    on_pick: P,
) -> impl gpui::IntoElement + use<P>
where
    P: Fn(SharedString, &mut Window, &mut gpui::App) + 'static,
{
    let ChoiceSpec {
        title,
        sentence,
        id,
        options,
        current,
        scrollable,
    } = spec;
    let label = options
        .iter()
        .find(|(value, _)| value == &current)
        .map(|(_, label)| label.clone())
        .unwrap_or_else(|| current.clone());
    let access = format!("{title}: {label}");
    let on_pick = std::rc::Rc::new(on_pick);
    let trigger = button(id)
        .label(label)
        .dropdown_caret(true)
        .outline()
        .small()
        .accessibility_label(access);
    field_row(
        cx,
        title,
        sentence,
        trigger.dropdown_menu_with_anchor(gpui::Anchor::TopRight, move |menu, _, _| {
            let on_pick = on_pick.clone();
            menu_rows(
                menu,
                &options,
                current.as_ref(),
                scrollable,
                move |value, window, cx| on_pick(value, window, cx),
            )
        }),
    )
}

fn switch_row<W>(
    cx: &mut Context<Desk>,
    title: &'static str,
    sentence: &'static str,
    id: &'static str,
    on: bool,
    write: W,
) -> impl gpui::IntoElement + use<W>
where
    W: Fn(bool, &mut Window, &mut gpui::App) + 'static,
{
    field_row(
        cx,
        title,
        sentence,
        Switch::new(id)
            .accessibility_label(title)
            .checked(on)
            .cursor_pointer()
            .on_click(move |checked: &bool, window, cx| write(*checked, window, cx)),
    )
}

fn editor_switch(
    cx: &mut Context<Desk>,
    title: &'static str,
    sentence: &'static str,
    id: &'static str,
    on: bool,
    write: fn(&mut prefs::WindowPrefs, bool),
    desk: Entity<Desk>,
) -> impl gpui::IntoElement + use<> {
    switch_row(cx, title, sentence, id, on, move |on, _, cx| {
        prefs::update(|prefs| write(prefs, on));
        apply_window(cx, &desk);
    })
}

fn feature_row(
    cx: &mut Context<Desk>,
    title: &'static str,
    sentence: &'static str,
    id: &'static str,
    on: bool,
    write: fn(&mut FeatureFlags, bool),
    desk: Entity<Desk>,
) -> impl gpui::IntoElement + use<> {
    switch_row(cx, title, sentence, id, on, move |on, _, cx| {
        desk.update(cx, |desk, cx| {
            write(&mut desk.features, on);
            let flags = desk.features;
            desk.link.features_set(flags);
            cx.emit(DeskEvent::SyncFeatures);
            cx.notify();
        });
    })
}

fn tab_size_row(
    cx: &mut Context<Desk>,
    size: u8,
    desk: Entity<Desk>,
) -> impl gpui::IntoElement + use<> {
    field_row(
        cx,
        "Tab size",
        "Spaces for one tab stop. The range is 1 to 8.",
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                icon_button("settings-tab-minus")
                    .icon(IconName::Minus)
                    .xsmall()
                    .ghost()
                    .disabled(size <= 1)
                    .on_click({
                        let desk = desk.clone();
                        cx.listener(move |_, _, _, cx| {
                            let next = prefs::current().tab_size.saturating_sub(1);
                            set_tab_size(next, &desk, cx);
                        })
                    }),
            )
            .child(
                div()
                    .w(px(24.))
                    .text_center()
                    .text_sm()
                    .child(size.to_string()),
            )
            .child(
                icon_button("settings-tab-plus")
                    .icon(IconName::Plus)
                    .xsmall()
                    .ghost()
                    .disabled(size >= 8)
                    .on_click(cx.listener(move |_, _, _, cx| {
                        let next = prefs::current().tab_size.saturating_add(1);
                        set_tab_size(next, &desk, cx);
                    })),
            ),
    )
}

fn set_tab_size(size: u8, desk: &Entity<Desk>, cx: &mut gpui::App) {
    let size = size.clamp(1, 8);
    prefs::update(|prefs| prefs.tab_size = size);
    apply_window(cx, desk);
}

fn field_row(
    cx: &gpui::App,
    title: &'static str,
    sentence: &'static str,
    control: impl gpui::IntoElement,
) -> gpui::Div {
    div()
        .w_full()
        .py_3()
        .flex()
        .items_center()
        .justify_between()
        .gap_4()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().foreground)
                        .child(title),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(sentence),
                ),
        )
        .child(control)
}

fn theme_choices() -> Vec<(SharedString, SharedString)> {
    crate::theme::catalog()
        .names()
        .into_iter()
        .map(|name| (SharedString::from(name.clone()), SharedString::from(name)))
        .collect()
}

fn theme_label() -> SharedString {
    let saved = prefs::current().theme;
    SharedString::from(crate::theme::catalog().resolve(&saved).name.clone())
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

fn appearance_dirty() -> bool {
    let prefs = prefs::current();
    let theme = crate::theme::catalog().resolve(&prefs.theme).name.clone();
    theme != crate::theme::DARK_NAME
        || !prefs.font_family.is_empty()
        || !prefs.mono_font_family.is_empty()
        || prefs.text_size != TextSize::Medium
}

fn editor_dirty() -> bool {
    let prefs = prefs::current();
    !(prefs.line_numbers
        && prefs.soft_wrap
        && prefs.folding
        && prefs.auto_close
        && prefs.smart_indent
        && prefs.tab_size == 2)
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

pub(super) fn agents(
    cx: &mut Context<Desk>,
    drafts: &[AgentDraft],
    names: &[String],
    from_cli: bool,
    error: &str,
    bare: bool,
) -> impl gpui::IntoElement + use<> {
    let mut body = div()
        .id("settings-agents")
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap_2();
    if !bare {
        body = body.flex_1().h_full().overflow_y_scroll().p_4().child(
            div()
                .text_sm()
                .font_semibold()
                .text_color(cx.theme().foreground)
                .child("Agents"),
        );
        body = body.child(agent_notes(cx));
    } else {
        body = body.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(
                "This list does not store API keys. Log in with each CLI before the first prompt.",
            ),
        );
    }
    if from_cli {
        body = body.child(Alert::warning(
            "settings-cli-warning",
            "This list comes from --agent. Stop mancerd and start it without --agent.",
        ));
    }
    if !error.is_empty() {
        body = body.child(Alert::error("settings-error", error.to_string()));
    }
    let mut rows = div().flex().flex_col();
    if !drafts.is_empty() {
        rows = rows.child(agent_head(cx));
    }
    for (index, draft) in drafts.iter().enumerate() {
        rows = rows.child(agent_row(cx, index, draft, from_cli));
    }
    body = body.child(rows);
    if !from_cli {
        body = body.child(preset_row(cx, names));
        if !bare {
            body =
                body.child(
                    div().child(button("save-agents").label("Save").primary().on_click(
                        cx.listener(|desk, _, _, cx| {
                            desk.save_agents(cx);
                            cx.notify();
                        }),
                    )),
                );
        }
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

fn agent_notes(cx: &mut Context<Desk>) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child("Each row is a name, a program, and its arguments. This page does not store API keys.")
        .child("Claude Code runs claude-agent-acp. Codex runs codex-acp. Cursor runs agent acp.")
        .child("Log in with that CLI before the first prompt. A missing package is installed with npm.")
}

fn agent_head(cx: &gpui::App) -> gpui::Div {
    div()
        .w_full()
        .flex()
        .items_center()
        .gap_2()
        .pb_1()
        .child(agent_col_name().child(field_label(cx, "Name")))
        .child(agent_col_program().child(field_label(cx, "Program")))
        .child(agent_col_args().child(field_label(cx, "Arguments")))
        .child(div().w(px(88.)).flex_shrink_0())
}

fn agent_col_name() -> gpui::Div {
    div().w(px(160.)).flex_shrink_0().min_w(px(0.))
}

fn agent_col_program() -> gpui::Div {
    div().flex_1().min_w(px(140.))
}

fn agent_col_args() -> gpui::Div {
    div().flex_1().min_w(px(120.))
}

fn agent_row(
    cx: &mut Context<Desk>,
    index: usize,
    draft: &AgentDraft,
    from_cli: bool,
) -> impl gpui::IntoElement + use<> {
    let mut args = div()
        .id(SharedString::from(format!("settings-agent-args-{index}")))
        .debug_selector(move || format!("settings-agent-args-{index}"))
        .w_full()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_1();
    for (arg_index, field) in draft.args.iter().enumerate() {
        args = args.child(field_slot(field.clone()).w(px(112.)).flex_none());
        if !from_cli {
            let row = index;
            args = args.child(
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
    if !from_cli {
        let row = index;
        args = args.child(
            icon_button(SharedString::from(format!("add-arg-{index}")))
                .icon(IconName::Plus)
                .xsmall()
                .ghost()
                .on_click(cx.listener(move |desk, _, window, cx| {
                    desk.add_argument(row, window, cx);
                    cx.notify();
                })),
        );
    }
    let mut end = div()
        .w(px(88.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_end()
        .gap_1();
    if !draft.state.is_empty() {
        end = end.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(draft.state.clone()),
        );
    }
    if !from_cli {
        let row = index;
        end = end.child(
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
        .id(SharedString::from(format!("settings-agent-row-{index}")))
        .debug_selector(move || format!("settings-agent-row-{index}"))
        .w_full()
        .min_w(px(0.))
        .py_1()
        .flex()
        .flex_col()
        .gap_1()
        .border_b_1()
        .border_color(cx.theme().border);
    let line = div()
        .w_full()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(
            agent_col_name().child(
                field_slot(draft.name.clone())
                    .id(SharedString::from(format!("settings-agent-name-{index}")))
                    .debug_selector(move || format!("settings-agent-name-{index}"))
                    .w_full(),
            ),
        )
        .child(
            agent_col_program().child(
                field_slot(draft.program.clone())
                    .id(SharedString::from(format!(
                        "settings-agent-program-{index}"
                    )))
                    .debug_selector(move || format!("settings-agent-program-{index}"))
                    .w_full(),
            ),
        )
        .child(agent_col_args().child(args))
        .child(end);
    block = block.child(line);
    if !draft.error.is_empty() {
        block = block.child(Alert::error(
            SharedString::from(format!("agent-error-{index}")),
            draft.error.clone(),
        ));
    }
    block
}

fn field_label(cx: &gpui::App, text: &'static str) -> gpui::Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text)
}

fn field_slot(field: Entity<InputState>) -> gpui::Div {
    crate::clipboard::primary_input(field.clone(), Input::new(&field).small())
        .flex_1()
        .min_w(px(0.))
}

impl Desk {
    /// Open the Models page.
    ///
    /// Focus leaves the model menu first, so the menu closes.
    pub(super) fn open_model_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.composer.focus_handle(cx).focus(window, cx);
        self.section = Section::Models;
        if self.bot_builder.models.is_empty() {
            self.request_bot_catalog();
        }
        self.open_settings(window, cx);
        cx.notify();
    }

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
                if self.setup_advance_agents {
                    self.setup_advance_agents = false;
                    self.setup_error.clear();
                    self.advance_setup(cx);
                } else {
                    cx.emit(DeskEvent::NotifySuccess("Agents saved.".into()));
                }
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
                if !self.setup_open {
                    cx.emit(DeskEvent::NotifyError(message.into()));
                }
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

#[cfg(test)]
mod tests {
    use gpui::SharedString;
    use mancer_protocol::{PromptRule, RuleApply};

    use super::voice_device_choices;

    #[test]
    fn voice_device_choices_include_system_default_and_missing_saved_device() {
        let devices = vec!["Built-in Mic".to_string(), "Headset Mic".to_string()];
        assert_eq!(
            voice_device_choices(&devices, ""),
            vec![
                (SharedString::from(""), SharedString::from("System default")),
                (
                    SharedString::from("Built-in Mic"),
                    SharedString::from("Built-in Mic"),
                ),
                (
                    SharedString::from("Headset Mic"),
                    SharedString::from("Headset Mic"),
                ),
            ]
        );
        assert_eq!(
            voice_device_choices(&devices, "USB Mic"),
            vec![
                (SharedString::from(""), SharedString::from("System default")),
                (
                    SharedString::from("Built-in Mic"),
                    SharedString::from("Built-in Mic"),
                ),
                (
                    SharedString::from("Headset Mic"),
                    SharedString::from("Headset Mic"),
                ),
                (
                    SharedString::from("USB Mic"),
                    SharedString::from("USB Mic (unavailable)"),
                ),
            ]
        );
    }

    #[gpui::test]
    fn agents_page_keeps_name_program_and_arguments_on_one_row(cx: &mut gpui::TestAppContext) {
        use crate::session::Link;
        use gpui::{Context, Entity, Render, Window, div, prelude::*, px};

        struct AgentsProbe {
            desk: Entity<crate::desk::Desk>,
        }

        impl Render for AgentsProbe {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let page = self.desk.update(cx, |desk, cx| {
                    let names = desk
                        .drafts
                        .iter()
                        .map(|draft| draft.name.read(cx).value().trim().to_string())
                        .collect::<Vec<_>>();
                    super::agents(cx, &desk.drafts, &names, false, "", true).into_any_element()
                });
                div().w(px(900.)).h(px(640.)).child(page)
            }
        }

        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::theme::apply_mancer_theme(cx);
        });

        let (view, cx) = cx.add_window_view(|window, cx| {
            let desk = cx.new(|cx| crate::desk::Desk::build_for_window(Link::pair().0, window, cx));
            desk.update(cx, |desk, cx| {
                desk.drafts = vec![
                    desk.make_draft("harn", "harn", ["acp"], "running", "", window, cx),
                    desk.make_draft(
                        "claude-code",
                        "claude-agent-acp",
                        std::iter::empty(),
                        "running",
                        "",
                        window,
                        cx,
                    ),
                    desk.make_draft(
                        "codex",
                        "codex-acp",
                        std::iter::empty(),
                        "running",
                        "",
                        window,
                        cx,
                    ),
                    desk.make_draft("cursor", "agent", ["acp"], "running", "", window, cx),
                ];
            });
            AgentsProbe { desk }
        });
        let _ = view;
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });

        let rows = [
            (
                "settings-agent-row-0",
                "settings-agent-name-0",
                "settings-agent-program-0",
                "settings-agent-args-0",
            ),
            (
                "settings-agent-row-1",
                "settings-agent-name-1",
                "settings-agent-program-1",
                "settings-agent-args-1",
            ),
            (
                "settings-agent-row-2",
                "settings-agent-name-2",
                "settings-agent-program-2",
                "settings-agent-args-2",
            ),
            (
                "settings-agent-row-3",
                "settings-agent-name-3",
                "settings-agent-program-3",
                "settings-agent-args-3",
            ),
        ];
        for (index, (row_id, name_id, program_id, args_id)) in rows.into_iter().enumerate() {
            let row = cx
                .debug_bounds(row_id)
                .unwrap_or_else(|| panic!("agent row {index} missing"));
            let name = cx
                .debug_bounds(name_id)
                .unwrap_or_else(|| panic!("agent name {index} missing"));
            let program = cx
                .debug_bounds(program_id)
                .unwrap_or_else(|| panic!("agent program {index} missing"));
            let args = cx
                .debug_bounds(args_id)
                .unwrap_or_else(|| panic!("agent arguments {index} missing"));
            assert!(
                row.size.height <= px(48.),
                "agent row {index} is too tall: {row:?}"
            );
            assert!(
                (name.origin.y - program.origin.y).abs() <= px(2.),
                "name and program left one row: name={name:?} program={program:?}"
            );
            assert!(
                (name.origin.y - args.origin.y).abs() <= px(2.),
                "name and arguments left one row: name={name:?} args={args:?}"
            );
        }
    }

    #[gpui::test]
    fn rules_editor_keeps_name_and_mode_on_one_row(cx: &mut gpui::TestAppContext) {
        use crate::session::Link;
        use gpui::{Context, Entity, Render, Window, div, prelude::*, px};

        struct RulesProbe {
            desk: Entity<crate::desk::Desk>,
        }

        impl Render for RulesProbe {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let page = self.desk.update(cx, |desk, cx| {
                    super::rules_page(desk, cx).into_any_element()
                });
                div().w(px(900.)).h(px(640.)).child(page)
            }
        }

        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::theme::apply_mancer_theme(cx);
        });

        let rule = PromptRule {
            id: "style".into(),
            mode: RuleApply::Always,
            description: String::new(),
            paths: Vec::new(),
            body: "Keep the reply short.".into(),
            editable: true,
        };
        let (view, cx) = cx.add_window_view(|window, cx| {
            let desk = cx.new(|cx| crate::desk::Desk::build_for_window(Link::pair().0, window, cx));
            desk.update(cx, |desk, cx| {
                desk.rule_pane.loaded = true;
                desk.rule_pane.rules = vec![rule.clone()];
                desk.open_rule(&rule, window, cx);
            });
            RulesProbe { desk }
        });
        let _ = view;
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });

        let Some(name) = cx.debug_bounds("settings-rule-name") else {
            panic!("rule name missing");
        };
        let Some(mode) = cx.debug_bounds("settings-rule-mode") else {
            panic!("rule mode missing");
        };
        let Some(editor) = cx.debug_bounds("settings-rule-editor") else {
            panic!("rule editor missing");
        };
        assert!(
            editor.size.height <= px(160.),
            "rule editor is too tall: {editor:?}"
        );
        assert!(
            (name.origin.y - mode.origin.y).abs() <= px(4.),
            "name and mode left one row: name={name:?} mode={mode:?}"
        );
    }
}
