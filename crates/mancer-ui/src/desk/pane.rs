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
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Selectable, Sizable as _, StyledExt as _,
    h_flex,
};
use mancer_protocol::{ContextUsage, OpenTarget, SlashCommand, TurnSource};

use super::*;

pub(super) const THREAD_COLUMN_WIDTH: f32 = 720.;
pub(super) const BAR_HEIGHT: f32 = 36.;
/// Model menus use the thread column width so a full catalog id stays visible.
pub(super) const MODEL_MENU_WIDTH: f32 = THREAD_COLUMN_WIDTH;
/// Model chip labels grow to this width before they ellipsize.
pub(super) const MODEL_CHIP_LABEL_MAX: f32 = 480.;
const CHIP_LABEL_MAX: f32 = 160.;

/// Thread menu in the top header bar.
pub(super) fn thread_actions(
    desk_handle: Entity<Desk>,
    choices: Vec<NewChatChoice>,
    can_clear: bool,
) -> Div {
    let thread_menu_btn = icon_button("thread-menu")
        .icon(IconName::Ellipsis)
        .xsmall()
        .ghost()
        .tooltip("Thread actions")
        .dropdown_menu_with_anchor(Anchor::TopRight, {
            let desk_handle = desk_handle.clone();
            move |menu, window, cx| {
                let choices = choices.clone();
                let desk_for_new = desk_handle.clone();
                let desk_for_clear = desk_handle.clone();
                menu.submenu("New thread", window, cx, move |mut sub, _, _| {
                    if choices.is_empty() {
                        sub = sub.item(PopupMenuItem::new("No targets saved").disabled(true));
                    } else {
                        for choice in choices.clone() {
                            let desk = desk_for_new.clone();
                            let label: SharedString = choice.menu_label().into();
                            sub = sub.item(PopupMenuItem::new(label).on_click(
                                move |_, window, cx| {
                                    desk.update(cx, |desk, cx| {
                                        desk.choose_new_chat(choice.clone(), window, cx);
                                        desk.composer.focus_handle(cx).focus(window, cx);
                                        cx.notify();
                                    });
                                },
                            ));
                        }
                    }
                    sub
                })
                .separator()
                .item(
                    PopupMenuItem::new("Clear chat")
                        .disabled(!can_clear)
                        .on_click(move |_, _, cx| {
                            desk_for_clear.update(cx, |desk, cx| {
                                desk.clear_chat();
                                cx.notify();
                            });
                        }),
                )
            }
        });

    h_flex()
        .flex_none()
        .items_center()
        .gap_1()
        .child(thread_menu_btn)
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
    pub(super) usage: Option<ContextUsage>,
    pub(super) ready: bool,
    pub(super) running: bool,
    pub(super) voice: super::voice::VoicePhase,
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
        usage,
        ready,
        running,
        voice,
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
        .id("composer-left-tools")
        .debug_selector(|| "composer-left-tools".to_string())
        .flex_shrink_0()
        .max_w_full()
        .items_center()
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
        )
        .child({
            let (mic_icon, mic_tip) = match voice {
                super::voice::VoicePhase::Idle => (Icon::from(IconName::Mic), "Record voice"),
                super::voice::VoicePhase::Recording => {
                    (Icon::from(AssetIcon::MicOff), "Stop recording")
                }
                super::voice::VoicePhase::Transcribing => {
                    (Icon::from(IconName::Mic), "Transcribing...")
                }
            };
            icon_button("voice-input")
                .icon(mic_icon)
                .xsmall()
                .tooltip(mic_tip)
                .when(voice == super::voice::VoicePhase::Idle, |btn| btn.ghost())
                .when(voice == super::voice::VoicePhase::Recording, |btn| {
                    btn.danger()
                })
                .when(voice == super::voice::VoicePhase::Transcribing, |btn| {
                    btn.ghost().loading(true).disabled(true)
                })
                .on_click(cx.listener(|desk, _, window, cx| {
                    desk.toggle_voice(window, cx);
                }))
        })
        .when(voice != super::voice::VoicePhase::Idle, |row| {
            let status = match voice {
                super::voice::VoicePhase::Idle => "",
                super::voice::VoicePhase::Recording => "Recording",
                super::voice::VoicePhase::Transcribing => "Transcribing...",
            };
            row.child(
                div()
                    .debug_selector(|| "composer-voice-status".to_string())
                    .text_xs()
                    .text_color(if voice == super::voice::VoicePhase::Recording {
                        cx.theme().danger
                    } else {
                        cx.theme().muted_foreground
                    })
                    .child(status),
            )
        })
        .when_some(usage.and_then(context_meter_display), |row, meter| {
            row.child(render_context_meter(meter, cx))
        });

    // Keep controls on one line at normal widths. The right cluster takes the
    // leftover space so Cancel can replace Send without wrapping the row.
    // Wrap onto a right-aligned second row only when the pane is too narrow.
    // Do not clip this row. The model menu opens above it.
    let mut right_tools = h_flex()
        .id("composer-right-tools")
        .debug_selector(|| "composer-right-tools".to_string())
        .ml_auto()
        .flex_grow_1()
        .flex_shrink_1()
        .flex_basis(px(0.))
        .min_w(px(0.))
        .max_w_full()
        .items_center()
        .justify_end()
        .gap_1();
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
                .flex_shrink_1()
                .min_w(px(72.))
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
                        .menu_width(px(MODEL_MENU_WIDTH))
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
                            chip_trigger(
                                "model-chip",
                                label,
                                trigger.is_open(),
                                MODEL_CHIP_LABEL_MAX,
                                cx,
                            )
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
                        chip_trigger(
                            "thinking-chip",
                            label,
                            trigger.is_open(),
                            CHIP_LABEL_MAX,
                            cx,
                        )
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
        .id("composer-toolbar")
        .debug_selector(|| "composer-toolbar".to_string())
        .w_full()
        .min_w(px(0.))
        .px_2()
        .pb_2()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_x_2()
        .gap_y_1()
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
        .id("composer-card")
        .debug_selector(|| "composer-card".to_string())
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
        .debug_selector(move || id.to_string())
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
    label_max: f32,
    cx: &gpui::App,
) -> gpui::Stateful<Div> {
    let bg = if open {
        cx.theme().secondary_active
    } else {
        cx.theme().secondary
    };
    let tip = label.clone();
    let shown = match id {
        "model-chip" | "build-model-chip" => selected_model_chip_label(label.as_ref()),
        _ => label,
    };
    div()
        .id(id)
        .debug_selector(move || id.to_string())
        .h(px(24.))
        .px_2()
        .when(id == "model-chip", |chip| {
            chip.flex_shrink_1().min_w(px(0.))
        })
        .when(id != "model-chip", |chip| chip.flex_shrink_0())
        .rounded(cx.theme().radius)
        .bg(bg)
        .hover(|s| s.bg(cx.theme().secondary_hover))
        .flex()
        .items_center()
        .gap_1()
        .text_xs()
        .text_color(cx.theme().foreground)
        .cursor_pointer()
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .child(
            div()
                .when(id == "model-chip", |label| {
                    label
                        .debug_selector(|| "model-chip-label".to_string())
                        .flex_shrink_1()
                })
                .max_w(px(label_max))
                .min_w(px(0.))
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .child(shown),
        )
        .child(
            Icon::new(IconName::ChevronDown)
                .xsmall()
                .flex_shrink_0()
                .text_color(cx.theme().muted_foreground),
        )
}

