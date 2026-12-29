use super::agent_label::ask_user_heading;
use super::code_image::{menu_lines, message_actions, step_list_container};
use super::link::handle_markdown_link_click;
use super::render_agent::{render_agent_board, render_sub_agent_dropdown, render_tool_card};
use super::tool::tool_text_block;
use super::types::SubAgentDropdown;
use super::*;

pub(super) fn render_ask_user_card(
    card: &ToolCard,
    view: &AskUserView,
    active: bool,
    cx: &App,
) -> AnyElement {
    let mut column = v_flex().w_full().min_w_0().max_w_full().gap_1().child(
        h_flex()
            .w_full()
            .min_w_0()
            .max_w_full()
            .py_0p5()
            .gap_1p5()
            .items_center()
            .text_sm()
            .text_color(cx.theme().foreground)
            .when(active, |row| {
                row.child(Spinner::new().xsmall().color(cx.theme().ring))
            })
            .child(div().flex_1().min_w_0().child(ask_user_heading(card, view))),
    );
    if !view.choices.is_empty() {
        let mut rows = v_flex().w_full().gap_1();
        for (index, choice) in view.choices.iter().enumerate() {
            let selected = view.choice_selected(choice);
            rows = rows.child(
                h_flex()
                    .id(SharedString::from(format!(
                        "ask-user-choice-{}-{index}",
                        card.id
                    )))
                    .w_full()
                    .min_w_0()
                    .px_2()
                    .py_1p5()
                    .gap_2()
                    .items_center()
                    .rounded(cx.theme().radius)
                    .border_1()
                    .border_color(if selected {
                        cx.theme().foreground
                    } else {
                        cx.theme().border
                    })
                    .bg(if selected {
                        cx.theme().secondary
                    } else {
                        cx.theme().background
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .text_color(if selected {
                                cx.theme().foreground
                            } else {
                                cx.theme().muted_foreground
                            })
                            .child(choice.label.clone()),
                    )
                    .when(selected, |row| {
                        row.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().foreground)
                                .child("Selected"),
                        )
                    }),
            );
        }
        column = column.child(rows);
    } else if let Some(answer) = &view.answer {
        column = column.child(
            div()
                .w_full()
                .min_w_0()
                .px_2()
                .py_1p5()
                .rounded(cx.theme().radius)
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().secondary)
                .text_sm()
                .text_color(cx.theme().foreground)
                .child(answer.clone()),
        );
    }
    if view.cancelled {
        column = column.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("Cancelled"),
        );
    }
    column.into_any_element()
}

pub(in super::super) fn render_transcript_row(
    row: &TranscriptRow,
    list_index: usize,
    desk: &Entity<Desk>,
    cx: &App,
) -> AnyElement {
    match row {
        TranscriptRow::User {
            index,
            text,
            can_retry,
        } => Message::new()
            .id(("msg-user", *index))
            .role(Role::ListItem)
            .alignment(MessageAlignment::End)
            .content(
                MessageContent::new()
                    .child(
                        Bubble::new()
                            .alignment(MessageAlignment::End)
                            .with_variant(BubbleVariant::Secondary)
                            .child(
                                TextView::html(("user-text", *index), plain_message_html(text))
                                    .selectable(true),
                            ),
                    )
                    .child(message_actions(
                        ("copy-user", *index),
                        ("retry-user", *index),
                        text,
                        *index,
                        *can_retry,
                        desk,
                    )),
            )
            .into_any_element(),
        TranscriptRow::Reply {
            index,
            text,
            state,
            show_actions,
            can_retry,
        } => {
            let desk_for_link = desk.clone();
            Message::new()
                .id(("msg-reply", *index))
                .role(Role::ListItem)
                .alignment(MessageAlignment::Start)
                .content(
                    MessageContent::new()
                        .child(
                            // A list measures at its text width. Cap the view at the
                            // column so the list wraps instead of painting past the window.
                            div()
                                .debug_selector(|| "reply-body".to_string())
                                .w_full()
                                .min_w_0()
                                .max_w_full()
                                .child(
                                    TextView::new(state)
                                        .selectable(true)
                                        .stream_fade(true)
                                        .link(|link, _| safe_text_view_link(link))
                                        .on_link_click(move |url, event, _, cx| {
                                            handle_markdown_link_click(
                                                &desk_for_link,
                                                url,
                                                event,
                                                cx,
                                            );
                                        }),
                                ),
                        )
                        .when(*show_actions, |content| {
                            content.child(message_actions(
                                ("copy-reply", *index),
                                ("retry-reply", *index),
                                text,
                                *index,
                                *can_retry,
                                desk,
                            ))
                        }),
                )
                .into_any_element()
        }
        TranscriptRow::Note { index, text } => Marker::new()
            .id(("msg-note", *index))
            .alignment(MarkerAlignment::Start)
            .content(MarkerContent::new().text(text.clone()))
            .into_any_element(),
        TranscriptRow::Memory { index, marker } => {
            let icon = match marker {
                MemoryMarker::Saved => IconName::Check,
                MemoryMarker::Injected => IconName::ArrowDown,
            };
            Marker::new()
                .id(("msg-memory", *index))
                .alignment(MarkerAlignment::Start)
                .icon(MarkerIcon::new().child(Icon::new(icon).xsmall()))
                .content(MarkerContent::new().text(memory_mark(*marker)))
                .into_any_element()
        }
        TranscriptRow::Thinking { index, text, open } => {
            render_thinking_row(*index, text, *open, desk, cx)
        }
        TranscriptRow::Tools {
            start,
            items,
            shown,
            open,
        } => render_tool_menu(*start, items, *shown, *open, desk, cx),
        TranscriptRow::Agents {
            start,
            agents,
            open_name,
        } => render_agent_board(*start, agents, open_name.as_deref(), desk, cx),
        TranscriptRow::Card { card, open, active } => {
            render_tool_card(card, *open, *active, desk, cx)
        }
        TranscriptRow::SubAgent {
            start,
            agent_id,
            name,
            status,
            cards,
            open,
            open_card,
            active,
            finished,
        } => render_sub_agent_dropdown(
            &SubAgentDropdown {
                start: *start,
                agent_id,
                name,
                status,
                cards,
                open: *open,
                open_card: open_card.as_deref(),
                active: *active,
                finished: *finished,
            },
            desk,
            cx,
        ),
        TranscriptRow::Error(error) => {
            Alert::error(("transcript-error", list_index), error.clone())
                .small()
                .into_any_element()
        }
        TranscriptRow::Waiting => Marker::new()
            .id("awaiting-model")
            .role(Role::Status)
            .alignment(MarkerAlignment::Start)
            .loading(true)
            .with_loading_style(MarkerLoadingStyle::Shimmer)
            .content(MarkerContent::new().text("Thinking..."))
            .into_any_element(),
    }
}

