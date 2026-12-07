//! Thread header and the composer chrome.

use gpui::{
    Anchor, Context, Div, Entity, Focusable as _, ScrollHandle, SharedString, div, prelude::*, px,
};
use gpui_kit::assets::IconName as AssetIcon;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::combobox::{Combobox, ComboboxState};
use gpui_kit::component::input::{InputToken, Textarea, TextareaState};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::searchable_list::SearchableVec;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Selectable, Sizable as _, StyledExt as _,
    h_flex,
};
use mancer_protocol::{OpenTarget, SlashCommand, TurnSource};

use super::settings::Pane;
use super::*;

pub(super) const THREAD_COLUMN_WIDTH: f32 = 560.;
const BAR_HEIGHT: f32 = 36.;

pub(super) struct PaneToggles {
    pub(super) code: bool,
    pub(super) term: bool,
    pub(super) git: bool,
}

/// Thread header bar with the active title and right-aligned actions.
pub(super) fn thread_head(
    cx: &mut Context<Desk>,
    title: SharedString,
    pane: Pane,
    choices: Vec<NewChatChoice>,
    has_folder: bool,
    toggles: PaneToggles,
    can_clear: bool,
) -> Div {
    let settings_on = pane == Pane::Settings;
    let desk_handle = cx.entity();

    let mut actions = h_flex().flex_none().items_center().gap_1();
    if settings_on {
        actions = actions.child(
            Button::new("settings")
                .icon(IconName::ChevronLeft)
                .label("Back to Chat")
                .xsmall()
                .outline()
                .tooltip("Close Settings and return to chat")
                .on_click(cx.listener(|desk, _, _, cx| {
                    desk.pane = Pane::Chat;
                    cx.emit(DeskEvent::CloseSettings);
                    cx.notify();
                })),
        );
    } else {
        let new_chat_btn = Button::new("new-chat")
            .icon(IconName::Plus)
            .label("New")
            .dropdown_caret(true)
            .xsmall()
            .outline()
            .tooltip("Start a new thread")
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                if choices.is_empty() {
                    menu = menu.item(PopupMenuItem::new("No targets saved").disabled(true));
                } else {
                    for choice in choices.clone() {
                        let desk = desk_handle.clone();
                        let label: SharedString = choice.menu_label().into();
                        menu =
                            menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                                desk.update(cx, |desk, cx| {
                                    desk.choose_new_chat(choice.clone());
                                    desk.composer.focus_handle(cx).focus(window, cx);
                                    cx.notify();
                                });
                            }));
                    }
                }
                menu
            });

        actions = actions.child(new_chat_btn).child(
            Button::new("clear-chat")
                .label("Clear")
                .xsmall()
                .ghost()
                .disabled(!can_clear)
                .tooltip("Clear this chat")
                .on_click(cx.listener(|desk, _, _, cx| {
                    desk.clear_chat();
                    cx.notify();
                })),
        );

        if has_folder {
            actions = actions
                .child(
                    Button::new("code-pane")
                        .icon(Icon::from(AssetIcon::Code))
                        .label("Code")
                        .xsmall()
                        .ghost()
                        .selected(toggles.code)
                        .tooltip_with_action("Toggle Code panel", &super::ToggleCode, None)
                        .on_click(cx.listener(|desk, _, window, cx| {
                            desk.toggle_code(&super::ToggleCode, window, cx);
                        })),
                )
                .child(
                    Button::new("term-pane")
                        .icon(IconName::SquareTerminal)
                        .label("Terminal")
                        .xsmall()
                        .ghost()
                        .selected(toggles.term)
                        .tooltip_with_action("Toggle Terminal panel", &super::ToggleTerminal, None)
                        .on_click(cx.listener(|desk, _, window, cx| {
                            desk.toggle_terminal(&super::ToggleTerminal, window, cx);
                        })),
                )
                .child(
                    Button::new("git-pane")
                        .label("Git")
                        .xsmall()
                        .ghost()
                        .selected(toggles.git)
                        .tooltip_with_action("Toggle Git panel", &super::ToggleGit, None)
                        .on_click(cx.listener(|desk, _, window, cx| {
                            desk.toggle_git(&super::ToggleGit, window, cx);
                        })),
                );
        }

        actions = actions.child(
            Button::new("settings")
                .icon(IconName::Settings)
                .label("Settings")
                .xsmall()
                .ghost()
                .tooltip("Open Settings")
                .on_click(cx.listener(|desk, _, window, cx| {
                    desk.open_settings(window, cx);
                    cx.notify();
                })),
        );
    }

    h_flex()
        .h(px(BAR_HEIGHT))
        .min_h(px(BAR_HEIGHT))
        .max_h(px(BAR_HEIGHT))
        .w_full()
        .flex_shrink_0()
        .px_3()
        .items_center()
        .justify_between()
        .gap_3()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .truncate()
                .text_sm()
                .font_medium()
                .text_color(cx.theme().foreground)
                .child(title),
        )
        .child(actions)
}

