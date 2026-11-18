//! Shared colors and controls for the desktop window.
//!
//! Every clickable control uses these fills. Hover and pressed stay in this module.

use gpui::{
    App, Div, MouseButton, MouseDownEvent, Pixels, Rgba, SharedString, Stateful, Window, div,
    prelude::*, px, rgb,
};

/// Dark base. Gutters and the status bar use this fill.
pub fn window() -> Rgba {
    rgb(0x111113)
}

/// Lifted pane fill. The thread list and the conversation share it.
pub fn canvas() -> Rgba {
    rgb(0x1c1c21)
}

/// Same fill as [`canvas`]. Idle thread rows use it, so they sit flat on the pane.
pub fn rail() -> Rgba {
    canvas()
}

pub fn raised() -> Rgba {
    rgb(0x26262c)
}

pub fn chip() -> Rgba {
    rgb(0x31313a)
}

pub fn selected() -> Rgba {
    rgb(0x2a3344)
}

pub fn text() -> Rgba {
    rgb(0xe4e4ea)
}

pub fn muted() -> Rgba {
    rgb(0x8d8d98)
}

pub fn danger() -> Rgba {
    rgb(0xc46a6a)
}

pub fn allow() -> Rgba {
    rgb(0x2f6f4e)
}

pub fn deny() -> Rgba {
    rgb(0x8a3b3b)
}

pub fn border() -> Rgba {
    rgb(0x2e2e36)
}

pub fn focus_border() -> Rgba {
    rgb(0x7d94b0)
}

pub fn row_hover() -> Rgba {
    rgb(0x26262e)
}

pub fn row_pressed() -> Rgba {
    rgb(0x16161b)
}

pub fn selected_hover() -> Rgba {
    rgb(0x354050)
}

pub fn selected_pressed() -> Rgba {
    rgb(0x222a38)
}

pub fn chip_hover() -> Rgba {
    rgb(0x3c3c48)
}

pub fn chip_pressed() -> Rgba {
    rgb(0x282830)
}

pub fn menu_hover() -> Rgba {
    rgb(0x34343e)
}

pub fn menu_pressed() -> Rgba {
    rgb(0x1e1e24)
}

/// Space between the window edge and a pane, and between the two panes.
pub fn gutter() -> Pixels {
    px(6.)
}

/// Rounded pane on the window wash.
pub fn pane() -> Div {
    div()
        .rounded_md()
        .border_1()
        .border_color(border())
        .overflow_hidden()
        .bg(canvas())
}

pub fn danger_hover() -> Rgba {
    rgb(0xd48484)
}

pub fn danger_pressed() -> Rgba {
    rgb(0x8a4545)
}

pub fn allow_hover() -> Rgba {
    rgb(0x3d8a62)
}

pub fn allow_pressed() -> Rgba {
    rgb(0x245840)
}

pub fn deny_hover() -> Rgba {
    rgb(0xa84e4e)
}

pub fn deny_pressed() -> Rgba {
    rgb(0x6e3030)
}

pub fn border_hover() -> Rgba {
    rgb(0x4a5568)
}