/// Label for a selected model chip.
///
/// The catalog id stays the stored value. The chip hides the `openrouter:` prefix.
pub(super) fn selected_model_chip_label(id: &str) -> SharedString {
    match id.strip_prefix("openrouter:") {
        Some(rest) if !rest.is_empty() => rest.into(),
        _ => id.into(),
    }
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

const CONTEXT_BAR_WIDTH: f32 = 28.;
const CONTEXT_WARNING_PERCENT: u8 = 75;
const CONTEXT_DANGER_PERCENT: u8 = 90;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ContextLevel {
    Normal,
    Warning,
    Danger,
}

#[derive(Clone, Debug, PartialEq)]
struct ContextMeterDisplay {
    percent: u8,
    fill_ratio: f32,
    level: ContextLevel,
    label: SharedString,
    tooltip: SharedString,
}

fn context_meter_display(usage: ContextUsage) -> Option<ContextMeterDisplay> {
    if usage.size == 0 {
        return None;
    }
    let remaining = usage.size.saturating_sub(usage.used);
    let clamped = usage.used.min(usage.size);
    let percent = if usage.used >= usage.size {
        100
    } else {
        let rounded =
            (u128::from(usage.used) * 100 + u128::from(usage.size) / 2) / u128::from(usage.size);
        u8::try_from(rounded.min(100)).unwrap_or(100)
    };
    let fill_ratio = (clamped as f64 / usage.size as f64).clamp(0.0, 1.0) as f32;
    let level = if percent >= CONTEXT_DANGER_PERCENT {
        ContextLevel::Danger
    } else if percent >= CONTEXT_WARNING_PERCENT {
        ContextLevel::Warning
    } else {
        ContextLevel::Normal
    };
    let label = format!("{percent}% · {} left", format_tokens_compact(remaining)).into();
    let mut tooltip = format!(
        "Context: {} / {} tokens ({percent}% full, {} left)",
        format_tokens_exact(usage.used),
        format_tokens_exact(usage.size),
        format_tokens_exact(remaining),
    );
    if let Some(cache) = cache_hit_line(usage) {
        tooltip.push_str(". ");
        tooltip.push_str(&cache);
    }
    let tooltip = tooltip.into();
    Some(ContextMeterDisplay {
        percent,
        fill_ratio,
        level,
        label,
        tooltip,
    })
}

fn render_context_meter(meter: ContextMeterDisplay, cx: &App) -> impl IntoElement {
    let fill_width = if meter.fill_ratio <= 0.0 {
        px(0.)
    } else {
        px((CONTEXT_BAR_WIDTH * meter.fill_ratio).clamp(2., CONTEXT_BAR_WIDTH))
    };
    let (bar_color, text_color) = match meter.level {
        ContextLevel::Normal => (cx.theme().primary, cx.theme().muted_foreground),
        ContextLevel::Warning => (cx.theme().warning, cx.theme().warning),
        ContextLevel::Danger => (cx.theme().danger, cx.theme().danger),
    };
    let tip = meter.tooltip;
    div()
        .id("context-meter")
        .h(px(24.))
        .px_1()
        .rounded(cx.theme().radius)
        .flex()
        .items_center()
        .gap_1p5()
        .flex_shrink_0()
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .child(
            div()
                .w(px(CONTEXT_BAR_WIDTH))
                .h(px(4.))
                .rounded_full()
                .bg(cx.theme().secondary)
                .overflow_hidden()
                .child(div().h_full().w(fill_width).rounded_full().bg(bar_color)),
        )
        .child(
            div()
                .text_xs()
                .text_color(text_color)
                .whitespace_nowrap()
                .child(meter.label),
        )
}

/// Last-call cache hit rate. Absent when the agent did not report both counts.
fn cache_hit_line(usage: ContextUsage) -> Option<String> {
    let prompt = usage.prompt?;
    let cached = usage.cached?;
    if prompt == 0 {
        return None;
    }
    let capped = cached.min(prompt);
    let rounded = (u128::from(capped) * 100 + u128::from(prompt) / 2) / u128::from(prompt);
    let percent = u8::try_from(rounded.min(100)).unwrap_or(100);
    Some(format!(
        "Cache hit: {percent}% ({} / {} prompt tokens)",
        format_tokens_exact(cached),
        format_tokens_exact(prompt),
    ))
}

fn format_tokens_compact(tokens: u64) -> String {
    if tokens < 1_000 {
        return tokens.to_string();
    }
    if tokens < 9_950 {
        let tenths = (tokens + 50) / 100;
        let whole = tenths / 10;
        let frac = tenths % 10;
        return if frac == 0 {
            format!("{whole}k")
        } else {
            format!("{whole}.{frac}k")
        };
    }
    if tokens < 999_500 {
        let k = (tokens + 500) / 1_000;
        return format!("{k}k");
    }
    if tokens < 9_950_000 {
        let tenths = (tokens + 50_000) / 100_000;
        let whole = tenths / 10;
        let frac = tenths % 10;
        return if frac == 0 {
            format!("{whole}M")
        } else {
            format!("{whole}.{frac}M")
        };
    }
    let m = (tokens + 500_000) / 1_000_000;
    format!("{m}M")
}

fn format_tokens_exact(tokens: u64) -> String {
    let raw = tokens.to_string();
    let len = raw.len();
    let mut out = String::with_capacity(len + len / 3);
    for (idx, ch) in raw.chars().enumerate() {
        if idx > 0 && (len - idx).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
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

    use mancer_protocol::ContextUsage;

    use super::{
        ContextLevel, cache_hit_line, compatible_models, context_meter_display, folder_label,
        format_tokens_compact, format_tokens_exact, listed_models, menu_hits, menu_models,
        model_settings_rows, models_for_picker, selected_model_chip_label, shown_levels,
    };

    #[test]
    fn a_selected_openrouter_model_hides_the_provider_prefix() {
        assert_eq!(
            selected_model_chip_label("openrouter:deepseek/deepseek-v4.1-flash-1214"),
            "deepseek/deepseek-v4.1-flash-1214"
        );
        assert_eq!(
            selected_model_chip_label("openai:gpt-6-luna"),
            "openai:gpt-6-luna"
        );
        assert_eq!(selected_model_chip_label("openrouter:"), "openrouter:");
    }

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

    #[test]
    fn context_meter_formats_percent_remaining_levels_and_tooltip() {
        assert!(
            context_meter_display(ContextUsage {
                used: 100,
                size: 0,
                ..Default::default()
            })
            .is_none()
        );

        let normal = context_meter_display(ContextUsage {
            used: 68_000,
            size: 200_000,
            ..Default::default()
        });
        assert!(normal.is_some());
        if let Some(meter) = normal {
            assert_eq!(meter.percent, 34);
            assert_eq!(meter.level, ContextLevel::Normal);
            assert_eq!(meter.label.as_ref(), "34% · 132k left");
            assert_eq!(
                meter.tooltip.as_ref(),
                "Context: 68,000 / 200,000 tokens (34% full, 132,000 left)"
            );
        }

        let cached = context_meter_display(ContextUsage {
            used: 16_950,
            size: 1_000_000,
            prompt: Some(16_950),
            cached: Some(15_104),
        });
        assert_eq!(
            cached.as_ref().map(|meter| meter.tooltip.as_ref()),
            Some(
                "Context: 16,950 / 1,000,000 tokens (2% full, 983,050 left). Cache hit: 89% (15,104 / 16,950 prompt tokens)"
            )
        );
        assert!(
            cache_hit_line(ContextUsage {
                used: 16_950,
                size: 1_000_000,
                prompt: Some(16_950),
                cached: None,
            })
            .is_none()
        );
        assert_eq!(
            cache_hit_line(ContextUsage {
                used: 1_000,
                size: 200_000,
                prompt: Some(1_000),
                cached: Some(0),
            })
            .as_deref(),
            Some("Cache hit: 0% (0 / 1,000 prompt tokens)")
        );

        let warning = context_meter_display(ContextUsage {
            used: 150_000,
            size: 200_000,
            ..Default::default()
        });
        assert_eq!(
            warning
                .as_ref()
                .map(|m| (m.percent, m.level, m.label.as_ref())),
            Some((75, ContextLevel::Warning, "75% · 50k left"))
        );

        let danger = context_meter_display(ContextUsage {
            used: 185_000,
            size: 200_000,
            ..Default::default()
        });
        assert_eq!(
            danger
                .as_ref()
                .map(|m| (m.percent, m.level, m.label.as_ref())),
            Some((93, ContextLevel::Danger, "93% · 15k left"))
        );

        let full = context_meter_display(ContextUsage {
            used: 210_000,
            size: 200_000,
            ..Default::default()
        });
        assert_eq!(
            full.as_ref()
                .map(|m| (m.percent, m.level, m.label.as_ref(), m.fill_ratio)),
            Some((100, ContextLevel::Danger, "100% · 0 left", 1.0))
        );
    }

    #[test]
    fn token_formatters_handle_compact_and_exact_ranges() {
        assert_eq!(format_tokens_compact(0), "0");
        assert_eq!(format_tokens_compact(950), "950");
        assert_eq!(format_tokens_compact(1_000), "1k");
        assert_eq!(format_tokens_compact(1_500), "1.5k");
        assert_eq!(format_tokens_compact(9_950), "10k");
        assert_eq!(format_tokens_compact(132_000), "132k");
        assert_eq!(format_tokens_compact(999_500), "1M");
        assert_eq!(format_tokens_compact(1_250_000), "1.3M");
        assert_eq!(format_tokens_compact(2_000_000), "2M");
        assert_eq!(format_tokens_exact(0), "0");
        assert_eq!(format_tokens_exact(950), "950");
        assert_eq!(format_tokens_exact(68_000), "68,000");
        assert_eq!(format_tokens_exact(1_250_000), "1,250,000");
    }

    #[gpui::test]
    fn composer_toolbar_never_overlaps_context_meter_at_default_or_narrow_width(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::session::Link;
        use gpui::{
            Context, Entity, Render, ScrollHandle, SharedString, Window, div, prelude::*, px,
        };
        use mancer_protocol::ContextUsage;

        struct ComposerProbe {
            desk: Entity<crate::desk::Desk>,
            width: f32,
        }

        impl Render for ComposerProbe {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let panel = self.desk.update(cx, |desk, cx| {
                    let composer = desk.composer.clone();
                    let model_combo = desk.model_combo.clone();
                    let thinking_combo = desk.thinking_combo.clone();
                    super::input_panel(
                        cx,
                        composer,
                        model_combo,
                        thinking_combo,
                        super::PanelState {
                            model: SharedString::from("openai:gpt-6.1-terra"),
                            thinking: SharedString::from("none"),
                            folder: Some(SharedString::from("project-root")),
                            folder_path: Some(SharedString::from("/tmp/project-root")),
                            can_pick_folder: true,
                            has_folder: true,
                            usage: Some(ContextUsage {
                                used: 0,
                                size: 128_000,
                                ..Default::default()
                            }),
                            ready: true,
                            running: true,
                            voice: super::super::voice::VoicePhase::Idle,
                            focused: true,
                            show_mentions: false,
                            paths: Vec::new(),
                            show_commands: false,
                            commands: Vec::new(),
                            suggest_index: 0,
                            suggest_lift: 0.0,
                            suggest_scroll: ScrollHandle::new(),
                        },
                    )
                    .into_any_element()
                });
                div().w(px(self.width)).p_2().child(panel)
            }
        }

        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::theme::apply_mancer_theme(cx);
        });

        let (view, cx) = cx.add_window_view(|window, cx| {
            let desk = cx.new(|cx| crate::desk::Desk::build_for_window(Link::pair().0, window, cx));
            ComposerProbe {
                desk,
                width: super::THREAD_COLUMN_WIDTH,
            }
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });

        let (Some(left), Some(right)) = (
            cx.debug_bounds("composer-left-tools"),
            cx.debug_bounds("composer-right-tools"),
        ) else {
            panic!("composer toolbar bounds missing at default width");
        };
        assert!(
            left.right() <= right.left(),
            "left {left:?} overlapped right {right:?} at default column width"
        );
        assert!(
            (left.origin.y - right.origin.y).abs() <= px(2.),
            "default width should stay on one row: left={left:?}, right={right:?}"
        );

        cx.update(|window, cx| {
            view.update(cx, |probe, cx| {
                probe.width = 440.;
                cx.notify();
            });
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });

        let (Some(narrow_left), Some(narrow_right)) = (
            cx.debug_bounds("composer-left-tools"),
            cx.debug_bounds("composer-right-tools"),
        ) else {
            panic!("composer toolbar bounds missing at narrow width");
        };
        let separated_horizontally = narrow_left.right() <= narrow_right.left();
        let separated_vertically = narrow_left.bottom() <= narrow_right.top();
        assert!(
            separated_horizontally || separated_vertically,
            "narrow toolbar overlapped: left={narrow_left:?}, right={narrow_right:?}"
        );
    }

    #[gpui::test]
    fn composer_keeps_height_when_cancel_replaces_send(cx: &mut gpui::TestAppContext) {
        use crate::session::Link;
        use gpui::{
            Context, Entity, Render, ScrollHandle, SharedString, Window, div, prelude::*, px,
        };
        use mancer_protocol::ContextUsage;

        struct ComposerProbe {
            desk: Entity<crate::desk::Desk>,
            running: bool,
        }

        impl Render for ComposerProbe {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let running = self.running;
                let panel = self.desk.update(cx, |desk, cx| {
                    let composer = desk.composer.clone();
                    let model_combo = desk.model_combo.clone();
                    let thinking_combo = desk.thinking_combo.clone();
                    super::input_panel(
                        cx,
                        composer,
                        model_combo,
                        thinking_combo,
                        super::PanelState {
                            model: SharedString::from(
                                "openrouter:deepseek/deepseek-v4.1-flash-1214",
                            ),
                            thinking: SharedString::from("medium"),
                            folder: Some(SharedString::from("test4")),
                            folder_path: Some(SharedString::from("/tmp/test4")),
                            can_pick_folder: true,
                            has_folder: true,
                            usage: Some(ContextUsage {
                                used: 20_000,
                                size: 1_000_000,
                                ..Default::default()
                            }),
                            ready: false,
                            running,
                            voice: super::super::voice::VoicePhase::Idle,
                            focused: true,
                            show_mentions: false,
                            paths: Vec::new(),
                            show_commands: false,
                            commands: Vec::new(),
                            suggest_index: 0,
                            suggest_lift: 0.0,
                            suggest_scroll: ScrollHandle::new(),
                        },
                    )
                    .into_any_element()
                });
                div().w(px(super::THREAD_COLUMN_WIDTH)).p_2().child(panel)
            }
        }

        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::theme::apply_mancer_theme(cx);
        });

        let (view, cx) = cx.add_window_view(|window, cx| {
            let desk = cx.new(|cx| crate::desk::Desk::build_for_window(Link::pair().0, window, cx));
            ComposerProbe {
                desk,
                running: false,
            }
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });

        let Some(idle_card) = cx.debug_bounds("composer-card") else {
            panic!("composer card bounds missing while idle");
        };
        let (Some(idle_left), Some(idle_right)) = (
            cx.debug_bounds("composer-left-tools"),
            cx.debug_bounds("composer-right-tools"),
        ) else {
            panic!("composer toolbar bounds missing while idle");
        };
        assert!(
            (idle_left.origin.y - idle_right.origin.y).abs() <= px(2.),
            "idle toolbar wrapped: left={idle_left:?}, right={idle_right:?}"
        );

        cx.update(|window, cx| {
            view.update(cx, |probe, cx| {
                probe.running = true;
                cx.notify();
            });
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });

        let Some(running_card) = cx.debug_bounds("composer-card") else {
            panic!("composer card bounds missing while running");
        };
        let (Some(running_left), Some(running_right)) = (
            cx.debug_bounds("composer-left-tools"),
            cx.debug_bounds("composer-right-tools"),
        ) else {
            panic!("composer toolbar bounds missing while running");
        };
        assert!(
            (running_card.size.height - idle_card.size.height).abs() <= px(1.),
            "composer height jumped from {:?} to {:?}",
            idle_card.size.height,
            running_card.size.height
        );
        assert!(
            (running_left.origin.y - running_right.origin.y).abs() <= px(2.),
            "running toolbar wrapped: left={running_left:?}, right={running_right:?}"
        );
    }

    #[gpui::test]
    fn model_picker_shows_the_full_model_name(cx: &mut gpui::TestAppContext) {
        use crate::session::Link;
        use gpui::{
            Context, Entity, Modifiers, Render, ScrollHandle, SharedString, Window, div,
            prelude::*, px, size,
        };
        use gpui_kit::base::Root;

        const MODEL: &str = "openrouter:deepseek/deepseek-v4.1-flash";
        const CHIP: &str = "deepseek/deepseek-v4.1-flash";

        struct ComposerProbe {
            desk: Entity<crate::desk::Desk>,
        }

        impl Render for ComposerProbe {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let panel = self.desk.update(cx, |desk, cx| {
                    let composer = desk.composer.clone();
                    let model_combo = desk.model_combo.clone();
                    let thinking_combo = desk.thinking_combo.clone();
                    super::input_panel(
                        cx,
                        composer,
                        model_combo,
                        thinking_combo,
                        super::PanelState {
                            model: SharedString::from(MODEL),
                            thinking: SharedString::from("none"),
                            folder: None,
                            folder_path: None,
                            can_pick_folder: false,
                            has_folder: false,
                            usage: None,
                            ready: true,
                            running: false,
                            voice: super::super::voice::VoicePhase::Idle,
                            focused: true,
                            show_mentions: false,
                            paths: Vec::new(),
                            show_commands: false,
                            commands: Vec::new(),
                            suggest_index: 0,
                            suggest_lift: 0.0,
                            suggest_scroll: ScrollHandle::new(),
                        },
                    )
                    .into_any_element()
                });
                div()
                    .size_full()
                    .p_2()
                    .child(panel)
                    .child(
                        div().flex().child(
                            div()
                                .debug_selector(|| "model-name-xs".to_string())
                                .text_xs()
                                .whitespace_nowrap()
                                .child(CHIP),
                        ),
                    )
                    .child(
                        div().flex().child(
                            div()
                                .debug_selector(|| "model-name-sm".to_string())
                                .text_sm()
                                .whitespace_nowrap()
                                .child(MODEL),
                        ),
                    )
            }
        }

        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::theme::apply_mancer_theme(cx);
        });

        let (_, cx) = cx.add_window_view(|window, cx| {
            let desk = cx.new(|cx| crate::desk::Desk::build_for_window(Link::pair().0, window, cx));
            let probe = cx.new(|_| ComposerProbe { desk });
            Root::new(probe, window, cx)
        });
        cx.simulate_resize(size(px(1200.), px(800.)));
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });

        let Some(chip) = cx.debug_bounds("model-chip") else {
            panic!("model chip bounds missing");
        };
        cx.simulate_click(chip.center(), Modifiers::default());
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });

        let Some(label) = cx.debug_bounds("model-chip-label") else {
            panic!("model chip label bounds missing");
        };
        let Some(xs) = cx.debug_bounds("model-name-xs") else {
            panic!("unconstrained model name bounds missing");
        };
        let Some(sm) = cx.debug_bounds("model-name-sm") else {
            panic!("menu model name bounds missing");
        };
        let Some(menu) = cx.debug_bounds("manage-models") else {
            panic!("model menu did not open");
        };

        assert!(
            label.size.width + px(1.) >= xs.size.width,
            "chip clipped the model name: label={:?} full={:?}",
            label.size.width,
            xs.size.width
        );
        assert!(
            menu.size.width + px(1.) >= sm.size.width,
            "menu clipped the model name: menu={:?} full={:?}",
            menu.size.width,
            sm.size.width
        );
    }

    #[gpui::test]
    fn composer_voice_status_renders_and_transcript_inserts_without_sending(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::session::Link;
        use gpui::{
            Context, Entity, Render, ScrollHandle, SharedString, Window, div, prelude::*, px,
        };
        use mancer_protocol::TurnSource;

        struct VoiceProbe {
            desk: Entity<crate::desk::Desk>,
            voice: super::super::voice::VoicePhase,
        }

        impl Render for VoiceProbe {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let voice = self.voice;
                let panel = self.desk.update(cx, |desk, cx| {
                    let composer = desk.composer.clone();
                    let model_combo = desk.model_combo.clone();
                    let thinking_combo = desk.thinking_combo.clone();
                    super::input_panel(
                        cx,
                        composer,
                        model_combo,
                        thinking_combo,
                        super::PanelState {
                            model: SharedString::from("openai:gpt-6.1-terra"),
                            thinking: SharedString::from("none"),
                            folder: None,
                            folder_path: None,
                            can_pick_folder: false,
                            has_folder: false,
                            usage: None,
                            ready: voice == super::super::voice::VoicePhase::Idle,
                            running: false,
                            voice,
                            focused: true,
                            show_mentions: false,
                            paths: Vec::new(),
                            show_commands: false,
                            commands: Vec::new(),
                            suggest_index: 0,
                            suggest_lift: 0.0,
                            suggest_scroll: ScrollHandle::new(),
                        },
                    )
                    .into_any_element()
                });
                div().w(px(super::THREAD_COLUMN_WIDTH)).p_2().child(panel)
            }
        }

        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::theme::apply_mancer_theme(cx);
        });

        let (link, rx) = Link::pair();
        let link_cell = std::rc::Rc::new(std::cell::RefCell::new(Some(link)));
        let (view, cx) = cx.add_window_view(move |window, cx| {
            let link = link_cell
                .borrow_mut()
                .take()
                .unwrap_or_else(|| Link::pair().0);
            let desk = cx.new(|cx| crate::desk::Desk::build_for_window(link, window, cx));
            VoiceProbe {
                desk,
                voice: super::super::voice::VoicePhase::Recording,
            }
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        assert!(
            cx.debug_bounds("composer-voice-status").is_some(),
            "recording status should appear on composer"
        );

        cx.update(|window, cx| {
            let desk = view.read(cx).desk.clone();
            desk.update(cx, |desk, cx| {
                desk.thread.target = Some(TurnSource::Chief {
                    thread_id: "main".to_string(),
                });
                desk.voice = super::super::voice::VoiceState::Transcribing;
                desk.composer.update(cx, |composer, cx| {
                    composer.set_value("draft", window, cx);
                });
                desk.send_prompt("draft".to_string(), window, cx);
                desk.voice = super::super::voice::VoiceState::Idle;
                desk.insert_transcript("spoken words", window, cx);
                assert_eq!(
                    desk.composer.read(cx).value().as_ref(),
                    "draft spoken words"
                );
            });
            view.update(cx, |probe, cx| {
                probe.voice = super::super::voice::VoicePhase::Idle;
                cx.notify();
            });
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();

        assert!(
            rx.try_recv().is_err(),
            "voice transcription and guarded send must not dispatch a prompt"
        );
        assert!(
            cx.debug_bounds("composer-voice-status").is_none(),
            "idle voice status should disappear"
        );
    }
}