/// Row that centers the thread column in the pane.
pub(super) fn center_row(child: impl IntoElement) -> Div {
    div().w_full().flex().justify_center().child(child)
}

/// Thread column. It is at most [`THREAD_COLUMN_WIDTH`] wide and it shrinks with the pane.
pub(super) fn thread_column() -> Div {
    div().w(px(THREAD_COLUMN_WIDTH)).max_w_full().min_w(px(0.))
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
            .text_sm()
            .font_semibold()
            .text_color(cx.theme().foreground)
            .child("Choose a target"),
    );
    if !error.is_empty() {
        column = column.child(Alert::error("start-error", error.to_string()));
    }
    if choices.is_empty() {
        column = column.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("No agents are saved."),
        );
    }
    for choice in choices {
        let picked = choice.clone();
        let marked = choice.matches_current(target, pending);
        let key = choice.row_key();
        let row_id: SharedString = format!("start-{key}").into();
        column = column.child(
            Button::new(row_id)
                .label(choice.start_label())
                .w_full()
                .when(marked, |btn| btn.primary())
                .when(!marked, |btn| btn.outline())
                .on_click(cx.listener(move |desk, _, _, cx| {
                    desk.choose_new_chat(picked.clone());
                    cx.stop_propagation();
                    cx.notify();
                })),
        );
    }
    column
}

pub(super) struct PanelState {
    pub(super) model: SharedString,
    pub(super) thinking: SharedString,
    pub(super) folder: Option<SharedString>,
    pub(super) can_pick_folder: bool,
    pub(super) has_folder: bool,
    pub(super) ready: bool,
    pub(super) running: bool,
    pub(super) focused: bool,
    pub(super) show_mentions: bool,
    pub(super) paths: Vec<String>,
    pub(super) show_commands: bool,
    pub(super) commands: Vec<SlashCommand>,
    pub(super) suggest_index: usize,
    /// Extra pixels above the composer while a height change eases in.
    pub(super) suggest_lift: f32,
    pub(super) suggest_scroll: ScrollHandle,
}

