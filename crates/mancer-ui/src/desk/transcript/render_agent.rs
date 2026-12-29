use super::agent_label::is_sub_agent_fault;
use super::code_image::{live_feed_lines, step_list_container};
use super::desk::file_change_block;
use super::render::render_ask_user_card;
use super::research::live_research_card;
use super::tool::{live_tool_card, tool_card_label, tool_text_block};
use super::types::SubAgentDropdown;
use super::*;

pub(super) fn render_agent_board(
    start: usize,
    agents: &[AgentRow],
    open_name: Option<&str>,
    desk: &Entity<Desk>,
    cx: &App,
) -> AnyElement {
    let mut column = v_flex().w_full().min_w_0().max_w_full().gap_1();
    for (idx, agent) in agents.iter().enumerate() {
        let shown = open_name == Some(agent.name.as_str());
        let name = agent.name.clone();
        let toggle_name = name.clone();
        let summary: SharedString = clip_preview(&agent.summary).into();
        let desk_handle = desk.clone();
        let interactive = agent.tools.len() > 1;
        let chevron = if shown {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };

        let trigger = h_flex()
            .id(SharedString::from(format!("agent-{start}-{name}")))
            .w_full()
            .min_w_0()
            .max_w_full()
            .px_2()
            .py_1()
            .rounded(cx.theme().radius)
            .gap_2()
            .items_center()
            .when(interactive, |row| {
                row.cursor_pointer()
                    .hover(|row| row.bg(cx.theme().list_hover))
                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                        desk_handle.update(cx, |desk, cx| {
                            desk.toggle_agent(start, toggle_name.clone());
                            cx.notify();
                        });
                    })
                    .child(
                        Icon::new(chevron)
                            .xsmall()
                            .text_color(cx.theme().muted_foreground),
                    )
            })
            .child(
                div()
                    .flex_shrink_0()
                    .max_w(px(220.))
                    .min_w_0()
                    .text_sm()
                    .text_color(cx.theme().foreground)
                    .truncate()
                    .child(clip_preview(&name)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .truncate()
                    .child(summary),
            )
            .when(interactive, |row| {
                row.child(
                    Tag::secondary()
                        .xsmall()
                        .child(format!("{}", agent.tools.len())),
                )
            });
        if !interactive {
            column = column.child(trigger);
            continue;
        }

        let mut list = v_flex()
            .w_full()
            .min_w_0()
            .max_w_full()
            .gap_1()
            .pl_4()
            .border_l_1()
            .border_color(cx.theme().border);
        for text in &agent.tools {
            list = list.child(tool_text_block(text, cx));
        }
        let body = step_list_container(
            SharedString::from(format!("agent-tools-{start}-{name}")),
            agent.tools.len(),
            list,
        );

        column = column.child(
            Collapsible::new()
                .open(shown && !agent.tools.is_empty())
                .motion_id(("agent-col", start * 1024 + idx))
                .w_full()
                .min_w_0()
                .gap_1()
                .child(trigger)
                .content(body),
        );
    }
    column.into_any_element()
}

pub(super) fn render_sub_agent_dropdown(
    row: &SubAgentDropdown<'_>,
    desk: &Entity<Desk>,
    cx: &App,
) -> AnyElement {
    let SubAgentDropdown {
        start,
        agent_id,
        name,
        status,
        cards,
        open,
        open_card,
        active,
        finished,
    } = *row;
    let interactive = !cards.is_empty();
    let chevron = if open {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    };
    let display_name = humanize_agent_name(name);
    let summary: SharedString = status.to_string().into();
    let step_badge = if cards.len() == 1 {
        "1 step".to_string()
    } else {
        format!("{} steps", cards.len())
    };
    let toggle_id = agent_id.to_string();
    let desk_handle = desk.clone();
    let trigger = h_flex()
        .id(SharedString::from(format!("sub-agent-{start}-{agent_id}")))
        .w_full()
        .min_w_0()
        .max_w_full()
        .px_2()
        .py_1()
        .rounded(cx.theme().radius)
        .gap_2()
        .items_center()
        .when(interactive, |row| {
            row.cursor_pointer()
                .hover(|row| row.bg(cx.theme().list_hover))
                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    desk_handle.update(cx, |desk, cx| {
                        desk.toggle_agent(start, toggle_id.clone());
                        cx.notify();
                    });
                })
                .child(
                    Icon::new(chevron)
                        .xsmall()
                        .text_color(cx.theme().muted_foreground),
                )
        })
        .when(active, |row| {
            row.child(Spinner::new().xsmall().color(cx.theme().ring))
        })
        .when(finished && !is_sub_agent_fault(status), |row| {
            row.child(
                Icon::new(IconName::Check)
                    .xsmall()
                    .text_color(cx.theme().muted_foreground),
            )
        })
        .child(
            div()
                .flex_shrink_0()
                .max_w(px(220.))
                .min_w_0()
                .text_sm()
                .text_color(cx.theme().foreground)
                .truncate()
                .child(clip_preview(&display_name)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .truncate()
                .child(summary),
        )
        .when(interactive, |row| {
            row.child(Tag::secondary().xsmall().child(step_badge))
        });
    if !interactive {
        return trigger.into_any_element();
    }
    let body = step_list_container(
        SharedString::from(format!("sub-agent-tools-{start}-{agent_id}")),
        cards.len(),
        v_flex()
            .w_full()
            .min_w_0()
            .max_w_full()
            .gap_1()
            .pl_4()
            .border_l_1()
            .border_color(cx.theme().border)
            .children(cards.iter().map(|card| {
                let card_open = open_card == Some(card.id.as_str());
                let card_active = active && card.output.is_empty();
                render_tool_card(card, card_open, card_active, desk, cx)
            })),
    );
    Collapsible::new()
        .open(open)
        .motion_id(SharedString::from(format!(
            "sub-agent-col-{start}-{agent_id}"
        )))
        .w_full()
        .min_w_0()
        .max_w_full()
        .gap_1()
        .child(trigger)
        .content(body)
        .into_any_element()
}

