//! Thread header and the composer chrome.

use gpui::{Context, Div, Entity, MouseButton, SharedString, deferred, div, prelude::*, px};
use mancer_protocol::{OpenTarget, TurnSource};

use crate::composer::Composer;
use crate::style::{self, Tone};

use super::settings::Pane;
use super::*;

/// Thread title and the new-thread control. The settings gear sits at the right edge.
///
/// `choices` is the open menu under the new-thread control (`+ Chief`, bots, ACP agents).
pub(super) fn thread_head(
    cx: &mut Context<Desk>,
    title: SharedString,
    pane: Pane,
    choices: Option<Vec<NewChatChoice>>,
    has_folder: bool,
    code_on: bool,
    term_on: bool,
) -> Div {
    let settings_on = pane == Pane::Settings;
    let code_button = if has_folder {
        div().child(style::icon_toggle(
            "code-pane",
            "code",
            code_on,
            cx.listener(|desk, _, window, cx| {
                desk.toggle_code(&super::ToggleCode, window, cx);
            }),
        ))
    } else {
        div()
            .opacity(0.35)
            .child(style::icon_toggle("code-pane", "code", false, |_, _, _| {}))
    };
    let term_button = if has_folder {
        div().child(style::icon_toggle(
            "term-pane",
            "term",
            term_on,
            cx.listener(|desk, _, window, cx| {
                desk.toggle_terminal(&super::ToggleTerminal, window, cx);
            }),
        ))
    } else {
        div()
            .opacity(0.35)
            .child(style::icon_toggle("term-pane", "term", false, |_, _, _| {}))
    };

    div()
        .relative()
        .h(style::bar())
        .min_h(style::bar())
        .max_h(style::bar())
        .w_full()
        .flex_shrink_0()
        .flex()
        .items_center()
        .border_b_1()
        .border_color(style::border())
        .child(
            div().w_full().px(px(40.)).flex().justify_center().child(
                thread_column()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        style::line_ink(title)
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_sm()
                            .text_color(style::text()),
                    )
                    .child(new_thread_control(cx, choices)),
            ),
        )
        .child(
            div()
                .absolute()
                .right(px(6.))
                .top(px(0.))
                .h_full()
                .flex()
                .items_center()
                .gap_1()
                .child(code_button)
                .child(term_button)
                .child(style::icon_toggle(
                    "settings",
                    "⚙\u{FE0E}",
                    settings_on,
                    cx.listener(|desk, _, _, cx| {
                        if desk.pane == Pane::Settings {
                            desk.pane = Pane::Chat;
                        } else {
                            desk.open_settings(cx);
                        }
                        cx.notify();
                    }),
                )),
        )
}

/// Row that centers the thread column in the pane.
pub(super) fn center_row(child: impl IntoElement) -> Div {
    div().w_full().flex().justify_center().child(child)
}

/// Thread column. It is at most [`style::column`] wide and it shrinks with the pane.
pub(super) fn thread_column() -> Div {
    div().w(style::column()).max_w_full().min_w(px(0.))
}

/// New-thread control. The target menu hangs under the button while `choices` is set.
fn new_thread_control(cx: &mut Context<Desk>, choices: Option<Vec<NewChatChoice>>) -> Div {
    let open = choices.is_some();
    let mut control = div().relative().child(style::icon_toggle(
        "new-chat",
        "+",
        open,
        cx.listener(|desk, _, window, cx| {
            desk.start_thread(window, cx);
            cx.notify();
        }),
    ));
    if let Some(items) = choices {
        control = control.child(agent_menu(cx, items));
    }
    control
}

/// Target menu (`+ Chief`, configured bots, and saved ACP agents) under `+`.
fn agent_menu(cx: &mut Context<Desk>, choices: Vec<NewChatChoice>) -> impl IntoElement {
    let mut list = div()
        .id("agent-menu-list")
        .w_full()
        .max_h(px(240.))
        .overflow_y_scroll()
        .flex()
        .flex_col();
    if choices.is_empty() {
        list = list.child(
            div()
                .px_2()
                .py_1()
                .child(style::meta("No targets are saved.")),
        );
    }
    for choice in choices {
        let picked = choice.clone();
        let key = choice.row_key();
        let label: SharedString = choice.menu_label().into();
        let row_id: SharedString = format!("agent-menu-{key}").into();
        list = list.child(style::menu_row(
            row_id,
            label,
            cx.listener(move |desk, _, window, cx| {
                desk.choose_new_chat(picked.clone());
                desk.clear_menu_query(cx);
                desk.composer.read(cx).focus(window);
                cx.notify();
            }),
        ));
    }
    deferred(
        style::popover()
            .id("agent-menu")
            .occlude()
            .absolute()
            .top_full()
            .right(px(0.))
            .mt_1()
            .w(px(220.))
            .flex()
            .flex_col()
            .p_1()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|desk, _, window, cx| {
                desk.menu = Menu::Closed;
                desk.clear_menu_query(cx);
                desk.composer.read(cx).focus(window);
                cx.stop_propagation();
                cx.notify();
            }))
            .child(list),
    )
}