pub(super) fn input_panel(
    cx: &mut Context<Desk>,
    composer: Entity<TextareaState>,
    model_combo: Entity<ComboboxState<SearchableVec<ChoiceItem>>>,
    thinking_combo: Entity<ComboboxState<SearchableVec<ChoiceItem>>>,
    state: PanelState,
) -> impl IntoElement {
    let PanelState {
        model,
        thinking,
        folder,
        can_pick_folder,
        has_folder,
        ready,
        running,
        focused,
        show_mentions,
        paths,
        show_commands,
        commands,
        suggest_index,
        suggest_lift,
        suggest_scroll,
    } = state;

    let left_tools = h_flex()
        .gap_1()
        .child(
            Button::new("add-context")
                .icon(IconName::Plus)
                .xsmall()
                .ghost()
                .disabled(!has_folder)
                .on_click(cx.listener(|desk, _, window, cx| {
                    desk.add_context(window, cx);
                })),
        )
        .child(
            Button::new("insert-slash")
                .icon(Icon::from(AssetIcon::Slash))
                .xsmall()
                .ghost()
                .on_click(cx.listener(|desk, _, window, cx| {
                    desk.insert_slash(window, cx);
                })),
        );

    let mut right_tools = h_flex().gap_1();
    if let Some(folder_chip) = folder {
        right_tools = right_tools.child(
            Button::new("folder-chip")
                .label(folder_chip)
                .icon(IconName::Folder)
                .xsmall()
                .ghost()
                .disabled(!can_pick_folder)
                .on_click(cx.listener(|desk, _, _, cx| {
                    desk.pick_folder(cx);
                    cx.notify();
                })),
        );
    }

    let model_fallback = model.clone();
    let thinking_fallback = thinking.clone();
    right_tools = right_tools
        .child(
            div()
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(|desk, _, _, _| {
                        desk.refresh_models_if_needed();
                    }),
                )
                .child(
                    Combobox::new(&model_combo)
                        .xsmall()
                        .appearance(false)
                        .p_0()
                        .border_0()
                        .h_auto()
                        .menu_width(px(280.))
                        .search_placeholder("Search models...")
                        .render_trigger(move |trigger, _, cx| {
                            let label = trigger
                                .selection()
                                .first()
                                .map(|(_, item)| item.label.clone())
                                .unwrap_or_else(|| model_fallback.clone());
                            chip_trigger("model-chip", label, trigger.is_open(), cx)
                        }),
                ),
        )
        .child(
            Combobox::new(&thinking_combo)
                .xsmall()
                .appearance(false)
                .p_0()
                .border_0()
                .h_auto()
                .menu_width(px(160.))
                .search_placeholder("Search thinking...")
                .render_trigger(move |trigger, _, cx| {
                    let label = trigger
                        .selection()
                        .first()
                        .map(|(_, item)| item.label.clone())
                        .unwrap_or_else(|| thinking_fallback.clone());
                    chip_trigger("thinking-chip", label, trigger.is_open(), cx)
                }),
        );

    if running {
        right_tools = right_tools.child(
            Button::new("cancel-turn")
                .label("Cancel")
                .xsmall()
                .h(px(24.))
                .px_2()
                .danger()
                .on_click(cx.listener(|desk, _, _, cx| {
                    desk.cancel_current_turn();
                    cx.notify();
                })),
        );
    } else {
        right_tools = right_tools.child(
            Button::new("send-prompt")
                .icon(IconName::ArrowUp)
                .xsmall()
                .size(px(24.))
                .when(ready, |btn| btn.primary())
                .when(!ready, |btn| btn.ghost().disabled(true))
                .on_click(cx.listener(|desk, _, window, cx| {
                    desk.send_draft(window, cx);
                })),
        );
    }

    let toolbar = div()
        .px_2()
        .pb_2()
        .flex()
        .items_center()
        .justify_between()
        .child(left_tools)
        .child(right_tools);

    // The list opens over the composer. Keep the caret there, or the next key
    // goes to the popup and the user cannot type or move the highlight.
    let composer_focus = composer.read(cx).focus_handle(cx);
    let desk_for_commands = cx.entity();
    let command_scroll = suggest_scroll.clone();
    if show_commands {
        command_scroll.scroll_to_item(suggest_index);
    }
    let command_anchor = Popover::new("command-suggestions")
        .anchor(Anchor::BottomLeft)
        .open(show_commands)
        .overlay_closable(false)
        .offset(px(6. + suggest_lift))
        .track_focus(&composer_focus)
        .trigger(MentionAnchor)
        .content(move |_, _, _| {
            let desk = desk_for_commands.clone();
            let commands = commands.clone();
            let scroll = command_scroll.clone();
            div()
                .id("command-suggestions-list")
                .w(px(360.))
                .max_h(px(240.))
                .overflow_y_scroll()
                .when(show_commands, |list| list.track_scroll(&scroll))
                .flex()
                .flex_col()
                .gap(px(2.))
                .children(
                    commands
                        .into_iter()
                        .enumerate()
                        .map(move |(index, command)| {
                            let desk = desk.clone();
                            let name = command.name.clone();
                            let description: SharedString = command.description.into();
                            let item_id: SharedString = format!("command-{index}").into();
                            let label: SharedString = format!("/{name}").into();
                            let show_description = !description.is_empty();
                            let picked_index = index;
                            let hover = desk.clone();
                            ListItem::new(item_id)
                                .selected(index == suggest_index)
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .child(div().text_xs().truncate().child(label))
                                        .when(show_description, |row| {
                                            row.child(
                                                div()
                                                    .text_xs()
                                                    .truncate()
                                                    .opacity(0.7)
                                                    .child(description),
                                            )
                                        }),
                                )
                                .on_mouse_enter(move |_, _, cx| {
                                    hover.update(cx, |desk, cx| {
                                        desk.hover_suggestion(picked_index, cx);
                                    });
                                })
                                .on_click(move |_, window, cx| {
                                    let picked = name.clone();
                                    desk.update(cx, |desk, cx| {
                                        desk.pick_command(picked, window, cx);
                                        cx.notify();
                                    });
                                })
                        }),
                )
        });

    let desk_for_mentions = cx.entity();
    let mention_scroll = suggest_scroll.clone();
    if show_mentions {
        mention_scroll.scroll_to_item(suggest_index);
    }
    let mention_anchor = Popover::new("mention-suggestions")
        .anchor(Anchor::BottomLeft)
        .open(show_mentions)
        .overlay_closable(false)
        .offset(px(6. + suggest_lift))
        .track_focus(&composer_focus)
        .trigger(MentionAnchor)
        .content(move |_, _, _| {
            let desk = desk_for_mentions.clone();
            let paths = paths.clone();
            let scroll = mention_scroll.clone();
            div()
                .id("mention-suggestions-list")
                .w(px(360.))
                .max_h(px(200.))
                .overflow_y_scroll()
                .when(show_mentions, |list| list.track_scroll(&scroll))
                .flex()
                .flex_col()
                .gap(px(2.))
                .children(paths.into_iter().enumerate().map(move |(index, path)| {
                    let desk = desk.clone();
                    let label: SharedString = path.clone().into();
                    let item_id: SharedString = format!("mention-path-{index}").into();
                    let picked_index = index;
                    let hover = desk.clone();
                    ListItem::new(item_id)
                        .selected(index == suggest_index)
                        .child(div().text_xs().truncate().child(label))
                        .on_mouse_enter(move |_, _, cx| {
                            hover.update(cx, |desk, cx| {
                                desk.hover_suggestion(picked_index, cx);
                            });
                        })
                        .on_click(move |_, window, cx| {
                            let picked = path.clone();
                            desk.update(cx, |desk, cx| {
                                desk.pick_path(picked, window, cx);
                                cx.notify();
                            });
                        })
                }))
        });

    let border_color = if focused {
        cx.theme().ring
    } else {
        cx.theme().border
    };
    let card = div()
        .w_full()
        .rounded(cx.theme().radius_lg)
        .bg(cx.theme().input)
        .border_1()
        .border_color(border_color)
        .flex()
        .flex_col()
        .child(
            div().px_1().pt_1().child(crate::clipboard::primary_input(
                composer.clone(),
                Textarea::new(&composer)
                    .appearance(false)
                    .bordered(false)
                    .token(|ctx, _, _| InputToken::new(ctx).icon(IconName::File)),
            )),
        )
        .child(toolbar);

    div().w_full().pt_2().pb_3().flex().justify_center().child(
        thread_column()
            .flex()
            .flex_col()
            .child(command_anchor)
            .child(mention_anchor)
            .child(card),
    )
}

