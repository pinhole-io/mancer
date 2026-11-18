//! Thread header and the composer chrome.

use gpui::{Context, Div, Entity, MouseButton, SharedString, deferred, div, prelude::*, px};

use crate::composer::Composer;
use crate::style;

use super::settings::Pane;
use super::*;

/// Thread title, the style guide, settings, and the new-chat icon.
pub(super) fn thread_head(cx: &mut Context<Desk>, title: SharedString, pane: Pane) -> Div {
    let guide_label: SharedString = if pane == Pane::Guide {
        "Chat".into()
    } else {
        "Style".into()
    };
    let settings_label: SharedString = if pane == Pane::Settings {
        "Chat".into()
    } else {
        "Settings".into()
    };
    div()
        .h(style::bar())
        .min_h(style::bar())
        .max_h(style::bar())
        .w_full()
        .flex_shrink_0()
        .overflow_hidden()
        .flex()
        .items_center()
        .border_b_1()
        .border_color(style::border())
        .child(center_row(
            thread_column()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .text_sm()
                        .text_color(style::text())
                        .child(title),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(style::text_line(
                            "style-guide".into(),
                            guide_label,
                            cx.listener(|desk, _, _, cx| {
                                desk.pane = if desk.pane == Pane::Guide {
                                    Pane::Chat
                                } else {
                                    Pane::Guide
                                };
                                cx.notify();
                            }),
                        ))
                        .child(style::text_line(
                            "settings".into(),
                            settings_label,
                            cx.listener(|desk, _, _, cx| {
                                if desk.pane == Pane::Settings {
                                    desk.pane = Pane::Chat;
                                } else {
                                    desk.open_settings(cx);
                                }
                                cx.notify();
                            }),
                        ))
                        .child(style::icon_button(
                            "new-chat",
                            "+",
                            false,
                            cx.listener(|desk, _, window, cx| {
                                desk.start_thread(window, cx);
                                cx.notify();
                            }),
                        )),
                ),
        ))
}

/// Row that centers the thread column in the pane.
pub(super) fn center_row(child: impl IntoElement) -> Div {
    div().w_full().flex().justify_center().child(child)
}

/// Thread column. It is at most [`style::column`] wide and it shrinks with the pane.
pub(super) fn thread_column() -> Div {
    div().w(style::column()).max_w_full().min_w(px(0.))
}

/// Agent list for a new thread. A click on the dimmer closes it.
pub(super) fn agent_modal(
    cx: &mut Context<Desk>,
    names: Vec<String>,
    query: Entity<Composer>,
) -> impl IntoElement {
    let mut list = div()
        .id("agent-modal-list")
        .w_full()
        .max_h(px(280.))
        .overflow_y_scroll()
        .flex()
        .flex_col();
    if names.is_empty() {
        list = list.child(div().px_2().py_1().child(style::meta("No matches.")));
    }
    for name in names {
        let picked = name.clone();
        let row_id: SharedString = format!("agent-modal-{name}").into();
        list = list.child(style::menu_row(
            row_id,
            name.into(),
            cx.listener(move |desk, _, window, cx| {
                desk.choose_agent(picked.clone());
                desk.clear_menu_query(cx);
                desk.composer.read(cx).focus(window);
                cx.notify();
            }),
        ));
    }
    style::scrim("agent-modal")
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|desk, _, window, cx| {
                desk.menu = Menu::Closed;
                desk.clear_menu_query(cx);
                desk.composer.read(cx).focus(window);
                cx.notify();
            }),
        )
        .child(
            style::dialog("agent-modal-card")
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(style::title("New thread"))
                .child(
                    div()
                        .h(style::bar())
                        .min_h(style::bar())
                        .max_h(style::bar())
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap_2()
                        .border_b_1()
                        .border_color(style::border())
                        .child(style::search_mark())
                        .child(div().flex_1().min_w(px(0.)).h_full().child(query)),
                )
                .child(list),
        )
}

/// Agent choices for a session that has no messages yet.
pub(super) fn agent_start(
    cx: &mut Context<Desk>,
    names: &[String],
    current: &str,
    error: &str,
) -> Div {
    let mut column = div()
        .w(px(320.))
        .max_w_full()
        .flex()
        .flex_col()
        .items_center()
        .gap_3();
    column = column.child(
        div()
            .w_full()
            .flex()
            .justify_center()
            .pb_2()
            .child(style::title("Choose an agent")),
    );
    if !error.is_empty() {
        column = column.child(style::alarm(error.to_string()));
    }
    if names.is_empty() {
        column = column.child(style::meta("No agents are saved."));
    }
    for name in names {
        let picked = name.clone();
        let marked = name == current && !current.is_empty();
        let row_id: SharedString = format!("start-{name}").into();
        column = column.child(style::start_choice(
            row_id,
            name.clone().into(),
            marked,
            cx.listener(move |desk, _, _, cx| {
                desk.choose_agent(picked.clone());
                cx.stop_propagation();
                cx.notify();
            }),
        ));
    }
    column
}

pub(super) struct PanelState {
    pub(super) model: SharedString,
    pub(super) thinking: SharedString,
    pub(super) folder: SharedString,
    pub(super) menu: Menu,
    pub(super) names: Vec<String>,
    pub(super) ready: bool,
    pub(super) focused: bool,
}

