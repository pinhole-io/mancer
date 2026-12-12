//! Theme and `gpui-kit` component showcase inside Settings -> Style.

use crate::control::{button, menu_rows, string_rows};
use gpui::{Context, Entity, Hsla, SharedString, Window, div, prelude::*, px};
use gpui_kit::component::alert::Alert;
use gpui_kit::component::badge::Badge;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::collapsible::Collapsible;
use gpui_kit::component::dialog::{DialogClose, DialogFooter};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, StyledExt as _,
    WindowExt as _, h_flex, v_flex,
};

use crate::desk::Desk;

/// Live widget states rendered by the Settings -> Style showcase.
pub(crate) struct GuideShowcase {
    pub(crate) input: Entity<InputState>,
    pub(crate) select_value: String,
    pub(crate) collapsible_open: bool,
}

impl GuideShowcase {
    pub(crate) fn new(window: &mut Window, cx: &mut gpui::App) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Filter or enter value"));
        Self {
            input,
            select_value: "daily".to_string(),
            collapsible_open: false,
        }
    }
}

fn guide_select(cx: &mut Context<Desk>, current: &str) -> impl IntoElement {
    let rows = [
        ("daily", "Daily"),
        ("weekdays", "Weekdays"),
        ("hourly", "Hourly"),
    ];
    let options = string_rows(rows);
    let label = options
        .iter()
        .find(|(value, _)| value.as_ref() == current)
        .map(|(_, label)| label.clone())
        .unwrap_or_else(|| SharedString::from(current));
    let current = SharedString::from(current);
    let desk = cx.entity();
    button("guide-select")
        .label(label)
        .small()
        .outline()
        .dropdown_caret(true)
        .dropdown_menu(move |menu, _, _| {
            let desk = desk.clone();
            menu_rows(
                menu,
                &options,
                current.as_ref(),
                false,
                move |value, _, cx| {
                    let value = value.to_string();
                    desk.update(cx, |desk, cx| {
                        if let Some(guide) = desk.guide.as_mut() {
                            guide.select_value = value;
                        }
                        cx.notify();
                    });
                },
            )
        })
}

