//! Chat panel rendered inside the `DockArea` shell.

use std::rc::Rc;

use gpui::{
    AnyElement, Context, Focusable as _, SharedString, StyleRefinement, Window, div, prelude::*, px,
};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::message_scroller::MessageScroller;
use mancer_protocol::{PermissionRequest, TurnSource};

use super::bots::{
    approval_is_focused, background_attention_banners, bot_header_bar, focused_approval_cards,
};
use super::pane::{
    PaneToggles, PanelState, agent_start, center_row, folder_label, input_panel, thread_column,
    thread_head,
};
use super::settings::Pane;
use super::transcript::{has_conversation, render_transcript_row};
use super::*;

impl Desk {
    pub(super) fn render_chat_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.sync_ui_states(window, cx);

        let has_folder = self.active_folder().is_some();
        let can_pick_folder = self.can_pick_folder();
        let active_bot = self.active_bot_id();

        let model_label = model_chip_label(self.opening, &self.model);
        let thinking_level: SharedString = if self.thinking.is_empty() {
            "none".into()
        } else {
            self.thinking.clone().into()
        };
        let title: SharedString = if self.preview.is_empty() {
            "New thread".into()
        } else {
            self.preview.clone().into()
        };
        let menu_choices = self.new_chat_choices();

        let mut main = div()
            .overflow_hidden()
            .bg(cx.theme().background)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .child(thread_head(
                cx,
                title,
                Pane::Chat,
                menu_choices,
                has_folder,
                PaneToggles {
                    code: self.code_open && has_folder,
                    term: self.terminal_open && has_folder,
                    git: self.git_open && has_folder,
                },
                self.thread.target.is_some() && !self.opening && !self.is_current_busy(),
            ));

        if !self.lua_issues.is_empty() {
            let text = format!(
                "Lua config failed. Built-in defaults or the last valid config stay active.\n{}",
                self.lua_issues.join("\n")
            );
            main = main.child(center_row(
                thread_column().child(Alert::warning("lua-config-warning", text).banner()),
            ));
        }

        if let Some(bot_id) = &active_bot {
            let bot_summary = self.bots.iter().find(|bot| &bot.config.id == bot_id);
            let running_turn = self
                .runs
                .keys()
                .any(|target| matches!(target, TurnSource::Bot { bot_id: id, .. } if id == bot_id));
            main = main.child(bot_header_bar(
                cx,
                bot_id,
                bot_summary,
                &self.takeovers,
                &self.live_views,
                running_turn,
            ));
        }

        let picking = !has_conversation(&self.lines) && !self.thread.chosen;
        if picking {
            let choices = self.new_chat_choices();
            let target_ref = self.thread.target.clone();
            let pending_ref = self.thread.pending_target.clone();
            main = main.child(
                div()
                    .flex_1()
                    .h_full()
                    .min_h(px(0.))
                    .min_w(px(0.))
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(agent_start(
                        cx,
                        &choices,
                        target_ref.as_ref(),
                        pending_ref.as_ref(),
                        &self.start_error,
                    )),
            );
        } else {
            let rows = Rc::new(self.sync_transcript_states(cx));
            let desk_handle = cx.entity();
            let scroller = MessageScroller::new(
                "transcript",
                self.scroller.clone(),
                move |index, _window, cx| {
                    let Some(row) = rows.get(index) else {
                        return div().into_any_element();
                    };
                    center_row(thread_column().child(render_transcript_row(
                        row,
                        index,
                        &desk_handle,
                        cx,
                    )))
                    .into_any_element()
                },
            )
            .with_row_style(StyleRefinement::default().pb_4())
            .with_bottom_fade(cx.theme().background);

            main = main.child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .min_w(px(0.))
                    .w_full()
                    .child(scroller),
            );
        }

        let mut focused_approvals: Vec<PermissionRequest> = Vec::new();
        let mut background_approvals: Vec<PermissionRequest> = Vec::new();
        for request in self.approvals.values() {
            if approval_is_focused(
                request,
                self.thread.target.as_ref(),
                self.thread.pending_target.as_ref(),
            ) {
                focused_approvals.push(request.clone());
            } else {
                background_approvals.push(request.clone());
            }
        }
        let background_takeovers: Vec<TakeoverState> = self
            .takeovers
            .values()
            .filter(|takeover| active_bot.as_ref() != Some(&takeover.bot_id))
            .cloned()
            .collect();

        if !background_approvals.is_empty() || !background_takeovers.is_empty() {
            let bots_snap = self.bots.clone();
            main = main.child(center_row(thread_column().pb_2().child(
                background_attention_banners(
                    cx,
                    &background_approvals,
                    &background_takeovers,
                    &bots_snap,
                ),
            )));
        }

        if !focused_approvals.is_empty() {
            let deciding_snap = self.deciding.clone();
            let bots_snap = self.bots.clone();
            main = main.child(center_row(thread_column().pb_2().child(
                focused_approval_cards(cx, &focused_approvals, &deciding_snap, &bots_snap),
            )));
        }

        let running = self.is_current_running();
        let ready = !self.is_current_busy() && !self.composer.read(cx).value().trim().is_empty();
        let focused = self.composer.read(cx).focus_handle(cx).is_focused(window);
        let show_mentions = has_folder && self.mention.is_some() && !self.paths.is_empty();
        let paths = if show_mentions {
            self.paths.clone()
        } else {
            Vec::new()
        };
        let folder_chip: Option<SharedString> = if let Some(folder) = self.active_folder() {
            Some(folder_label(folder).into())
        } else if can_pick_folder {
            Some("folder".into())
        } else {
            None
        };

        if !picking {
            main = main.child(input_panel(
                cx,
                self.composer.clone(),
                self.model_combo.clone(),
                self.thinking_combo.clone(),
                PanelState {
                    model: model_label,
                    thinking: thinking_level,
                    folder: folder_chip,
                    can_pick_folder,
                    has_folder,
                    ready,
                    running,
                    focused,
                    show_mentions,
                    paths,
                },
            ));
        }

        main.into_any_element()
    }
}

fn model_chip_label(opening: bool, model: &str) -> SharedString {
    if opening {
        "loading".into()
    } else if model.is_empty() {
        "model".into()
    } else {
        model.to_string().into()
    }
}

#[cfg(test)]
mod tests {
    use super::model_chip_label;

    #[test]
    fn model_chip_label_shows_loading_while_opening() {
        assert_eq!(model_chip_label(true, ""), "loading");
        assert_eq!(model_chip_label(true, "openai:gpt-6-luna"), "loading");
        assert_eq!(model_chip_label(false, ""), "model");
        assert_eq!(
            model_chip_label(false, "openai:gpt-6-luna"),
            "openai:gpt-6-luna"
        );
    }
}
