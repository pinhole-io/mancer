//! Settings pane. Appearance, editor, features, models, agents, and bots.

use crate::control::{button, icon_button, menu_rows};
use gpui::{
    AnyElement, Context, Entity, Focusable as _, SharedString, Window, div, prelude::*, px,
};
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _, StyledExt as _,
};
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
    Editor,
    Features,
    Models,
    Agents,
    Bots,
    Worktrees,
    Behavior,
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
    ("Models", Section::Models),
    ("Agents", Section::Agents),
    ("Bots", Section::Bots),
    ("Worktrees", Section::Worktrees),
    ("Behavior", Section::Behavior),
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
            desk.section = page;
            if page == Section::Models && desk.bot_builder.models.is_empty() {
                desk.request_bot_catalog();
            }
            if page == Section::Worktrees {
                desk.link.worktree_get();
            }
            cx.notify();
        }))
        .child(label)
}

fn page(desk: &mut Desk, cx: &mut Context<Desk>, section: Section, fonts: &[String]) -> AnyElement {
    match section {
        Section::Appearance => appearance(cx, fonts).into_any_element(),
        Section::Editor => editor(cx).into_any_element(),
        Section::Features => features(cx, desk.features).into_any_element(),
        Section::Models => models_page(desk, cx).into_any_element(),
        Section::Agents => {
            let names = desk
                .drafts
                .iter()
                .map(|draft| draft.name.read(cx).value().trim().to_string())
                .collect::<Vec<_>>();
            let error = desk.settings_error.clone();
            let from_cli = desk.settings_from_cli;
            agents(cx, &desk.drafts, &names, from_cli, &error).into_any_element()
        }
        Section::Bots => bot_builder::view(cx, &desk.bots, &desk.bot_builder).into_any_element(),
        Section::Worktrees => worktrees_page(desk, cx).into_any_element(),
        Section::Behavior => behavior_page(desk, cx).into_any_element(),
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

fn behavior_page(desk: &Desk, cx: &mut Context<Desk>) -> impl gpui::IntoElement {
    let mut column = div()
        .id("settings-behavior")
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
            .child("Show a Harn behavior proposal, then copy it into the Harn config."),
    );
    column = column.child(Input::new(&desk.behavior_id).small());
    column = column.child(
        div()
            .flex()
            .gap_2()
            .child(
                button("behavior-show")
                    .label("Show")
                    .small()
                    .outline()
                    .on_click(cx.listener(|desk, _, _, cx| {
                        let id = desk.behavior_id.read(cx).value().trim().to_string();
                        desk.behavior_error.clear();
                        desk.link.behavior_show(id);
                        cx.notify();
                    })),
            )
            .child(
                button("behavior-adopt")
                    .label("Adopt")
                    .small()
                    .outline()
                    .on_click(cx.listener(|desk, _, _, cx| {
                        let id = desk.behavior_id.read(cx).value().trim().to_string();
                        desk.behavior_error.clear();
                        desk.link.behavior_adopt(id);
                        cx.notify();
                    })),
            ),
    );
    if !desk.behavior_error.is_empty() {
        column = column.child(
            div()
                .text_sm()
                .text_color(cx.theme().danger)
                .child(desk.behavior_error.clone()),
        );
    }
    if !desk.behavior_text.is_empty() {
        column = column.child(
            div()
                .text_sm()
                .whitespace_normal()
                .child(desk.behavior_text.clone()),
        );
    }
    column
}

fn appearance(cx: &mut Context<Desk>, fonts: &[String]) -> impl gpui::IntoElement {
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
            "Theme",
            "Colors come from the theme file.",
            "settings-theme",
            names,
            theme,
            true,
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
            "UI font",
            "Font for chat, menus, and labels. Theme default uses the theme file.",
            "settings-ui-font",
            font_names.clone(),
            ui_font,
            true,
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
            "Mono font",
            "Font for code, the editor, and the terminal. Theme default uses the theme file.",
            "settings-mono-font",
            font_names,
            mono_font,
            true,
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
            "Text size",
            "Medium matches the size in the theme file.",
            "settings-text-size",
            vec![
                ("small".into(), "Small".into()),
                ("medium".into(), "Medium".into()),
                ("large".into(), "Large".into()),
            ],
            size,
            false,
            {
                let desk = desk;
                move |value, _, cx| {
                    prefs::update(|prefs| prefs.text_size = TextSize::parse(value.as_ref()));
                    apply_window(cx, &desk);
                }
            },
        ));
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

fn features(cx: &mut Context<Desk>, flags: FeatureFlags) -> impl gpui::IntoElement {
    let desk = cx.entity();
    let body = div()
        .flex()
        .flex_col()
        .child(feature_row(
            cx,
            "Services",
            "Run project services and allow start.",
            "settings-services",
            flags.services,
            |flags, on| flags.services = on,
            desk.clone(),
        ))
        .child(feature_row(
            cx,
            "Reviews",
            "Open, accept, and toss review diffs.",
            "settings-reviews",
            flags.reviews,
            |flags, on| flags.reviews = on,
            desk.clone(),
        ))
        .child(feature_row(
            cx,
            "Jobs",
            "Run the scheduler and allow a job save.",
            "settings-jobs",
            flags.jobs,
            |flags, on| flags.jobs = on,
            desk.clone(),
        ))
        .child(feature_row(
            cx,
            "Bots",
            "Wake a saved bot.",
            "settings-bots",
            flags.bots,
            |flags, on| flags.bots = on,
            desk,
        ));
    scroll_page(cx, "Features", false, |_, _| {}, body)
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

fn choice_row<P>(
    cx: &mut Context<Desk>,
    title: &'static str,
    sentence: &'static str,
    id: &'static str,
    options: Vec<(SharedString, SharedString)>,
    current: SharedString,
    scrollable: bool,
    on_pick: P,
) -> impl gpui::IntoElement + use<P>
where
    P: Fn(SharedString, &mut Window, &mut gpui::App) + 'static,
{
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
