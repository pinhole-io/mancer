//! Style guide. Every sample uses the constructors the window uses.

use gpui::{MouseButton, div, prelude::*, px};

use crate::style::{self, Tone};

/// Scroll of every control, in rest and selected states.
pub(crate) fn view() -> impl gpui::IntoElement {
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
                .w(style::column())
                .max_w_full()
                .min_w(px(0.))
                .h_full()
                .overflow_y_scroll()
                .child(
                    div()
                        .py_4()
                        .flex()
                        .flex_col()
                        .gap_4()
                        .child(style::meta(
                            "One accent. Hairline borders. Flat rows until they are selected.",
                        ))
                        .child(group(
                            "Color",
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_3()
                                .child(swatch("Window", style::window()))
                                .child(swatch("Canvas", style::canvas()))
                                .child(swatch("Raised", style::raised()))
                                .child(swatch("Chip", style::chip()))
                                .child(swatch("Selected", style::selected()))
                                .child(swatch("Line", style::border()))
                                .child(swatch("Focus", style::focus_border()))
                                .child(swatch("Text", style::text()))
                                .child(swatch("Muted", style::muted()))
                                .child(swatch("Hint", style::placeholder()))
                                .child(swatch("Allow", style::allow()))
                                .child(swatch("Deny", style::deny()))
                                .child(swatch("Danger", style::danger())),
                        ))
                        .child(group(
                            "Type",
                            div()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(style::title("Section title"))
                                .child(div().text_sm().child("Body copy in the thread."))
                                .child(style::meta("Meta, ages, and empty lines."))
                                .child(style::alarm("A short danger line.")),
                        ))
                        .child(group(
                            "Controls",
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .child(style::icon_button("g-icon", "+", false, noop()))
                                .child(style::icon_button("g-send", "▶", true, noop()))
                                .child(style::icon_toggle("g-gear", "⚙\u{FE0E}", false, noop()))
                                .child(style::icon_toggle(
                                    "g-gear-on",
                                    "⚙\u{FE0E}",
                                    true,
                                    noop(),
                                ))
                                .child(style::tool_chip("g-chip", "composer".into(), false, noop()))
                                .child(style::tool_chip(
                                    "g-chip-on",
                                    "composer".into(),
                                    true,
                                    noop(),
                                ))
                                .child(style::button("g-save", "Save", Tone::Primary, noop()))
                                .child(style::button("g-close", "Close", Tone::Ghost, noop()))
                                .child(style::decision_button("g-allow", "Allow", true, noop()))
                                .child(style::decision_button("g-deny", "Deny", false, noop()))
                                .child(style::text_line("g-line".into(), "Accept".into(), noop()))
                                .child(style::mark_button("g-mark", "▶", false, noop()))
                                .child(style::mark_button("g-mark-hot", "×", true, noop()))
                                .child(style::badge("g-badge", "agent", noop())),
                        ))
                        .child(group(
                            "Lists",
                            div()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(style::thread_row(
                                    "g-idle",
                                    "Idle thread".into(),
                                    "2m".into(),
                                    false,
                                    None,
                                    noop(),
                                    noop(),
                                ))
                                .child(style::thread_row(
                                    "g-on",
                                    "Selected thread".into(),
                                    "1h".into(),
                                    true,
                                    None,
                                    noop(),
                                    noop(),
                                ))
                                .child(style::thread_row(
                                    "g-work",
                                    "Working thread".into(),
                                    "now".into(),
                                    false,
                                    Some(1),
                                    noop(),
                                    noop(),
                                ))
                                .child(style::popover().p_1().flex().flex_col().child(
                                    style::menu_row("g-menu".into(), "Menu row".into(), noop()),
                                )),
                        ))
                        .child(group(
                            "Fields",
                            div()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(style::meta("When"))
                                .child(style::select_face(
                                    "g-select",
                                    "Weekdays".into(),
                                    false,
                                    noop(),
                                ))
                                .child(style::search_mark())
                                .child(
                                    style::code_well()
                                        .text_sm()
                                        .child(div().child("fn ready() {}")),
                                ),
                        ))
                        .child(group(
                            "Thread",
                            div()
                                .flex()
                                .flex_col()
                                .gap_3()
                                .child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .justify_end()
                                        .child(style::bubble().child("Ship the style guide.")),
                                )
                                .child(
                                    div()
                                        .text_sm()
                                        .italic()
                                        .text_color(style::muted())
                                        .child("Thinking."),
                                )
                                .child(
                                    style::quiet_line("g-tool")
                                        .child("▸  Read file")
                                        .on_mouse_down(MouseButton::Left, noop()),
                                )
                                .child(
                                    style::panel().child(style::meta("Output")).child(
                                        style::code_well().text_xs().child(div().child("ok")),
                                    ),
                                )
                                .child(
                                    style::notice()
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w(px(0.))
                                                .child("execute cargo test"),
                                        )
                                        .child(style::decision_button(
                                            "g-ask-allow",
                                            "Allow",
                                            true,
                                            noop(),
                                        ))
                                        .child(style::decision_button(
                                            "g-ask-deny",
                                            "Deny",
                                            false,
                                            noop(),
                                        )),
                                ),
                        ))
                        .child(group(
                            "Status",
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_3()
                                .child(status_sample("running"))
                                .child(status_sample("starting"))
                                .child(status_sample("stopped"))
                                .child(status_sample("unhealthy"))
                                .child(status_sample("backing_off"))
                                .child(status_sample("failed"))
                                .child(status_sample("unknown")),
                        ))
                        .child(group(
                            "Dialog",
                            style::sheet()
                                .child(style::title("New job"))
                                .child(style::meta("Name"))
                                .child(style::select_face(
                                    "g-dialog-select",
                                    "Daily".into(),
                                    true,
                                    noop(),
                                ))
                                .child(
                                    div()
                                        .flex()
                                        .gap_2()
                                        .child(style::button(
                                            "g-dialog-save",
                                            "Save",
                                            Tone::Primary,
                                            noop(),
                                        ))
                                        .child(style::button(
                                            "g-dialog-close",
                                            "Close",
                                            Tone::Ghost,
                                            noop(),
                                        )),
                                ),
                        )),
                ),
        )
}

fn group(name: &'static str, body: impl gpui::IntoElement) -> impl gpui::IntoElement {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(style::title(name))
        .child(body)
}

fn swatch(name: &'static str, color: gpui::Rgba) -> impl gpui::IntoElement {
    div()
        .w(px(88.))
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .h(px(36.))
                .rounded(px(8.))
                .bg(color)
                .border_1()
                .border_color(style::border()),
        )
        .child(style::meta(name))
}

fn status_sample(state: &'static str) -> impl gpui::IntoElement {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(style::status_icon(state))
        .child(style::meta(state))
}

fn noop() -> impl Fn(&gpui::MouseDownEvent, &mut gpui::Window, &mut gpui::App) + 'static {
    |_event, _window, _app| {}
}
