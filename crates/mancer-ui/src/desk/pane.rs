//! Thread header and the composer chrome.

use std::collections::BTreeMap;

use crate::control::{button, icon_button};
use gpui::{
    Anchor, App, Context, Div, Entity, Focusable as _, ScrollHandle, SharedString, Window, div,
    prelude::*, px,
};
use gpui_kit::assets::IconName as AssetIcon;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::combobox::{Combobox, ComboboxState};
use gpui_kit::component::dialog::{DialogClose, DialogFooter};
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
pub(super) const BAR_HEIGHT: f32 = 36.;

/// New, Clear, Open, and Settings. They sit on the right of the tab strip.
pub(super) fn thread_actions(
    desk_handle: Entity<Desk>,
    pane: Pane,
    choices: Vec<NewChatChoice>,
    surface_open: bool,
    can_clear: bool,
) -> Div {
    let settings_on = pane == Pane::Settings;

    let new_chat_btn = button("new-chat")
        .icon(IconName::Plus)
        .label("New")
        .dropdown_caret(true)
        .xsmall()
        .outline()
        .tooltip("Start a new thread")
        .dropdown_menu_with_anchor(Anchor::TopRight, {
            let desk_handle = desk_handle.clone();
            move |mut menu, _, _| {
                if choices.is_empty() {
                    menu = menu.item(PopupMenuItem::new("No targets saved").disabled(true));
                } else {
                    for choice in choices.clone() {
                        let desk = desk_handle.clone();
                        let label: SharedString = choice.menu_label().into();
                        menu =
                            menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                                desk.update(cx, |desk, cx| {
                                    desk.choose_new_chat(choice.clone(), window, cx);
                                    desk.composer.focus_handle(cx).focus(window, cx);
                                    cx.notify();
                                });
                            }));
                    }
                }
                menu
            }
        });

    let actions = h_flex()
        .flex_none()
        .items_center()
        .gap_1()
        .child(new_chat_btn)
        .child(
            button("clear-chat")
                .label("Clear")
                .xsmall()
                .ghost()
                .disabled(!can_clear)
                .tooltip("Clear this chat")
                .on_click({
                    let desk = desk_handle.clone();
                    move |_, _, cx| {
                        desk.update(cx, |desk, cx| {
                            desk.clear_chat();
                            cx.notify();
                        });
                    }
                }),
        )
        .child(
            button("open-surface")
                .label("Open")
                .xsmall()
                .ghost()
                .selected(surface_open)
                .tooltip("Open a surface")
                .on_click({
                    let desk = desk_handle.clone();
                    move |_, _, cx| {
                        desk.update(cx, |desk, cx| {
                            // A click outside closes the list first. Skip the toggle
                            // when that click landed on this button.
                            if desk.surface_open == surface_open {
                                desk.surface_open = !desk.surface_open;
                                cx.notify();
                            }
                        });
                    }
                }),
        )
        .child(
            button("settings")
                .icon(IconName::Settings)
                .label("Settings")
                .xsmall()
                .ghost()
                .selected(settings_on)
                .tooltip(if settings_on {
                    "Close Settings"
                } else {
                    "Open Settings"
                })
                .on_click({
                    let desk = desk_handle.clone();
                    move |_, window, cx| {
                        desk.update(cx, |desk, cx| {
                            if settings_on {
                                desk.pane = Pane::Chat;
                                cx.emit(DeskEvent::CloseSettings);
                            } else {
                                desk.open_settings(window, cx);
                            }
                            cx.notify();
                        });
                    }
                }),
        );

    actions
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
            button(row_id)
                .label(choice.start_label())
                .w_full()
                .when(marked, |btn| btn.primary())
                .when(!marked, |btn| btn.outline())
                .on_click(cx.listener(move |desk, _, window, cx| {
                    desk.choose_new_chat(picked.clone(), window, cx);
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
    /// Full directory path. The chip shows only the last segment.
    pub(super) folder_path: Option<SharedString>,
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
        folder_path,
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
        .flex_shrink_0()
        .gap_1()
        .child(
            icon_button("add-context")
                .icon(IconName::Plus)
                .xsmall()
                .ghost()
                .disabled(!has_folder)
                .on_click(cx.listener(|desk, _, window, cx| {
                    desk.add_context(window, cx);
                })),
        )
        .child(
            icon_button("insert-slash")
                .icon(Icon::from(AssetIcon::Slash))
                .xsmall()
                .ghost()
                .on_click(cx.listener(|desk, _, window, cx| {
                    desk.insert_slash(window, cx);
                })),
        );

    // The row is one line. A long folder name shrinks. It must not cover the slash control.
    // Do not clip this row. The model menu opens above it.
    let mut right_tools = h_flex().min_w(px(0.)).flex_1().justify_end().gap_1();
    if let Some(folder_chip) = folder {
        let folder_tip = folder_path.unwrap_or_else(|| folder_chip.clone());
        right_tools = right_tools.child(
            button("folder-chip")
                .label(folder_chip)
                .icon(IconName::Folder)
                .xsmall()
                .ghost()
                .min_w(px(48.))
                .max_w(px(140.))
                .flex_shrink_1()
                .overflow_hidden()
                .tooltip(folder_tip)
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
                .flex_shrink_0()
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(|desk, _, _, _| {
                        desk.refresh_models_if_needed();
                    }),
                )
                .child(
                    Combobox::new(&model_combo)
                        .small()
                        .appearance(false)
                        .p_0()
                        .border_0()
                        .h_auto()
                        .menu_width(px(280.))
                        .search_placeholder("Search models...")
                        .footer({
                            let desk = cx.entity();
                            move |_, cx| manage_models_link("manage-models", desk.clone(), cx)
                        })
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
            div().flex_shrink_0().child(
                Combobox::new(&thinking_combo)
                    .small()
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
            ),
        );

    if running {
        right_tools = right_tools.child(
            button("cancel-turn")
                .label("Cancel")
                .xsmall()
                .h(px(24.))
                .flex_shrink_0()
                .danger()
                .on_click(cx.listener(|desk, _, _, cx| {
                    desk.cancel_current_turn();
                    cx.notify();
                })),
        );
    } else {
        right_tools = right_tools.child(
            icon_button("send-prompt")
                .icon(IconName::ArrowUp)
                .xsmall()
                .size(px(24.))
                .flex_shrink_0()
                .when(ready, |btn| btn.primary())
                .when(!ready, |btn| btn.ghost().disabled(true))
                .on_click(cx.listener(|desk, _, window, cx| {
                    desk.send_draft(window, cx);
                })),
        );
    }

    let toolbar = div()
        .w_full()
        .min_w(px(0.))
        .px_2()
        .pb_2()
        .flex()
        .items_center()
        .gap_2()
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
                                .cursor_pointer()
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
                        .cursor_pointer()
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
        .min_w(px(0.))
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

/// A row at the bottom of a model menu. It opens the Models settings page.
pub(super) fn manage_models_link(
    id: &'static str,
    desk: Entity<Desk>,
    cx: &gpui::App,
) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .w_full()
        .px_2()
        .py_1p5()
        .flex()
        .items_center()
        .rounded(cx.theme().radius)
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .cursor_pointer()
        .hover(|row| {
            row.bg(cx.theme().list_hover)
                .text_color(cx.theme().foreground)
        })
        .child("Manage models")
        .on_click(move |_, window, cx| {
            desk.update(cx, |desk, cx| desk.open_model_settings(window, cx));
        })
}

pub(super) fn chip_trigger(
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
        .flex_shrink_0()
        .rounded(cx.theme().radius)
        .bg(bg)
        .hover(|s| s.bg(cx.theme().secondary_hover))
        .flex()
        .items_center()
        .gap_1()
        .text_xs()
        .text_color(cx.theme().foreground)
        .cursor_pointer()
        .child(
            div()
                .max_w(px(160.))
                .min_w(px(0.))
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .child(label),
        )
        .child(
            Icon::new(IconName::ChevronDown)
                .xsmall()
                .flex_shrink_0()
                .text_color(cx.theme().muted_foreground),
        )
}

/// Models for the open picker.
///
/// An ACP agent keeps `models`. Mancer uses [`listed_models`].
pub(super) fn models_for_picker(models: &[String], allow: &[String], agent: bool) -> Vec<String> {
    if agent {
        models.to_vec()
    } else {
        listed_models(models, allow)
    }
}

/// Models the Mancer picker may offer.
///
/// An empty allowlist keeps every model.
/// A non-empty allowlist keeps catalog ids that are allowed, in catalog order.
pub(super) fn listed_models(models: &[String], allow: &[String]) -> Vec<String> {
    if allow.is_empty() {
        return models.to_vec();
    }
    models
        .iter()
        .filter(|model| allow.iter().any(|id| id == *model))
        .cloned()
        .collect()
}

/// Rows for the Models settings page.
///
/// The Mancer catalog comes first. Extra ids in `bots` follow.
/// A checked id that is not in either list stays at the top.
pub(super) fn model_settings_rows(
    thread: &[String],
    bots: &[String],
    allow: &[String],
) -> Vec<String> {
    let mut catalog = thread.to_vec();
    for id in bots {
        if !catalog.iter().any(|seen| seen == id) {
            catalog.push(id.clone());
        }
    }
    let mut rows = Vec::new();
    for id in allow {
        if !catalog.iter().any(|seen| seen == id) {
            rows.push(id.clone());
        }
    }
    rows.extend(catalog);
    rows
}

/// Keep `current` in the list when the catalog has not reported it yet.
pub(super) fn picker_names(current: &str, listed: &[String]) -> Vec<String> {
    let mut names = listed.to_vec();
    if !current.is_empty() && !names.iter().any(|name| name == current) {
        names.insert(0, current.to_string());
    }
    names
}

pub(super) fn menu_hits(names: &[String], query: &str) -> Vec<String> {
    let needle = query.trim().to_lowercase();
    names
        .iter()
        .filter(|name| needle.is_empty() || name.to_lowercase().contains(&needle))
        .cloned()
        .collect()
}

/// Models that accept `thinking`.
///
/// An empty catalog or an empty thinking value keeps every model.
/// A model with no published levels stays, because its table is unknown.
/// An empty compatible set keeps the original list so the menu is not blank.
pub(super) fn compatible_models(
    models: &[String],
    catalog_levels: &BTreeMap<String, Vec<String>>,
    thinking: &str,
) -> Vec<String> {
    let thinking = thinking.trim();
    if thinking.is_empty() || catalog_levels.is_empty() {
        return models.to_vec();
    }
    let compatible: Vec<String> = models
        .iter()
        .filter(|model| match catalog_levels.get(model.as_str()) {
            Some(levels) if !levels.is_empty() => levels.iter().any(|level| level == thinking),
            _ => true,
        })
        .cloned()
        .collect();
    if compatible.is_empty() {
        models.to_vec()
    } else {
        compatible
    }
}

/// Model menu for the current thinking level.
///
/// A current model that the catalog rejects is left out.
/// A current model the catalog has not listed yet stays when the list is empty.
pub(super) fn menu_models(
    current: &str,
    models: &[String],
    catalog_levels: &BTreeMap<String, Vec<String>>,
    thinking: &str,
) -> Vec<String> {
    let listed = compatible_models(models, catalog_levels, thinking);
    if listed.is_empty() {
        return picker_names(current, models);
    }
    if current.is_empty() || listed.iter().any(|model| model == current) {
        return listed;
    }
    let rejected = catalog_levels.get(current).is_some_and(|levels| {
        !levels.is_empty() && !levels.iter().any(|level| level == thinking.trim())
    });
    if rejected {
        return listed;
    }
    picker_names(current, &listed)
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

pub(super) fn open_thread_dialog(desk: Entity<Desk>, window: &mut Window, cx: &mut App) {
    window.open_dialog(cx, move |dialog, _, _| {
        let desk_body = desk.clone();
        let desk_open = desk.clone();
        let desk_close = desk.clone();
        dialog
            .w(px(480.))
            .title("New thread")
            .on_close(move |_, _, cx| {
                desk_close.update(cx, |desk, cx| {
                    desk.cancel_thread_start();
                    cx.notify();
                });
            })
            .content(move |content, _, cx| {
                let body = desk_body.update(cx, |desk, cx| {
                    thread_dialog_body(desk, cx).into_any_element()
                });
                content.child(body)
            })
            .footer(
                DialogFooter::new()
                    .child(DialogClose::new().trigger(|button| button.label("Cancel").ghost()))
                    .child(button("thread-open").label("Open").primary().on_click(
                        move |_, window, cx| {
                            desk_open.update(cx, |desk, cx| {
                                desk.confirm_thread_open(window, cx);
                                cx.notify();
                            });
                        },
                    )),
            )
    });
}

fn thread_dialog_body(desk: &mut Desk, cx: &mut Context<Desk>) -> impl IntoElement {
    let mode = desk.workspace_mode.clone();
    let remote = desk.workspace_remote;
    let selected_branch = desk.workspace_branch.clone();
    let error = desk.workspace_error.clone();
    let folder = desk.active_folder().map(str::to_owned);
    let base = desk
        .git
        .status
        .get("")
        .map(|status| status.branch.clone())
        .filter(|branch| !branch.is_empty())
        .unwrap_or_else(|| "the current checkout".to_string());
    let branches = desk
        .git
        .branches
        .get("")
        .map(|rows| {
            rows.iter()
                .filter(|branch| !branch.remote && !branch.current)
                .map(|branch| branch.name.clone())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let git_folder = !desk.git.repos.is_empty() || desk.git.status.contains_key("");
    let repos: Vec<(String, String, bool)> = if desk.git.repos.len() < 2 {
        Vec::new()
    } else {
        let explicit = !desk.workspace_repos.is_empty() || desk.git.repos.len() > 8;
        desk.git
            .repos
            .iter()
            .map(|repo| {
                let on = if explicit {
                    desk.workspace_repos.iter().any(|key| key == &repo.repo)
                } else {
                    true
                };
                let name = if repo.name.is_empty() {
                    "root".to_string()
                } else {
                    repo.name.clone()
                };
                (repo.repo.clone(), name, on)
            })
            .collect()
    };

    let mut column = div()
        .id("thread-workspace")
        .w_full()
        .max_h(px(480.))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap_2();
    column = column.child(section_label("Folder", cx));
    column = column.child(folder_row(cx, folder.as_deref()));
    column = column.child(section_label("Where should the thread work?", cx));
    column = column.child(choice_row(
        cx,
        "folder",
        "In this folder",
        "Edit the files that are already checked out.",
        &mode,
        true,
    ));
    column = column.child(choice_row(
        cx,
        "branch",
        "On a new branch",
        "Leave this folder unchanged. The thread gets its own copy and a new branch.",
        &mode,
        git_folder || folder.is_none(),
    ));
    column = column.child(choice_row(
        cx,
        "checkout",
        "On an existing branch",
        "The thread gets its own copy of a branch you already have.",
        &mode,
        git_folder || folder.is_none(),
    ));
    if folder.is_some() && !git_folder && !desk.git.error.is_empty() {
        column = column.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("This folder is not a git repository. The thread stays in the folder."),
        );
    }
    if mode == "branch" && git_folder {
        column = column.child(
            div()
                .pl_2()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(format!("The new branch starts from {base}.")),
        );
        column = column.child(
            Checkbox::new("thread-remote")
                .checked(remote)
                .label("Use the latest version on the remote")
                .cursor_pointer()
                .on_click(cx.listener(|desk, _, _, cx| {
                    desk.toggle_workspace_remote();
                    cx.notify();
                })),
        );
    }
    if mode == "checkout" && git_folder {
        if branches.is_empty() {
            column = column.child(
                div()
                    .pl_2()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("This folder has no other branches."),
            );
        }
        for name in branches {
            let picked = name == selected_branch;
            let choice = name.clone();
            column = column.child(
                button(SharedString::from(format!("thread-branch-{name}")))
                    .label(name)
                    .w_full()
                    .xsmall()
                    .when(picked, |btn| btn.primary())
                    .when(!picked, |btn| btn.outline())
                    .on_click(cx.listener(move |desk, _, _, cx| {
                        desk.select_workspace_branch(choice.clone());
                        cx.notify();
                    })),
            );
        }
    }
    if !repos.is_empty() {
        column = column.child(section_label("Repositories", cx));
        column = column.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("The thread includes each selected repository."),
        );
        for (key, name, on) in repos {
            let repo_key = key.clone();
            column = column.child(
                Checkbox::new(SharedString::from(format!("thread-repo-{key}")))
                    .checked(on)
                    .label(name)
                    .cursor_pointer()
                    .on_click(cx.listener(move |desk, _, _, cx| {
                        desk.toggle_workspace_repo(repo_key.clone());
                        cx.notify();
                    })),
            );
        }
    }
    if !error.is_empty() {
        column = column.child(Alert::error("thread-workspace-error", error));
    }
    column
}

fn section_label(text: &'static str, cx: &mut Context<Desk>) -> Div {
    div()
        .pt_1()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text)
}

fn folder_row(cx: &mut Context<Desk>, folder: Option<&str>) -> Div {
    let name = folder
        .map(folder_label)
        .unwrap_or_else(|| "No folder".to_string());
    let path = folder.unwrap_or("Choose the folder this thread should use.");
    div()
        .w_full()
        .flex()
        .items_center()
        .gap_2()
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .child(div().text_sm().truncate().child(name))
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .truncate()
                        .child(path.to_string()),
                ),
        )
        .child(
            button("thread-folder")
                .label(if folder.is_some() { "Change" } else { "Choose" })
                .xsmall()
                .outline()
                .flex_shrink_0()
                .on_click(cx.listener(|desk, _, _, cx| {
                    desk.pick_dialog_folder(cx);
                })),
        )
}

fn choice_row(
    cx: &mut Context<Desk>,
    mode: &'static str,
    title: &'static str,
    detail: &'static str,
    current: &str,
    enabled: bool,
) -> impl IntoElement {
    let picked = enabled && current == mode;
    div()
        .id(SharedString::from(format!("thread-mode-{mode}")))
        .w_full()
        .p_2()
        .flex()
        .flex_col()
        .gap_1()
        .rounded(cx.theme().radius)
        .border_1()
        .when(picked, |row| {
            row.border_color(cx.theme().primary)
                .bg(cx.theme().list_active)
        })
        .when(!picked, |row| row.border_color(cx.theme().border))
        .when(enabled, |row| {
            row.cursor_pointer()
                .hover(|row| row.bg(cx.theme().list_hover))
        })
        .when(enabled, |row| {
            row.on_click(cx.listener(move |desk, _, _, cx| {
                desk.set_workspace_mode(mode);
                cx.notify();
            }))
        })
        .child(div().text_sm().child(title))
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(detail),
        )
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{
        compatible_models, folder_label, listed_models, menu_hits, menu_models,
        model_settings_rows, models_for_picker, shown_levels,
    };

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
    fn a_reasoning_level_hides_models_that_reject_it() {
        let models = vec![
            "openai:gpt-6-luna".to_string(),
            "openai:gpt-5.4".to_string(),
        ];
        let mut catalog = BTreeMap::new();
        catalog.insert("openai:gpt-6-luna".to_string(), vec!["none".to_string()]);
        catalog.insert(
            "openai:gpt-5.4".to_string(),
            vec!["none".to_string(), "high".to_string()],
        );
        assert_eq!(
            compatible_models(&models, &catalog, "high"),
            vec!["openai:gpt-5.4".to_string()]
        );
        assert_eq!(compatible_models(&models, &catalog, "none"), models);
        assert_eq!(compatible_models(&models, &catalog, ""), models);
        let menu = menu_models("openai:gpt-6-luna", &models, &catalog, "high");
        assert_eq!(menu, vec!["openai:gpt-5.4".to_string()]);
    }

    #[test]
    fn an_agent_picker_keeps_its_own_models() {
        let models = vec![
            "claude-sonnet-4-6".to_string(),
            "openai:gpt-5.4".to_string(),
        ];
        let allow = vec!["openai:gpt-5.4".to_string()];
        assert_eq!(models_for_picker(&models, &allow, true), models);
        assert_eq!(
            models_for_picker(&models, &allow, false),
            vec!["openai:gpt-5.4".to_string()]
        );
    }

    #[test]
    fn an_empty_allowlist_keeps_every_model() {
        let models = vec![
            "openai:gpt-6-luna".to_string(),
            "openai:gpt-5.4".to_string(),
        ];
        assert_eq!(listed_models(&models, &[]), models);
    }

    #[test]
    fn an_allowlist_keeps_catalog_order() {
        let models = vec![
            "openai:gpt-6-luna".to_string(),
            "openai:gpt-5.4".to_string(),
            "openai:gpt-5.5".to_string(),
        ];
        let allow = vec!["openai:gpt-5.5".to_string(), "openai:gpt-5.4".to_string()];
        assert_eq!(
            listed_models(&models, &allow),
            vec!["openai:gpt-5.4".to_string(), "openai:gpt-5.5".to_string()]
        );
    }

    #[test]
    fn an_allowlist_still_respects_the_thinking_table() {
        let models = vec![
            "openai:gpt-6-luna".to_string(),
            "openai:gpt-5.4".to_string(),
        ];
        let mut catalog = BTreeMap::new();
        catalog.insert("openai:gpt-6-luna".to_string(), vec!["none".to_string()]);
        catalog.insert(
            "openai:gpt-5.4".to_string(),
            vec!["none".to_string(), "high".to_string()],
        );
        let allow = vec![
            "openai:gpt-6-luna".to_string(),
            "openai:gpt-5.4".to_string(),
        ];
        let listed = listed_models(&models, &allow);
        assert_eq!(
            menu_models("openai:gpt-6-luna", &listed, &catalog, "high"),
            vec!["openai:gpt-5.4".to_string()]
        );
        let only_gpt54 = listed_models(&models, &["openai:gpt-5.4".to_string()]);
        assert_eq!(
            menu_models("openai:gpt-6-luna", &only_gpt54, &catalog, "none"),
            models
        );
    }

    #[test]
    fn settings_rows_keep_a_saved_id_that_left_the_catalog() {
        let thread = vec!["openai:gpt-5.4".to_string()];
        let bots = vec!["openai:gpt-5.4".to_string(), "openai:gpt-5.5".to_string()];
        let allow = vec![
            "openai:gpt-6-luna".to_string(),
            "openai:gpt-5.5".to_string(),
        ];
        assert_eq!(
            model_settings_rows(&thread, &bots, &allow),
            vec![
                "openai:gpt-6-luna".to_string(),
                "openai:gpt-5.4".to_string(),
                "openai:gpt-5.5".to_string(),
            ]
        );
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
