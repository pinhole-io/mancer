//! Address and restart policy of an open service.

use gpui::{AnyElement, Context, MouseButton, SharedString, div, prelude::*, px};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use mancer_protocol::{ServiceRestart, ServiceStatus};

use crate::control::{button, menu_rows, string_rows};

use super::{Desk, DeskEvent};

const POLICIES: [(ServiceRestart, &str); 3] = [
    (ServiceRestart::Never, "Never"),
    (ServiceRestart::OnFailure, "On failure"),
    (ServiceRestart::Always, "Always"),
];

/// Loopback URL of a service. Port 0 means the port is not known yet.
pub(super) fn service_url(port: u16) -> Option<String> {
    (port != 0).then(|| format!("http://127.0.0.1:{port}/"))
}

fn policy_label(policy: ServiceRestart) -> &'static str {
    POLICIES
        .iter()
        .find(|(value, _)| *value == policy)
        .map_or(policy.as_str(), |(_, label)| label)
}

pub(super) fn service_detail(cx: &mut Context<Desk>, service: &ServiceStatus) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let mut column = v_flex().w_full().min_w(px(0.)).gap_1().text_xs();
    if let Some(url) = service_url(service.port) {
        let target = url.clone();
        column = column
            .child(
                div()
                    .id(SharedString::from(format!("svc-url-{}", service.id)))
                    .min_w(px(0.))
                    .truncate()
                    .cursor_pointer()
                    .underline()
                    .text_color(cx.theme().link)
                    .hover(|link| link.text_color(cx.theme().foreground))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |_, _, _, cx| {
                            cx.emit(DeskEvent::OpenPreview(target.clone()));
                        }),
                    )
                    .child(url),
            )
            .child(
                div()
                    .text_color(muted)
                    .child(format!("Port {}", service.port)),
            );
    }
    let desk = cx.entity();
    let id = service.id.clone();
    let current = service.restart;
    let label = policy_label(current);
    let options = string_rows(POLICIES.map(|(value, label)| (value.as_str(), label)));
    column
        .child(
            h_flex()
                .gap_2()
                .items_center()
                .child(div().text_color(muted).child("Auto-restart"))
                .child(
                    button(SharedString::from(format!("svc-policy-{}", service.id)))
                        .label(label)
                        .dropdown_caret(true)
                        .outline()
                        .xsmall()
                        .accessibility_label(format!("Auto-restart: {label}"))
                        .dropdown_menu_with_anchor(gpui::Anchor::TopLeft, move |menu, _, _| {
                            let desk = desk.clone();
                            let id = id.clone();
                            menu_rows(
                                menu,
                                &options,
                                current.as_str(),
                                false,
                                move |value, _, cx| {
                                    let Some(policy) = ServiceRestart::parse(value.as_ref()) else {
                                        return;
                                    };
                                    desk.update(cx, |desk, cx| {
                                        desk.set_service_restart(id.clone(), policy);
                                        cx.notify();
                                    });
                                },
                            )
                        }),
                ),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::service_url;

    #[test]
    fn a_known_port_has_a_loopback_url() {
        assert_eq!(service_url(0), None);
        assert_eq!(
            service_url(41000).as_deref(),
            Some("http://127.0.0.1:41000/")
        );
    }
}