#[derive(IntoElement)]
struct MentionAnchor;

impl Selectable for MentionAnchor {
    fn selected(self, _: bool) -> Self {
        self
    }

    fn is_selected(&self) -> bool {
        false
    }
}

impl RenderOnce for MentionAnchor {
    fn render(self, _: &mut gpui::Window, _: &mut gpui::App) -> impl IntoElement {
        div().w_full().h(px(0.))
    }
}

fn chip_trigger(
    id: &'static str,
    label: SharedString,
    open: bool,
    cx: &gpui::App,
) -> gpui::Stateful<Div> {
    let bg = if open {
        cx.theme().secondary_active
    } else {
        cx.theme().secondary
    };
    div()
        .id(id)
        .h(px(24.))
        .px_2()
        .rounded(cx.theme().radius)
        .bg(bg)
        .hover(|s| s.bg(cx.theme().secondary_hover))
        .flex()
        .items_center()
        .gap_1()
        .text_xs()
        .text_color(cx.theme().foreground)
        .cursor_pointer()
        .child(div().max_w(px(160.)).truncate().child(label))
        .child(
            Icon::new(IconName::ChevronDown)
                .xsmall()
                .text_color(cx.theme().muted_foreground),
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

#[cfg(test)]
mod tests {
    use super::{folder_label, menu_hits, shown_levels};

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
    fn fallback_levels_include_none() {
        let fallback = shown_levels(&[]);
        assert_eq!(fallback.first().map(String::as_str), Some("none"));
        assert_eq!(fallback.len(), 7);
    }

    #[test]
    fn a_folder_chip_uses_the_directory_name() {
        assert_eq!(folder_label(""), "folder");
        assert_eq!(folder_label("/home/nick/Projects/root"), "root");
    }
}
