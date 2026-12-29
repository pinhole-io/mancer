use super::context_meter::{ContextLevel, ContextMeterDisplay};
use super::model::{CONTEXT_BAR_WIDTH, CONTEXT_DANGER_PERCENT, CONTEXT_WARNING_PERCENT};
use super::*;

pub(super) fn context_meter_display(usage: ContextUsage) -> Option<ContextMeterDisplay> {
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

pub(super) fn render_context_meter(meter: ContextMeterDisplay, cx: &App) -> impl IntoElement {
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
pub(super) fn cache_hit_line(usage: ContextUsage) -> Option<String> {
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

pub(super) fn format_tokens_compact(tokens: u64) -> String {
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

pub(super) fn format_tokens_exact(tokens: u64) -> String {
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

pub(super) fn folder_row(cx: &mut Context<Desk>, folder: Option<&str>) -> Div {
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

pub(super) fn choice_row(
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