pub(super) fn render_tool_card(
    card: &ToolCard,
    open: bool,
    active: bool,
    desk: &Entity<Desk>,
    cx: &App,
) -> AnyElement {
    if let Some(view) = ask_user_view(card) {
        return render_ask_user_card(card, &view, active, cx);
    }
    let id = card.id.clone();
    let toggle_id = id.clone();
    let label = tool_card_label(card, open);
    let desk_handle = desk.clone();
    let input = visible_tool_line(&card.input);
    let output = visible_tool_line(&card.output);
    if active {
        if card.title == "research" {
            let lines = tool_body_lines(&card.input);
            if !lines.is_empty() {
                return live_research_card(card, &lines, desk, cx);
            }
        } else {
            let lines = live_feed_lines(&card.input);
            if !lines.is_empty() {
                return live_tool_card(card, &lines, cx);
            }
        }
    }
    if input.is_empty() && output.is_empty() {
        let mut column = v_flex().w_full().min_w_0().max_w_full().child(
            h_flex()
                .w_full()
                .min_w_0()
                .max_w_full()
                .py_0p5()
                .gap_1p5()
                .items_center()
                .text_sm()
                .text_color(if active {
                    cx.theme().foreground
                } else {
                    cx.theme().muted_foreground
                })
                .when(active, |row| {
                    row.child(Spinner::new().xsmall().color(cx.theme().ring))
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(card.title.clone()),
                ),
        );
        for (index, change) in card.changes.iter().enumerate() {
            column = column.child(file_change_block(&card.id, index, change, desk, cx));
        }
        return column.into_any_element();
    }
    let chevron = if open {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    };

    let trigger = h_flex()
        .id(SharedString::from(format!("tool-card-{id}")))
        .w_full()
        .min_w_0()
        .py_0p5()
        .gap_1p5()
        .items_center()
        .cursor_pointer()
        .text_sm()
        .text_color(if open || active {
            cx.theme().foreground
        } else {
            cx.theme().muted_foreground
        })
        .hover(|row| row.text_color(cx.theme().foreground))
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            desk_handle.update(cx, |desk, cx| {
                desk.toggle_card(toggle_id.clone());
                cx.notify();
            });
        })
        .child(Icon::new(chevron).xsmall())
        .when(active, |row| {
            row.child(Spinner::new().xsmall().color(cx.theme().ring))
        })
        .child(div().flex_1().min_w_0().truncate().child(label));

    let mut body = v_flex().w_full().min_w_0().max_w_full().gap_2();
    let input_body = tool_body_text(&card.input);
    if !input_body.is_empty() {
        let input_label = if card.title == "research" {
            "Activity"
        } else {
            "Input"
        };
        body = body.child(tool_section(
            &card.id,
            "input",
            input_label,
            &input_body,
            card.title == "research",
            desk,
            cx,
        ));
    }
    if !output.is_empty() {
        body = body.child(tool_section(
            &card.id, "output", "Output", &output, false, desk, cx,
        ));
    }

    let mut shell = Collapsible::new()
        .open(open)
        .motion_id(SharedString::from(format!("tool-card-col-{id}")))
        .w_full()
        .min_w_0()
        .max_w_full()
        .gap_2()
        .child(trigger);
    for (index, change) in card.changes.iter().enumerate() {
        shell = shell.child(file_change_block(&card.id, index, change, desk, cx));
    }
    let mut shell = shell.content(body);
    if open {
        shell = shell
            .p_2()
            .rounded(cx.theme().radius_lg)
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background);
    }
    shell.into_any_element()
}