pub(super) fn render_thinking_row(
    index: usize,
    text: &str,
    open: bool,
    desk: &Entity<Desk>,
    cx: &App,
) -> AnyElement {
    let desk_handle = desk.clone();
    let chevron = if open {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    };
    let header_label: AnyElement = div()
        .text_sm()
        .italic()
        .text_color(cx.theme().muted_foreground)
        .child("Thought")
        .into_any_element();

    let trigger = h_flex()
        .id(("think-toggle", index))
        .gap_1p5()
        .items_center()
        .cursor_pointer()
        .text_color(cx.theme().muted_foreground)
        .hover(|row| row.text_color(cx.theme().foreground))
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            desk_handle.update(cx, |desk, cx| {
                desk.toggle_thinking(index);
                cx.notify();
            });
        })
        .child(Icon::new(chevron).xsmall())
        .child(header_label);

    let body = v_flex()
        .gap_1()
        .pl_3()
        .border_l_2()
        .border_color(cx.theme().border)
        .text_sm()
        .italic()
        .text_color(cx.theme().muted_foreground)
        .children(text.lines().map(|line| div().child(line.to_string())));

    Collapsible::new()
        .open(open)
        .motion_id(("think-col", index))
        .w_full()
        .min_w_0()
        .gap_1()
        .child(trigger)
        .content(body)
        .into_any_element()
}

pub(super) fn render_tool_menu(
    start: usize,
    items: &[String],
    shown: usize,
    open: bool,
    desk: &Entity<Desk>,
    cx: &App,
) -> AnyElement {
    let chevron = if open {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    };
    let lines = menu_lines(items);
    if lines.len() <= 1 {
        let label = lines.first().cloned().unwrap_or_else(|| "Tool".to_string());
        return h_flex()
            .w_full()
            .min_w_0()
            .max_w_full()
            .py_0p5()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(div().flex_1().min_w_0().truncate().child(label))
            .into_any_element();
    }
    let summary: SharedString = lines
        .get(shown)
        .or_else(|| lines.last())
        .cloned()
        .unwrap_or_default()
        .into();
    let desk_handle = desk.clone();

    let mut trigger = h_flex()
        .id(SharedString::from(format!("tool-head-{start}")))
        .w_full()
        .min_w_0()
        .max_w_full()
        .py_0p5()
        .gap_1p5()
        .items_center()
        .cursor_pointer()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .hover(|row| row.text_color(cx.theme().foreground))
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            desk_handle.update(cx, |desk, cx| {
                desk.toggle_tools(start);
                cx.notify();
            });
        })
        .child(Icon::new(chevron).xsmall())
        .child(div().flex_1().min_w_0().truncate().child(summary));
    trigger = trigger.child(Tag::secondary().xsmall().child(format!("{}", lines.len())));

    let body = step_list_container(
        SharedString::from(format!("tool-list-{start}")),
        lines.len(),
        v_flex()
            .w_full()
            .min_w_0()
            .max_w_full()
            .gap_1()
            .pl_4()
            .border_l_1()
            .border_color(cx.theme().border)
            .children(lines.iter().map(|item| tool_text_block(item, cx))),
    );

    Collapsible::new()
        .open(open)
        .motion_id(("tools-col", start))
        .w_full()
        .min_w_0()
        .max_w_full()
        .gap_1()
        .child(trigger)
        .content(body)
        .into_any_element()
}
