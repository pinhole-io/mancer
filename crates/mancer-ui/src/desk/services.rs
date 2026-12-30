//! Service list and fault text.

use crate::control::button;
use gpui::{AnyElement, App, Context, MouseButton, SharedString, div, prelude::*, px};
use gpui_kit::component::badge::Badge;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::clipboard::Clipboard;
use gpui_kit::component::collapsible::Collapsible;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, h_flex, v_flex};

use super::rail::ServiceView;
use super::*;

mod detail;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StatusKind {
    Running,
    Starting,
    Stopped,
    Unhealthy,
    BackingOff,
    Failed,
    Unknown,
}

pub(super) fn status_kind(state: &str) -> StatusKind {
    match state {
        "running" => StatusKind::Running,
        "starting" => StatusKind::Starting,
        "stopped" => StatusKind::Stopped,
        "unhealthy" => StatusKind::Unhealthy,
        "backing_off" => StatusKind::BackingOff,
        "failed" => StatusKind::Failed,
        _ => StatusKind::Unknown,
    }
}

pub(super) fn status_mark(state: &str, cx: &App) -> AnyElement {
    let inner: AnyElement = match status_kind(state) {
        StatusKind::Running => Badge::new()
            .dot()
            .color(cx.theme().green)
            .into_any_element(),
        StatusKind::Starting => Spinner::new()
            .xsmall()
            .color(cx.theme().ring)
            .into_any_element(),
        StatusKind::Stopped => Icon::new(IconName::Square)
            .xsmall()
            .text_color(cx.theme().muted_foreground)
            .into_any_element(),
        StatusKind::Unhealthy => Icon::new(IconName::TriangleAlert)
            .xsmall()
            .text_color(cx.theme().warning)
            .into_any_element(),
        StatusKind::BackingOff => Icon::new(IconName::RotateCw)
            .xsmall()
            .text_color(cx.theme().warning)
            .into_any_element(),
        StatusKind::Failed => Icon::new(IconName::CircleX)
            .xsmall()
            .text_color(cx.theme().danger_foreground)
            .into_any_element(),
        StatusKind::Unknown => Icon::new(IconName::Info)
            .xsmall()
            .text_color(cx.theme().muted_foreground)
            .into_any_element(),
    };
    div()
        .w(px(14.))
        .h(px(14.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .child(inner)
        .into_any_element()
}

pub(super) fn service_pane_body(
    cx: &mut Context<Desk>,
    services: ServiceView<'_>,
) -> impl IntoElement {
    let ServiceView {
        rows,
        open,
        logs,
        trace,
    } = services;
    let mut pane = v_flex()
        .id("services")
        .overflow_hidden()
        .bg(cx.theme().background)
        .size_full()
        .min_h(px(0.))
        .overflow_y_scroll()
        .p_2()
        .gap_2();
    if rows.is_empty() {
        return pane.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("No services."),
        );
    }
    for service in rows {
        let id = service.id.clone();
        let name: SharedString = service.name.clone().into();
        let row_id: SharedString = format!("svc-{id}").into();
        let is_open = open == Some(service.id.as_str());
        let mut item = v_flex().w_full().gap_1().child(
            h_flex()
                .id(row_id)
                .rounded(cx.theme().radius)
                .px_2()
                .py_1()
                .cursor_pointer()
                .when(is_open, |row| row.bg(cx.theme().list_active))
                .hover(|row| row.bg(cx.theme().list_hover))
                .items_center()
                .gap_2()
                .min_w(px(0.))
                .text_xs()
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .text_color(cx.theme().foreground)
                        .truncate()
                        .child(name),
                )
                .child(status_mark(&service.state, cx))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |desk, _, _, cx| {
                        desk.show_service(id.clone());
                        cx.notify();
                    }),
                ),
        );
        if is_open {
            let stop_id = service.id.clone();
            let restart_id = service.id.clone();
            item = item.child(detail::service_detail(cx, service));
            item = item.child(fault_row(cx, &service.id, logs, trace));
            item = item.child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        button(SharedString::from(format!("stop-{}", service.id)))
                            .label("Stop")
                            .xsmall()
                            .ghost()
                            .on_click(cx.listener(move |desk, _, _, cx| {
                                desk.stop_service(stop_id.clone());
                                cx.notify();
                            })),
                    )
                    .child(
                        button(SharedString::from(format!("restart-{}", service.id)))
                            .label("Restart")
                            .xsmall()
                            .ghost()
                            .on_click(cx.listener(move |desk, _, _, cx| {
                                desk.restart_service(restart_id.clone());
                                cx.notify();
                            })),
                    )
                    .when(!logs.is_empty(), |row| {
                        row.child(
                            Clipboard::new(SharedString::from(format!("copy-svc-{}", service.id)))
                                .xsmall()
                                .value(logs.to_string()),
                        )
                    }),
            );
        }
        pane = pane.child(item);
    }
    pane
}

pub(super) struct Fault {
    pub(super) summary: String,
    pub(super) body: String,
    pub(super) exception: bool,
}

