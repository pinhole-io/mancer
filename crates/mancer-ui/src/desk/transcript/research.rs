use super::agent_label::{feed_label, feed_markdown};
use super::phase::{LIVE_DOMAIN_CAP, LIVE_QUERY_CAP, LIVE_READ_CAP};
use super::types::ResearchSummary;
use super::*;

pub(super) fn live_research_card(
    card: &ToolCard,
    lines: &[String],
    desk: &Entity<Desk>,
    cx: &App,
) -> AnyElement {
    let summary = ResearchSummary::from_lines(lines);
    let title = match summary.phase {
        Some(phase) => format!("Research · {phase}"),
        None => "Research".to_string(),
    };
    let counts = summary.counts_label();

    let mut header = h_flex()
        .w_full()
        .min_w_0()
        .items_center()
        .gap_2()
        .child(Spinner::new().xsmall().color(cx.theme().ring))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_sm()
                .text_color(cx.theme().foreground)
                .child(title),
        );
    if !counts.is_empty() {
        header = header.child(
            div()
                .flex_shrink_0()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(counts),
        );
    }

    let mut shell = v_flex()
        .w_full()
        .min_w_0()
        .max_w_full()
        .p_3()
        .gap_2()
        .rounded(cx.theme().radius_lg)
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().background)
        .child(header);

    if let Some((_, note)) = &summary.latest_note {
        shell = shell.child(
            div()
                .id(SharedString::from(format!("research-note-{}", card.id)))
                .w_full()
                .min_w_0()
                .max_h(px(160.))
                .overflow_scroll()
                .child(feed_markdown(&card.id, 0, 0, note, desk, cx)),
        );
    }

    if !summary.queries.is_empty() {
        shell = shell.child(research_queries_group(
            &summary.queries,
            Some(LIVE_QUERY_CAP),
            cx,
        ));
    }

    if !summary.reads.is_empty() {
        shell = shell.child(research_pill_group(
            "Reading",
            &summary.reads,
            Some(LIVE_READ_CAP),
            cx,
        ));
    }

    if !summary.domains.is_empty() {
        shell = shell.child(research_pill_group(
            "Sources",
            &summary.domains,
            Some(LIVE_DOMAIN_CAP),
            cx,
        ));
    } else if summary.empty_searches > 0 && !summary.queries.is_empty() {
        shell = shell.child(feed_label("No sources yet", cx));
    }

    shell.into_any_element()
}

pub(super) fn research_activity_view(
    feed_id: &str,
    lines: &[String],
    desk: &Entity<Desk>,
    cx: &App,
) -> AnyElement {
    let summary = ResearchSummary::from_lines(lines);
    let mut block = v_flex().w_full().min_w_0().max_w_full().gap_2();

    if !summary.queries.is_empty() {
        block = block.child(research_queries_group(&summary.queries, None, cx));
    }

    if !summary.reads.is_empty() {
        block = block.child(research_pill_group("Reading", &summary.reads, None, cx));
    }

    if !summary.sources.is_empty() {
        let mut list = v_flex().w_full().min_w_0().gap_1().child(feed_label(
            &format!("Sources ({})", summary.sources.len()),
            cx,
        ));
        for source in &summary.sources {
            list = list.child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(cx.theme().foreground)
                            .child(source.title.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(source.host.clone()),
                    ),
            );
        }
        block = block.child(list);
    }

    for (index, (label, note)) in summary.notes.iter().enumerate() {
        block = block.child(
            v_flex()
                .w_full()
                .min_w_0()
                .gap_1()
                .child(feed_label(label, cx))
                .child(feed_markdown(feed_id, index, 0, note, desk, cx)),
        );
    }

    block.into_any_element()
}

pub(super) fn research_queries_group(
    queries: &[String],
    limit: Option<usize>,
    cx: &App,
) -> AnyElement {
    let total = queries.len();
    let skip = limit.map_or(0, |cap| total.saturating_sub(cap));
    let mut group = v_flex()
        .w_full()
        .min_w_0()
        .gap_1()
        .child(feed_label("Searches", cx));

    for query in queries.iter().skip(skip) {
        group = group.child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap_1p5()
                .px_2()
                .py_1()
                .rounded(cx.theme().radius)
                .bg(cx.theme().secondary)
                .child(
                    Icon::new(IconName::Search)
                        .xsmall()
                        .text_color(cx.theme().muted_foreground),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(cx.theme().foreground)
                        .child(query.clone()),
                ),
        );
    }

    if skip > 0 {
        group = group.child(feed_label(&format!("+{skip} earlier"), cx));
    }

    group.into_any_element()
}

pub(super) fn research_pill_group(
    label: &str,
    items: &[String],
    limit: Option<usize>,
    cx: &App,
) -> AnyElement {
    let cap = limit.unwrap_or(items.len());
    let mut pills = h_flex().w_full().min_w_0().flex_wrap().gap_1p5();
    for item in items.iter().take(cap) {
        pills = pills.child(Tag::secondary().xsmall().child(item.clone()));
    }
    let extra = items.len().saturating_sub(cap);
    if extra > 0 {
        pills = pills.child(Tag::secondary().xsmall().child(format!("+{extra} more")));
    }
    v_flex()
        .w_full()
        .min_w_0()
        .gap_1()
        .child(feed_label(label, cx))
        .child(pills)
        .into_any_element()
}