/// Scrollable showcase of Mancer's `ThemeConfig` tokens and `gpui-kit` controls.
pub(crate) fn view(cx: &mut Context<Desk>, guide: &GuideShowcase) -> impl IntoElement {
    let theme = cx.theme().clone();
    let open = guide.collapsible_open;
    let chevron = if open {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    };

    let trigger = h_flex()
        .id("guide-collapsible-trigger")
        .w_full()
        .px_2()
        .py_1()
        .gap_2()
        .rounded(theme.radius)
        .bg(theme.secondary)
        .cursor_pointer()
        .on_click(cx.listener(|desk, _, _, cx| {
            if let Some(guide) = desk.guide.as_mut() {
                guide.collapsible_open = !guide.collapsible_open;
                cx.notify();
            }
        }))
        .child(Icon::new(chevron).xsmall())
        .child(
            div()
                .text_xs()
                .text_color(theme.foreground)
                .child("Collapsible tool output"),
        );

    let collapsible_body = div()
        .w_full()
        .p_2()
        .rounded(theme.radius)
        .bg(theme.sidebar)
        .border_1()
        .border_color(theme.border)
        .text_xs()
        .text_color(theme.muted_foreground)
        .child("cargo test -p mancer-ui: ok");

    div()
        .flex_1()
        .min_h(px(0.))
        .min_w(px(0.))
        .w_full()
        .flex()
        .justify_center()
        .child(
            div()
                .id("style-guide")
                .w(px(640.))
                .max_w_full()
                .min_w(px(0.))
                .h_full()
                .overflow_y_scroll()
                .px_4()
                .py_4()
                .flex()
                .flex_col()
                .gap_5()
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child("Mancer ThemeConfig tokens and gpui-kit components."),
                )
                .child(group(
                    "Theme Tokens",
                    h_flex()
                        .flex_wrap()
                        .gap_3()
                        .child(swatch("Background", theme.background, &theme))
                        .child(swatch("Sidebar", theme.sidebar, &theme))
                        .child(swatch("Secondary", theme.secondary, &theme))
                        .child(swatch("List Active", theme.list_active, &theme))
                        .child(swatch("Primary", theme.primary, &theme))
                        .child(swatch("Border", theme.border, &theme))
                        .child(swatch("Ring", theme.ring, &theme))
                        .child(swatch("Foreground", theme.foreground, &theme))
                        .child(swatch("Muted", theme.muted_foreground, &theme))
                        .child(swatch("Success", theme.success, &theme))
                        .child(swatch("Warning", theme.warning, &theme))
                        .child(swatch("Danger", theme.danger, &theme)),
                    &theme,
                ))
                .child(group(
                    "Buttons",
                    h_flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(button("guide-btn-primary").label("Primary").primary())
                        .child(button("guide-btn-outline").label("Outline").outline())
                        .child(button("guide-btn-ghost").label("Ghost").ghost())
                        .child(button("guide-btn-success").label("Allow").success())
                        .child(button("guide-btn-danger").label("Deny").danger())
                        .child(button("guide-btn-small").label("Small").small().outline())
                        .child(
                            button("guide-btn-disabled")
                                .label("Disabled")
                                .outline()
                                .disabled(true),
                        ),
                    &theme,
                ))
                .child(group(
                    "Input & Select",
                    v_flex()
                        .gap_2()
                        .w(px(320.))
                        .max_w_full()
                        .child(crate::clipboard::primary_input(
                            guide.input.clone(),
                            Input::new(&guide.input)
                                .small()
                                .prefix(Icon::new(IconName::Search).small())
                                .cleanable(true),
                        ))
                        .child(guide_select(cx, &guide.select_value)),
                    &theme,
                ))
                .child(group(
                    "Badges & Tags",
                    h_flex()
                        .flex_wrap()
                        .items_center()
                        .gap_3()
                        .child(
                            Badge::new().count(3).child(
                                button("guide-badge-count")
                                    .label("Approvals")
                                    .small()
                                    .outline(),
                            ),
                        )
                        .child(
                            Badge::new()
                                .dot()
                                .color(theme.success)
                                .child(button("guide-badge-dot").label("Running").small().ghost()),
                        )
                        .child(Tag::primary().small().child("code"))
                        .child(Tag::secondary().small().child("agent"))
                        .child(Tag::success().small().child("running"))
                        .child(Tag::warning().small().child("approval"))
                        .child(Tag::danger().small().child("failed")),
                    &theme,
                ))
                .child(group(
                    "Alerts",
                    v_flex()
                        .gap_2()
                        .child(Alert::info("guide-alert-info", "Connected to mancerd."))
                        .child(Alert::warning(
                            "guide-alert-warn",
                            "Bot is waiting for human approval.",
                        ))
                        .child(Alert::error(
                            "guide-alert-err",
                            "File changed on disk while open.",
                        )),
                    &theme,
                ))
                .child(group(
                    "Collapsible & Dialog",
                    v_flex()
                        .gap_3()
                        .child(
                            Collapsible::new()
                                .open(open)
                                .motion_id("guide-collapsible")
                                .w_full()
                                .gap_1()
                                .child(trigger)
                                .content(collapsible_body),
                        )
                        .child(
                            div().child(
                                button("guide-open-dialog")
                                    .label("Open Sample Dialog")
                                    .small()
                                    .outline()
                                    .on_click(|_, window, cx| {
                                        window.open_dialog(cx, |dialog, _, _| {
                                            dialog
                                                .title("Sample Dialog")
                                                .child(
                                                    div()
                                                        .text_sm()
                                                        .child("gpui-kit Dialog mounted on Root."),
                                                )
                                                .footer(DialogFooter::new().child(
                                                    DialogClose::new().trigger(|btn| {
                                                        btn.label("Close").primary()
                                                    }),
                                                ))
                                        });
                                    }),
                            ),
                        ),
                    &theme,
                )),
        )
}

fn group(
    name: &'static str,
    body: impl IntoElement,
    theme: &gpui_kit::component::Theme,
) -> impl IntoElement {
    v_flex()
        .gap_2()
        .child(
            div()
                .text_sm()
                .font_semibold()
                .text_color(theme.foreground)
                .child(name),
        )
        .child(body)
}

fn swatch(name: &'static str, color: Hsla, theme: &gpui_kit::component::Theme) -> impl IntoElement {
    v_flex()
        .w(px(96.))
        .gap_1()
        .child(
            div()
                .h(px(36.))
                .rounded(theme.radius)
                .bg(color)
                .border_1()
                .border_color(theme.border),
        )
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(SharedString::from(name)),
        )
}