pub(super) fn fault_from(log: &str) -> Fault {
    let lines: Vec<&str> = log.lines().filter(|line| !line.trim().is_empty()).collect();
    if lines.is_empty() {
        return Fault {
            summary: "No log lines.".to_string(),
            body: String::new(),
            exception: false,
        };
    }
    let Some(index) = lines.iter().rposition(|line| is_exception_line(line)) else {
        return Fault {
            summary: lines
                .last()
                .map(|line| line.trim().to_string())
                .unwrap_or_default(),
            body: if lines.len() > 1 {
                lines.join("\n")
            } else {
                String::new()
            },
            exception: false,
        };
    };
    let start = trace_start(&lines, index);
    Fault {
        summary: lines[index].trim().to_string(),
        body: lines[start..=index].join("\n"),
        exception: true,
    }
}

pub(super) fn is_exception_line(line: &str) -> bool {
    if line.starts_with(' ') || line.starts_with('\t') {
        return false;
    }
    let Some((name, message)) = line.split_once(':') else {
        return false;
    };
    if !message.is_empty() && !message.starts_with(' ') {
        return false;
    }
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '.')
}

pub(super) fn trace_start(lines: &[&str], exception: usize) -> usize {
    let mut start = exception;
    for index in (0..exception).rev() {
        let line = lines[index].trim_start();
        if line.starts_with("exit ") {
            return index + 1;
        }
        start = index;
        if line.starts_with("Traceback") {
            return index;
        }
    }
    start
}

pub(super) fn fault_row(cx: &mut Context<Desk>, id: &str, logs: &str, open: bool) -> AnyElement {
    let fault = fault_from(logs);
    let stack: Vec<&str> = fault
        .body
        .lines()
        .filter(|line| line.trim() != fault.summary)
        .collect();
    let mut column = v_flex().w_full().min_w(px(0.)).gap_1().child(
        div()
            .text_xs()
            .text_color(if fault.exception {
                cx.theme().danger_foreground
            } else {
                cx.theme().muted_foreground
            })
            .child(fault.summary.clone()),
    );
    if !stack.is_empty() {
        let chevron = if open {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };
        let trigger = h_flex()
            .id(SharedString::from(format!("fault-{id}")))
            .py_0p5()
            .items_center()
            .gap_1p5()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .cursor_pointer()
            .hover(|row| {
                row.bg(cx.theme().list_hover)
                    .text_color(cx.theme().foreground)
            })
            .child(Icon::new(chevron).xsmall())
            .child("Trace")
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|desk, _, _, cx| {
                    desk.toggle_trace();
                    cx.notify();
                }),
            );

        let mut list = v_flex()
            .id(SharedString::from(format!("trace-{id}")))
            .max_h(px(140.))
            .overflow_y_scroll()
            .text_xs()
            .text_color(cx.theme().muted_foreground);
        for line in stack {
            list = list.child(div().child(line.to_string()));
        }

        column = column.child(
            Collapsible::new()
                .open(open)
                .motion_id(SharedString::from(format!("trace-col-{id}")))
                .w_full()
                .min_w(px(0.))
                .gap_1()
                .child(trigger)
                .content(list),
        );
    }
    column.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{StatusKind, fault_from, status_kind};

    #[test]
    fn a_service_log_keeps_the_exception_and_the_trace() -> Result<(), String> {
        let log = "\
ready
Traceback (most recent call last):
  File \"server.py\", line 4, in serve
    self.socket.bind(self.server_address)
    ~~~~~~~~~~~~~~~~^^^^^^^^^^^^^^^^^^^^^^^
OSError: [Errno 98] Address already in use
exit 1
Traceback (most recent call last):
  File \"server.py\", line 4, in serve
";
        let fault = fault_from(log);
        if !fault.exception || fault.summary != "OSError: [Errno 98] Address already in use" {
            return Err(fault.summary);
        }
        if fault.body.matches("Traceback").count() != 1 || !fault.body.contains("self.socket.bind")
        {
            return Err(fault.body);
        }
        if fault.body.contains("exit 1") {
            return Err(fault.body);
        }
        let plain = fault_from("listening\nexit 0\n");
        if plain.exception || plain.summary != "exit 0" || !plain.body.contains("listening") {
            return Err(plain.summary);
        }
        Ok(())
    }

    #[test]
    fn each_service_state_has_its_own_icon() -> Result<(), String> {
        let rows = [
            ("running", StatusKind::Running),
            ("starting", StatusKind::Starting),
            ("stopped", StatusKind::Stopped),
            ("unhealthy", StatusKind::Unhealthy),
            ("backing_off", StatusKind::BackingOff),
            ("failed", StatusKind::Failed),
        ];
        for (state, kind) in rows {
            if status_kind(state) != kind {
                return Err(state.to_string());
            }
        }
        if status_kind("other") != StatusKind::Unknown {
            return Err("an unknown state used a known icon".to_string());
        }
        Ok(())
    }
}