/// Target choices for a session that has no messages yet.
pub(super) fn agent_start(
    cx: &mut Context<Desk>,
    choices: &[NewChatChoice],
    target: Option<&TurnSource>,
    pending: Option<&OpenTarget>,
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
            .child(style::title("Choose a target")),
    );
    if !error.is_empty() {
        column = column.child(style::alarm(error.to_string()));
    }
    if choices.is_empty() {
        column = column.child(style::meta("No agents are saved."));
    }
    for choice in choices {
        let picked = choice.clone();
        let marked = choice.matches_current(target, pending);
        let key = choice.row_key();
        let row_id: SharedString = format!("start-{key}").into();
        column = column.child(style::start_choice(
            row_id,
            choice.start_label().into(),
            marked,
            cx.listener(move |desk, _, _, cx| {
                desk.choose_new_chat(picked.clone());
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
    pub(super) folder: Option<SharedString>,
    pub(super) can_pick_folder: bool,
    pub(super) has_folder: bool,
    pub(super) menu: Menu,
    pub(super) names: Vec<String>,
    pub(super) ready: bool,
    pub(super) running: bool,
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
        can_pick_folder,
        has_folder,
        menu,
        names,
        ready,
        running,
        focused,
    } = state;

    let mut left_tools = div().flex().items_center().gap_1();
    if has_folder {
        left_tools = left_tools.child(style::icon_button(
            "add-context",
            "+",
            false,
            cx.listener(|desk, _, window, cx| {
                desk.add_context(window, cx);
            }),
        ));
    } else {
        left_tools = left_tools.child(div().opacity(0.35).child(style::icon_button(
            "add-context",
            "+",
            false,
            |_, _, _| {},
        )));
    }
    left_tools = left_tools.child(style::icon_button(
        "insert-slash",
        "○",
        false,
        cx.listener(|desk, _, window, cx| {
            desk.insert_slash(window, cx);
        }),
    ));

    let mut right_tools = div().flex().items_center().gap_1();
    if let Some(folder_chip) = folder {
        if can_pick_folder {
            right_tools = right_tools.child(style::tool_chip(
                "folder-chip",
                folder_chip,
                false,
                cx.listener(|desk, _, _, cx| {
                    desk.pick_folder(cx);
                    cx.notify();
                }),
            ));
        } else {
            right_tools = right_tools.child(div().opacity(0.75).child(style::tool_chip(
                "folder-chip",
                folder_chip,
                false,
                |_, _, _| {},
            )));
        }
    }
    right_tools = right_tools
        .child(style::tool_chip(
            "model-chip",
            model,
            menu == Menu::Models,
            cx.listener(|desk, _, window, cx| {
                desk.toggle_menu(Menu::Models, window, cx);
                cx.notify();
            }),
        ))
        .child(style::tool_chip(
            "thinking-chip",
            thinking,
            menu == Menu::Thinking,
            cx.listener(|desk, _, window, cx| {
                desk.toggle_menu(Menu::Thinking, window, cx);
                cx.notify();
            }),
        ));
    if running {
        right_tools = right_tools.child(style::button(
            "cancel-turn",
            "Cancel",
            Tone::Deny,
            cx.listener(|desk, _, _, cx| {
                desk.cancel_current_turn();
                cx.notify();
            }),
        ));
    } else {
        right_tools = right_tools.child(style::icon_button(
            "send-prompt",
            "▶",
            ready,
            cx.listener(|desk, _, _, cx| {
                desk.send_draft(cx);
            }),
        ));
    }

    let toolbar = div()
        .px_2()
        .pb_2()
        .flex()
        .items_center()
        .justify_between()
        .child(left_tools)
        .child(right_tools);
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
                    Menu::Models | Menu::Agents | Menu::Closed => desk.choose_model(picked.clone()),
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