pub fn icon_button(
    id: &'static str,
    glyph: &'static str,
    bright: bool,
    on_click: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .w(px(28.))
        .h(px(28.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_md()
        .text_sm()
        .text_color(if bright { text() } else { muted() })
        .cursor_pointer()
        .hover(|style| style.bg(row_hover()).text_color(text()))
        .active(|style| style.bg(row_pressed()).text_color(text()))
        .child(glyph)
        .on_mouse_down(MouseButton::Left, on_click)
}

pub fn tool_chip(
    id: &'static str,
    label: SharedString,
    open: bool,
    on_click: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover = if open { selected_hover() } else { chip_hover() };
    let pressed = if open {
        selected_pressed()
    } else {
        chip_pressed()
    };
    let caption: SharedString = format!("{label} ▾").into();
    let mut face = div()
        .max_w(px(220.))
        .px_2()
        .py_1()
        .rounded_md()
        .text_sm()
        .text_color(if open { text() } else { muted() })
        .child(div().truncate().child(caption));
    if open {
        face = face.bg(selected());
    }
    clickable(face, id, hover, pressed, on_click)
}

pub fn text_button(
    id: &'static str,
    label: &'static str,
    on_click: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .px_2()
        .py_2()
        .rounded_md()
        .cursor_pointer()
        .text_color(muted())
        .hover(|style| style.bg(row_hover()).text_color(text()))
        .active(|style| style.bg(row_pressed()).text_color(text()))
        .child(label)
        .on_mouse_down(MouseButton::Left, on_click)
}

pub fn thread_row(
    id: &str,
    title: SharedString,
    age: SharedString,
    is_selected: bool,
    on_open: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    on_delete: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let rest = if is_selected { selected() } else { rail() };
    let hover = if is_selected {
        selected_hover()
    } else {
        row_hover()
    };
    let pressed = if is_selected {
        selected_pressed()
    } else {
        row_pressed()
    };
    let open_id: SharedString = format!("open-{id}").into();
    let delete_id: SharedString = format!("delete-{id}").into();
    div()
        .id(SharedString::from(format!("row-{id}")))
        .flex()
        .items_center()
        .gap_2()
        .px_2()
        .py_2()
        .rounded_md()
        .bg(rest)
        .hover(move |style| style.bg(hover))
        .child(
            clickable(
                div().flex_1().min_w(px(0.)),
                open_id,
                hover,
                pressed,
                on_open,
            )
            .child(div().truncate().child(title))
            .child(div().text_xs().text_color(muted()).child(age)),
        )
        .child(delete_button(delete_id, on_delete))
}

pub fn menu_row(
    id: SharedString,
    label: SharedString,
    on_click: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    clickable(
        div().px_2().py_1().rounded_md().text_sm().child(label),
        id,
        menu_hover(),
        menu_pressed(),
        on_click,
    )
}

/// One label in a sidebar list. It stays plain text until the pointer is over it.
pub fn text_line(
    id: SharedString,
    label: SharedString,
    on_click: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .flex_none()
        .px(px(2.))
        .py(px(1.))
        .rounded_md()
        .text_xs()
        .text_color(text())
        .cursor_pointer()
        .hover(|style| style.bg(row_hover()))
        .active(|style| style.bg(row_pressed()))
        .child(label)
        .on_mouse_down(MouseButton::Left, on_click)
}

pub fn decision_button(
    id: &'static str,
    label: &'static str,
    allow_choice: bool,
    on_click: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let (rest, hover, pressed) = if allow_choice {
        (allow(), allow_hover(), allow_pressed())
    } else {
        (deny(), deny_hover(), deny_pressed())
    };
    clickable(
        div().px_3().py_1().rounded_md().bg(rest).child(label),
        id,
        hover,
        pressed,
        on_click,
    )
}

pub fn resize_bar() -> Stateful<Div> {
    div()
        .id("rail-resize")
        .group("rail-resize")
        .w(gutter())
        .h_full()
        .flex_shrink_0()
        .cursor_col_resize()
        .flex()
        .justify_center()
        .bg(window())
        .child(
            div()
                .w(px(1.))
                .h_full()
                .bg(window())
                .group_hover("rail-resize", |style| style.bg(focus_border())),
        )
}

fn clickable(
    element: Div,
    id: impl Into<gpui::ElementId>,
    hover: Rgba,
    pressed: Rgba,
    on_click: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    element
        .id(id)
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .active(move |style| style.bg(pressed))
        .on_mouse_down(MouseButton::Left, on_click)
}

fn delete_button(
    id: SharedString,
    on_click: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .flex_shrink_0()
        .w(px(22.))
        .h(px(22.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_md()
        .text_sm()
        .text_color(danger())
        .cursor_pointer()
        .hover(|style| style.bg(danger_hover()).text_color(text()))
        .active(|style| style.bg(danger_pressed()).text_color(text()))
        .child("×")
        .on_mouse_down(MouseButton::Left, on_click)
}

#[cfg(test)]
mod tests {
    use super::{
        allow, allow_hover, border, border_hover, chip, chip_hover, danger, danger_hover, deny,
        deny_hover, rail, row_hover, selected, selected_hover,
    };

    #[test]
    fn hover_fills_differ_from_the_rest_fills() {
        assert_ne!(selected(), selected_hover());
        assert_ne!(chip(), chip_hover());
        assert_ne!(rail(), row_hover());
        assert_ne!(danger(), danger_hover());
        assert_ne!(border(), border_hover());
        assert_ne!(allow(), allow_hover());
        assert_ne!(deny(), deny_hover());
    }
}
