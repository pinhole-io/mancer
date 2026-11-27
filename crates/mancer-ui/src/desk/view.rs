//! The desk surface.

use gpui::{Context, DragMoveEvent, Entity, SharedString, Window, div, prelude::*, px};
use mancer_protocol::{PermissionRequest, ThreadRow, TurnSource};

use crate::style;
use crate::workspace::{TerminalView, file_tree};

use super::bots::{
    approval_is_focused, background_attention_banners, bot_header_bar, focused_approval_cards,
};
use super::pane::{
    PanelState, agent_start, center_row, folder_label, input_panel, menu_hits, rail_width_at,
    shown_levels, thread_column, thread_head,
};
use super::rail::{
    JobView, RailList, RailSide, ReviewView, ServiceView, rail, resize_handle, target_short_label,
};
use super::schedule::{job_modal, runs_modal};
use super::settings::{self, Pane};
use super::transcript::{
    Block, agent_board, agent_rows, awaiting_model, draw_entry, has_conversation, thinking_label,
    tool_card, tool_menu, transcript_blocks,
};
use super::*;

impl Render for Desk {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let waiting = self.thinking();
        let blocks = transcript_blocks(&self.lines);
        let show_wait = waiting && awaiting_model(&self.lines);
        let mut rows = blocks.len();
        if show_wait {
            rows += 1;
        }
        if waiting && rows > 0 {
            self.scroll.scroll_to_item(rows - 1);
        }

        let needle = self.filter.to_lowercase();
        let listed: Vec<ThreadRow> = self
            .thread
            .threads
            .iter()
            .filter(|row| {
                needle.is_empty()
                    || row.title.to_lowercase().contains(&needle)
                    || target_short_label(&row.target)
                        .to_lowercase()
                        .contains(&needle)
            })
            .cloned()
            .collect();

        let has_folder = self.active_folder().is_some();
        let can_pick_folder = self.can_pick_folder();
        let active_bot = self.active_bot_id();
        let chief_selected = self.is_viewing_chief();
        let chief_working = self.chief_running_phase();

        let model_label: SharedString = if self.model.is_empty() {
            "model".into()
        } else {
            self.model.clone().into()
        };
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
        let menu_choices = (self.menu == Menu::Agents).then(|| self.filtered_new_chat_choices());

        let mut main = style::pane()
            .relative()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .flex()
            .flex_col()
            .child(thread_head(
                cx,
                title,
                self.pane,
                menu_choices,
                has_folder,
                self.code_open && has_folder,
                self.terminal_open && has_folder,
            ));