pub(super) fn input_panel(
    cx: &mut Context<Desk>,
    composer: Entity<Composer>,
    query: Entity<Composer>,
    state: PanelState,
) -> impl IntoElement {
    let PanelState {
        model,
        thinking,
        folder,
        menu,
        names,
        ready,
        focused,
    } = state;
    let toolbar = div()
        .px_2()
        .pb_2()
        .flex()
        .items_center()
        .justify_between()
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(style::icon_button(
                    "add-context",
                    "+",
                    false,
                    cx.listener(|desk, _, window, cx| {
                        desk.add_context(window, cx);
                    }),
                ))
                .child(style::icon_button(
                    "insert-slash",
                    "○",
                    false,
                    cx.listener(|desk, _, window, cx| {
                        desk.insert_slash(window, cx);
                    }),
                )),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(style::tool_chip(
                    "folder-chip",
                    folder.clone(),
                    false,
                    cx.listener(|desk, _, _, cx| {
                        desk.pick_folder(cx);
                        cx.notify();
                    }),
                ))
                .child(style::tool_chip(
                    "model-chip",
                    model.clone(),
                    menu == Menu::Models,
                    cx.listener(|desk, _, window, cx| {
                        desk.toggle_menu(Menu::Models, window, cx);
                        cx.notify();
                    }),
                ))
                .child(style::tool_chip(
                    "thinking-chip",
                    thinking.clone(),
                    menu == Menu::Thinking,
                    cx.listener(|desk, _, window, cx| {
                        desk.toggle_menu(Menu::Thinking, window, cx);
                        cx.notify();
                    }),
                ))
                .child(style::icon_button(
                    "send-prompt",
                    "▶",
                    ready,
                    cx.listener(|desk, _, _, cx| {
                        desk.send_draft(cx);
                    }),
                )),
        );
    let mut card = style::composer_card(focused).child(composer).child(toolbar);
    if menu != Menu::Closed && menu != Menu::Agents {
        card = card.child(flyout(cx, menu, names, query));
    } else {
        let _ = (names, query);
    }
    div()
        .w_full()
        .pt_2()
        .pb_3()
        .flex()
        .justify_center()
        .child(thread_column().child(card))
}

pub(super) fn flyout(
    cx: &mut Context<Desk>,
    menu: Menu,
    names: Vec<String>,
    query: Entity<Composer>,
) -> impl IntoElement {
    let mut list = div()
        .id("flyout-list")
        .w_full()
        .max_h(px(240.))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .p_1();
    if names.is_empty() {
        list = list.child(div().px_2().py_1().child(style::meta("No matches.")));
    }
    for name in names {
        let picked = name.clone();
        let label: SharedString = name.clone().into();
        let prefix = match menu {
            Menu::Thinking => "level",
            Menu::Agents => "agent",
            Menu::Models | Menu::Closed => "model",
        };
        let row_id: SharedString = format!("{prefix}-{name}").into();
        list = list.child(style::menu_row(
            row_id,
            label,
            cx.listener(move |desk, _, window, cx| {
                match menu {
                    Menu::Thinking => desk.choose_thinking(picked.clone()),
                    Menu::Agents => desk.choose_agent(picked.clone()),
                    Menu::Models | Menu::Closed => desk.choose_model(picked.clone()),
                }
                desk.clear_menu_query(cx);
                desk.composer.read(cx).focus(window);
                cx.notify();
            }),
        ));
    }
    deferred(
        style::popover()
            .id("flyout")
            .occlude()
            .absolute()
            .bottom_full()
            .left(px(0.))
            .right(px(0.))
            .mb_1()
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .h(style::bar())
                    .min_h(style::bar())
                    .max_h(style::bar())
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .px_2()
                    .gap_2()
                    .border_b_1()
                    .border_color(style::border())
                    .child(style::search_mark())
                    .child(div().flex_1().min_w(px(0.)).h_full().child(query)),
            )
            .child(list),
    )
}

pub(super) fn menu_hits(names: &[String], query: &str) -> Vec<String> {
    let needle = query.trim().to_lowercase();
    names
        .iter()
        .filter(|name| needle.is_empty() || name.to_lowercase().contains(&needle))
        .cloned()
        .collect()
}

pub(super) fn shown_levels(levels: &[String]) -> Vec<String> {
    if !levels.is_empty() {
        return levels.to_vec();
    }
    ["none", "minimal", "low", "medium", "high", "xhigh", "max"]
        .into_iter()
        .map(str::to_string)
        .collect()
}

pub(super) fn folder_label(path: &str) -> String {
    let path = path.trim();
    if path.is_empty() {
        return "folder".to_string();
    }
    std::path::Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or(path)
        .to_string()
}

pub(super) fn rail_width_at(x: f32) -> f32 {
    let handle_half = f32::from(style::gutter()) / 2.;
    (x - handle_half).clamp(RAIL_MIN, RAIL_MAX)
}

#[cfg(test)]
mod tests {
    use super::{folder_label, menu_hits, rail_width_at, shown_levels};
    use crate::style;

    #[test]
    fn a_menu_search_keeps_matching_names() {
        let names = vec![
            "openrouter:deepseek/deepseek-v4.1-flash".to_string(),
            "typesafe:jev-latest".to_string(),
        ];
        let hits = menu_hits(&names, "Jev");
        assert_eq!(hits, vec!["typesafe:jev-latest".to_string()]);
        assert_eq!(menu_hits(&names, "  ").len(), 2);
    }

    #[test]
    fn a_drag_stays_inside_the_rail_limits() -> Result<(), String> {
        let tracked = 240. + f32::from(style::gutter()) / 2.;
        if rail_width_at(10.) != 180.
            || rail_width_at(900.) != 480.
            || rail_width_at(tracked) != 240.
        {
            return Err("the rail width left its limits".to_string());
        }
        let fallback = shown_levels(&[]);
        if fallback.first().map(String::as_str) != Some("none") || fallback.len() != 7 {
            return Err("the reasoning list was empty".to_string());
        }
        Ok(())
    }

    #[test]
    fn a_folder_chip_uses_the_directory_name() {
        assert_eq!(folder_label(""), "folder");
        assert_eq!(folder_label("/home/nick/Projects/root"), "root");
    }
}
