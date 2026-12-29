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

mod agent;
mod appearance_voice;
mod draft;
mod editor_rule;
mod page_model;
mod row;
mod setting_field;

pub(super) use agent::agents;
#[cfg(test)]
pub(super) use appearance_voice::voice_device_choices;
pub(super) use appearance_voice::{RulePane, appearance, voice};
use editor_rule::editor;
use page_model::{models_page, permissions_page, rules_page, style_page};
pub(super) use setting_field::features;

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

#[cfg(test)]
mod tests;