        if self.pane == Pane::Settings {
            let role_focused = self.role_prompt_focused(window, cx);
            main = main.child(settings::view(
                cx,
                settings::SettingsState {
                    drafts: &self.drafts,
                    from_cli: self.settings_from_cli,
                    error: &self.settings_error,
                    bots: &self.bots,
                    bot_builder: &self.bot_builder,
                    role_focused,
                    section: self.section,
                    menu_search: self.menu_search.clone(),
                    menu_query: &self.menu_query,
                },
            ));
        } else {
            if let Some(bot_id) = &active_bot {
                let bot_summary = self.bots.iter().find(|bot| &bot.config.id == bot_id);
                let running_turn = self.runs.keys().any(
                    |target| matches!(target, TurnSource::Bot { bot_id: id, .. } if id == bot_id),
                );
                main = main.child(bot_header_bar(
                    cx,
                    bot_id,
                    bot_summary,
                    &self.takeovers,
                    &self.live_views,
                    running_turn,
                    self.phase,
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
                let fallback_name = self
                    .thread
                    .target
                    .as_ref()
                    .map(target_short_label)
                    .unwrap_or_else(|| "harn".to_string());
                let mut column = thread_column()
                    .id("transcript")
                    .h_full()
                    .min_h(px(0.))
                    .overflow_hidden()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .pt_3()
                    .pb_3()
                    .flex()
                    .flex_col()
                    .gap_4();
                for block in blocks {
                    column = match block {
                        Block::Line(index) => match self.lines.get(index) {
                            Some(entry) => column.child(draw_entry(entry)),
                            None => column,
                        },
                        Block::Tools { start, items } => {
                            let agents = agent_rows(&items, &fallback_name);
                            if agents.len() > 1 {
                                let open = self.agent_open.clone();
                                column.child(agent_board(cx, start, &agents, open.as_ref()))
                            } else {
                                let shown = self.tools.label_at(start, items.len());
                                let open = self.tool_open == Some(start);
                                column.child(tool_menu(cx, start, &items, shown, open))
                            }
                        }
                        Block::Card(index) => match self.lines.get(index) {
                            Some(Entry::Tool(card)) => {
                                let open = self.open_tool.as_deref() == Some(card.id.as_str());
                                column.child(tool_card(cx, card, open))
                            }
                            _ => column,
                        },
                    };
                }
                if !self.start_error.is_empty() {
                    column = column.child(style::alarm(self.start_error.clone()));
                }
                if show_wait {
                    column = column.child(
                        div()
                            .text_sm()
                            .italic()
                            .text_color(style::muted())
                            .child(thinking_label(self.phase)),
                    );
                }
                main = main.child(
                    div()
                        .flex_1()
                        .min_h(px(0.))
                        .min_w(px(0.))
                        .w_full()
                        .flex()
                        .justify_center()
                        .child(column),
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

            if has_folder && self.mention.is_some() && !self.paths.is_empty() {
                let paths = self.paths.clone();
                main =
                    main.child(center_row(
                        thread_column().pb_1().child(
                            style::popover().flex().flex_col().p_1().children(
                                paths.into_iter().map(|path| {
                                    let label: SharedString = path.clone().into();
                                    let row_id: SharedString = format!("path-{path}").into();
                                    style::menu_row(
                                        row_id,
                                        label,
                                        cx.listener(move |desk, _, _, cx| {
                                            desk.pick_path(path.clone(), cx);
                                        }),
                                    )
                                }),
                            ),
                        ),
                    ));
            }

            let running = self.is_current_running();
            let ready = !self.is_current_busy() && !self.composer.read(cx).text().trim().is_empty();
            let focused = self.composer.read(cx).is_focused(window);
            let names = match self.menu {
                Menu::Models => menu_hits(&self.models, &self.menu_query),
                Menu::Thinking => menu_hits(&shown_levels(&self.levels), &self.menu_query),
                Menu::Agents | Menu::Closed => Vec::new(),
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
                    self.menu_search.clone(),
                    PanelState {
                        model: model_label,
                        thinking: thinking_level,
                        folder: folder_chip,
                        can_pick_folder,
                        has_folder,
                        menu: self.menu,
                        names,
                        ready,
                        running,
                        focused,
                    },
                ));
            }
            if has_folder && self.terminal_open && !self.code_open {
                main = main
                    .child(terminal_handle())
                    .child(terminal_slot(self.terminal.clone(), self.terminal_height));
            }
        }

        let chat_active_target = (self.pane == Pane::Chat)
            .then_some(self.thread.target.as_ref())
            .flatten();
        let chat_active_bot = (self.pane == Pane::Chat)
            .then_some(active_bot.as_ref())
            .flatten();

        let body = div()
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_row()
            .child(rail(
                cx,
                RailList {
                    rows: &listed,
                    active_target: chat_active_target,
                    active_bot: chat_active_bot,
                    chief_selected,
                    chief_working,
                    bots: &self.bots,
                    runs: &self.runs,
                    approvals: &self.approvals,
                    takeovers: &self.takeovers,
                    phase: self.phase,
                },
                self.search.clone(),
                self.rail_width,
                RailSide {
                    services: ServiceView {
                        rows: &self.service.services,
                        open: self.service.service_id.as_deref(),
                        logs: &self.service.service_logs,
                        trace: self.trace_open,
                    },
                    reviews: ReviewView {
                        rows: &self.review.reviews,
                        open: self.review.review_id.as_deref(),
                        diff: &self.review.review_diff,
                        error: &self.review.review_error,
                    },
                    jobs: JobView {
                        rows: &self.schedule.jobs,
                    },
                },
            ))
            .child(resize_handle())
            .child(main);

        let show_code = has_folder && self.code_open && self.pane != Pane::Settings;
        let body = if show_code {
            body.child(column_handle()).child(code_column(cx, self))
        } else {
            body
        };

        let mut root = div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(style::window())
            .text_sm()
            .text_color(style::text())
            .on_drag_move(cx.listener(|desk, event: &DragMoveEvent<RailDrag>, _, cx| {
                desk.rail_width = rail_width_at(f32::from(event.event.position.x));
                cx.notify();
            }))
            .on_drag_move(
                cx.listener(|desk, event: &DragMoveEvent<WorkspaceDrag>, window, cx| {
                    let width = f32::from(window.viewport_size().width);
                    let x = f32::from(event.event.position.x);
                    desk.workspace_width = (width - x).clamp(320., 1100.);
                    cx.notify();
                }),
            )
            .on_drag_move(
                cx.listener(|desk, event: &DragMoveEvent<TreeDrag>, window, cx| {
                    let width = f32::from(window.viewport_size().width);
                    let x = f32::from(event.event.position.x);
                    let start = width - desk.workspace_width;
                    desk.tree_width = (x - start).clamp(140., 480.);
                    cx.notify();
                }),
            )
            .on_drag_move(
                cx.listener(|desk, event: &DragMoveEvent<TerminalDrag>, window, cx| {
                    let height = f32::from(window.viewport_size().height);
                    let y = f32::from(event.event.position.y);
                    desk.terminal_height = (height - y).clamp(100., 640.);
                    cx.notify();
                }),
            )
            .on_action(cx.listener(Desk::toggle_code))
            .on_action(cx.listener(Desk::toggle_terminal))
            .child(body);

        if let Some(form) = self.schedule.job_form.as_ref() {
            root = root.child(job_modal(
                cx,
                form,
                &self.schedule.job_fields,
                &self.roster,
                &self.bots,
            ));
        }
        if self.schedule.runs_open {
            root = root.child(runs_modal(cx, &self.schedule.runs));
        }
        root
    }
}

fn split_col(id: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .w(style::gutter())
        .h_full()
        .flex_shrink_0()
        .cursor_col_resize()
        .bg(style::border())
        .hover(|bar| bar.bg(style::focus_border()))
}

fn split_row(id: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .h(style::gutter())
        .w_full()
        .flex_shrink_0()
        .cursor_row_resize()
        .bg(style::border())
        .hover(|bar| bar.bg(style::focus_border()))
}

fn column_handle() -> impl IntoElement {
    split_col("workspace-resize").on_drag(WorkspaceDrag, |_: &WorkspaceDrag, _, _, cx| {
        cx.new(|_| DragGhost)
    })
}

fn terminal_handle() -> impl IntoElement {
    split_row("terminal-resize").on_drag(TerminalDrag, |_: &TerminalDrag, _, _, cx| {
        cx.new(|_| DragGhost)
    })
}

fn terminal_slot(terminal: Entity<TerminalView>, height: f32) -> gpui::Div {
    div().h(px(height)).min_h(px(80.)).w_full().child(terminal)
}

fn code_column(cx: &mut Context<Desk>, desk: &Desk) -> gpui::Div {
    let file_open = desk.editor.read(cx).has_file();
    let tree_width = if file_open {
        desk.tree_width
    } else {
        desk.workspace_width
    };
    let mut top = div()
        .flex_1()
        .min_h(px(0.))
        .flex()
        .flex_row()
        .child(file_tree(cx, &desk.tree, tree_width));
    if file_open {
        top = top
            .child(
                split_col("tree-resize")
                    .on_drag(TreeDrag, |_: &TreeDrag, _, _, cx| cx.new(|_| DragGhost)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .h_full()
                    .child(desk.editor.clone()),
            );
    }
    let mut column = div()
        .w(px(desk.workspace_width))
        .h_full()
        .min_h(px(0.))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .child(top);
    if desk.terminal_open {
        column = column
            .child(terminal_handle())
            .child(terminal_slot(desk.terminal.clone(), desk.terminal_height));
    }
    column
}
