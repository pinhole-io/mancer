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

mod anchor;
mod context_meter;
mod meter_row;
mod model;
mod panel;
mod thread;

pub(super) use anchor::chip_trigger;
#[cfg(test)]
use context_meter::ContextLevel;
#[cfg(test)]
use meter_row::{
    cache_hit_line, context_meter_display, format_tokens_compact, format_tokens_exact,
};
pub(super) use model::{
    compatible_models, folder_label, listed_models, manage_models_link, menu_hits, menu_models,
    model_settings_rows, models_for_picker, selected_model_chip_label, shown_levels,
};
pub(super) use panel::input_panel;
pub(super) use thread::open_thread_dialog;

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

#[derive(IntoElement)]
struct MentionAnchor;

#[cfg(test)]
mod tests;
