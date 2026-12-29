//! Chat panel rendered inside the `DockArea` shell.

use std::rc::Rc;

use gpui::{
    AnyElement, Context, Focusable as _, KeyDownEvent, SharedString, StyleRefinement, Window, div,
    linear_color_stop, linear_gradient, prelude::*, px, rems,
};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::message_scroller::MessageScroller;
use mancer_protocol::{PermissionRequest, QuestionRequest, TurnSource};

use super::bots::{
    approval_is_focused, background_attention_banners, bot_header_bar, focused_approval_cards,
    focused_question_cards, question_is_focused,
};
use super::pane::{PanelState, agent_start, center_row, folder_label, input_panel, thread_column};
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
        let mut main = div()
            .overflow_hidden()
            .bg(cx.theme().background)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .on_key_down(cx.listener(|desk, event: &KeyDownEvent, window, cx| {
                desk.select_chat_text(event, window, cx);
            }));

        if !self.lua_issues.is_empty() {
            let text = format!(
                "Lua config failed. Built-in defaults or the last valid config stay active.\n{}",
                self.lua_issues.join("\n")
            );
            main = main.child(center_row(
                thread_column().child(Alert::warning("lua-config-warning", text).banner()),
            ));
        }

        if self.features.bots
            && let Some(bot_id) = &active_bot
        {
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

            // `MessageScroller` fades only its bottom edge. This overlay adds
            // the matching top fade while rows are scrolled out of view above.
            let top = self.scroller.read(cx).logical_scroll_top();
            let content_above = top.item_ix > 0 || top.offset_in_item > px(0.);
            let background = cx.theme().background;

            main = main.child(
                div()
                    .relative()
                    .flex_1()
                    .min_h(px(0.))
                    .min_w(px(0.))
                    .w_full()
                    .child(scroller)
                    .when(content_above, |this| {
                        this.child(div().absolute().top_0().left_0().right_0().h(rems(3.)).bg(
                            linear_gradient(
                                180.,
                                linear_color_stop(background, 0.),
                                linear_color_stop(background.opacity(0.), 1.),
                            ),
                        ))
                    }),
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
        let mut focused_questions: Vec<QuestionRequest> = Vec::new();
        let mut background_questions: Vec<QuestionRequest> = Vec::new();
        for request in self.questions.values() {
            if question_is_focused(
                request,
                self.thread.target.as_ref(),
                self.thread.pending_target.as_ref(),
            ) {
                focused_questions.push(request.clone());
            } else {
                background_questions.push(request.clone());
            }
        }
        let background_takeovers: Vec<TakeoverState> = if self.features.bots {
            self.takeovers
                .values()
                .filter(|takeover| active_bot.as_ref() != Some(&takeover.bot_id))
                .cloned()
                .collect()
        } else {
            Vec::new()
        };

        if !background_approvals.is_empty()
            || !background_questions.is_empty()
            || !background_takeovers.is_empty()
        {
            let bots_snap = self.bots.clone();
            main = main.child(center_row(thread_column().pb_2().child(
                background_attention_banners(
                    cx,
                    &background_approvals,
                    &background_questions,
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

        if !focused_questions.is_empty() {
            let answering_snap = self.answering.clone();
            let question_input = self.question_input.clone();
            let question_input_id = self.question_input_id.clone();
            main = main.child(center_row(thread_column().pb_2().child(
                focused_question_cards(
                    cx,
                    &focused_questions,
                    &answering_snap,
                    &question_input,
                    question_input_id.as_ref(),
                ),
            )));
        }

        let running = self.is_current_running();
        let voice = self.voice.phase();
        let ready = !self.is_current_busy()
            && voice == super::voice::VoicePhase::Idle
            && !self.composer.read(cx).value().trim().is_empty();
        let focused = self.composer.read(cx).focus_handle(cx).is_focused(window);
        let show_mentions = has_folder && self.mention.is_some() && !self.paths.is_empty();
        let paths = if show_mentions {
            self.paths.clone()
        } else {
            Vec::new()
        };
        let commands = self.filtered_commands();
        let show_commands = !commands.is_empty();
        let suggest_count = if show_commands {
            commands.len()
        } else if show_mentions {
            paths.len()
        } else {
            0
        };
        let suggest_index = if suggest_count == 0 {
            0
        } else {
            self.suggest_index.min(suggest_count - 1)
        };
        let motion_key = if show_commands {
            format!("c:{suggest_count}")
        } else if show_mentions {
            format!("m:{suggest_count}")
        } else {
            String::new()
        };
        let suggest_lift = self.suggestion_lift(suggest_count, &motion_key, window);
        let folder_path: Option<SharedString> =
            self.active_folder().map(|folder| folder.to_string().into());
        let folder_chip: Option<SharedString> = if let Some(folder) = folder_path.as_deref() {
            Some(folder_label(folder).into())
        } else if can_pick_folder {
            Some("folder".into())
        } else {
            None
        };

        let usage = self
            .thread
            .target
            .as_ref()
            .and_then(|target| self.usages.get(target).copied());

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
                    suggest_scroll: self.suggest_scroll.clone(),
                },
            ));
        }

        main.into_any_element()
    }
}

impl Desk {
    /// The extra gap that eases a list-height change.
    ///
    /// The popup is pinned above the composer. A shorter list would snap
    /// downward. This gap starts at that distance and settles to zero.
    fn suggestion_lift(&mut self, count: usize, key: &str, window: &Window) -> f32 {
        if count == 0 {
            self.suggest_rows = 0;
            self.suggest_motion.clear();
            return 0.0;
        }
        if key != self.suggest_motion {
            let old_h = suggestion_height(&self.suggest_scroll);
            let old_n = self.suggest_rows;
            self.suggest_shift = if old_n == 0 || old_h <= 1.0 {
                -12.0
            } else {
                let new_h = (old_h * count as f32 / old_n as f32).min(240.0);
                (old_h.min(240.0) - new_h).clamp(-160.0, 160.0)
            };
            self.suggest_rows = count;
            self.suggest_motion = key.to_string();
            self.suggest_at = std::time::Instant::now();
        }
        let t = ease_out_cubic(self.suggest_at.elapsed().as_secs_f32() / 0.16);
        if t < 1.0 {
            window.request_animation_frame();
        }
        self.suggest_shift * (1.0 - t)
    }
}

fn suggestion_height(scroll: &gpui::ScrollHandle) -> f32 {
    let mut total = 0.0;
    let mut index = 0;
    while let Some(bounds) = scroll.bounds_for_item(index) {
        total += f32::from(bounds.size.height);
        index += 1;
        if index > 64 {
            break;
        }
    }
    if index > 1 {
        total += (index - 1) as f32 * 2.0;
    }
    total
}

fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

impl Desk {
    /// Select the draft, or the focused reply, when the user presses Ctrl+A.
    fn select_chat_text(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mods = &event.keystroke.modifiers;
        if event.keystroke.key.as_str() != "a"
            || !mods.control
            || mods.shift
            || mods.alt
            || mods.platform
        {
            return;
        }
        if self.composer.read(cx).focus_handle(cx).is_focused(window) {
            self.composer
                .update(cx, |state, cx| state.select_all(window, cx));
            cx.stop_propagation();
            return;
        }
        for view in self.reply_views.values() {
            if view.read(cx).focus_handle().is_focused(window) {
                view.update(cx, |state, cx| state.select_all(cx));
                cx.stop_propagation();
                return;
            }
        }
    }
}

fn model_chip_label(opening: bool, model: &str) -> SharedString {
    if opening {
        "loading".into()
    } else if model.is_empty() {
        "model".into()
    } else {
        super::pane::selected_model_chip_label(model)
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
        assert_eq!(
            model_chip_label(false, "openrouter:deepseek/deepseek-v4.1-flash-1214"),
            "deepseek/deepseek-v4.1-flash-1214"
        );
    }
}
