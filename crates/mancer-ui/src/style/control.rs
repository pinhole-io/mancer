//! Clickable controls. The window and the style guide share them.

use gpui::{
    AnyElement, App, Div, ElementId, MouseButton, MouseDownEvent, Rgba, SharedString, Stateful,
    Window, div, prelude::*, px, rgb, rgba,
};

use super::control_radius;
use super::*;

pub fn select_face(
    id: &'static str,
    label: SharedString,
    open: bool,
    on_click: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let edge = if open { focus_border() } else { border() };
    div()
        .id(id)
        .w_full()
        .h(bar())
        .px_3()
        .flex()
        .items_center()
        .justify_between()
        .rounded(control_radius())
        .border_1()
        .border_color(edge)
        .bg(raised())
        .text_sm()
        .cursor_pointer()
        .hover(|mark| mark.border_color(border_hover()))
        .child(line_ink(label).flex_1().min_w(px(0.)).truncate())
        .child(super::mark::at("▾", 12.))
        .on_mouse_down(MouseButton::Left, on_click)
}

/// One choice in a select menu.
pub fn option_row(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on: bool,
    on_click: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover = if on { selected_hover() } else { row_hover() };
    let pressed = if on {
        selected_pressed()
    } else {
        row_pressed()
    };
    let mut row = div()
        .flex_shrink_0()
        .px_2()
        .py_1()
        .rounded(control_radius())
        .text_sm()
        .child(line_ink(label));
    if on {
        row = row.bg(selected());
    }
    clickable(row, id, hover, pressed, on_click)
}

/// Labeled button.
pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    tone: Tone,
    on_click: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let (rest, hover, pressed, color) = tone_colors(tone);
    clickable(
        div()
            .h(px(28.))
            .px_3()
            .flex()
            .items_center()
            .rounded(control_radius())
            .bg(rest)
            .text_sm()
            .text_color(color)
            .child(line_ink(label)),
        id,
        hover,
        pressed,
        on_click,
    )
}

/// Square icon control. `bright` is the accent send state.
pub fn icon_button(
    id: &'static str,
    glyph: &'static str,
    bright: bool,
    on_click: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let face = if bright {
        IconFace::Accent
    } else {
        IconFace::Idle
    };
    icon_box(id, glyph, face, on_click)
}

/// Square icon that keeps the selected fill while it is on.
pub fn icon_toggle(
    id: &'static str,
    glyph: &'static str,
    on: bool,
    on_click: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let face = if on { IconFace::On } else { IconFace::Idle };
    icon_box(id, glyph, face, on_click)
}

enum IconFace {
    Idle,
    Accent,
    On,
}

fn icon_box(
    id: &'static str,
    glyph: &'static str,
    face: IconFace,
    on_click: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let mut button = div()
        .id(id)
        .w(px(28.))
        .h(px(28.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(control_radius())
        .cursor_pointer()
        .child(super::mark::icon(glyph))
        .on_mouse_down(MouseButton::Left, on_click);
    button = match face {
        IconFace::Accent => button
            .bg(accent_fill())
            .text_color(on_accent())
            .hover(|mark| mark.bg(accent_fill_hover()).text_color(on_accent()))
            .active(|mark| mark.bg(accent_fill_pressed()).text_color(on_accent())),
        IconFace::On => button
            .bg(selected())
            .text_color(text())
            .hover(|mark| mark.bg(selected_hover()).text_color(text()))
            .active(|mark| mark.bg(selected_pressed()).text_color(text())),
        IconFace::Idle => button
            .text_color(muted())
            .hover(|mark| mark.bg(chip()).text_color(text()))
            .active(|mark| mark.bg(row_pressed()).text_color(text())),
    };
    button
}

/// Model or thinking pill.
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
    clickable(
        div()
            .h(px(28.))
            .max_w(px(220.))
            .px_2()
            .flex()
            .items_center()
            .gap(px(4.))
            .rounded_full()
            .bg(if open { selected() } else { chip() })
            .text_sm()
            .text_color(if open { text() } else { muted() })
            .child(line_ink(label).min_w(px(0.)).truncate())
            .child(super::mark::at("▾", 12.)),
        id,
        hover,
        pressed,
        on_click,
    )
}

/// One frame of the running-turn mark. The dot grows. Its center stays put.
pub fn work_size(phase: u8) -> f32 {
    match phase % 3 {
        0 => 3.,
        1 => 5.,
        _ => 7.,
    }
}

fn work_mark(phase: u8) -> Div {
    let diameter = work_size(phase);
    div()
        .flex_none()
        .w(px(12.))
        .h(px(12.))
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .w(px(diameter))
                .h(px(diameter))
                .rounded_full()
                .bg(focus_border()),
        )
}

/// Thread title row. The title opens the thread. The mark deletes it.
///
/// `work` is the animation frame while that thread's turn is running.
pub fn thread_row(
    id: &str,
    title: SharedString,
    age: SharedString,
    is_selected: bool,
    work: Option<u8>,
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
    let edge = if is_selected { focus_border() } else { rail() };
    div()
        .id(SharedString::from(format!("row-{id}")))
        .w_full()
        .h(bar())
        .flex()
        .items_center()
        .gap_2()
        .pl_3()
        .pr_2()
        .border_l(px(2.))
        .border_color(edge)
        .bg(rest)
        .hover(move |row| row.bg(hover))
        .active(move |row| row.bg(pressed))
        .child(
            div()
                .id(open_id)
                .flex_1()
                .min_w(px(0.))
                .h_full()
                .flex()
                .items_center()
                .gap_2()
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, on_open)
                .children(work.map(work_mark))
                .child(line_ink(title).flex_1().min_w(px(0.)).text_sm().truncate())
                .child(meta(age).flex_none()),
        )
        .child(quiet_delete(delete_id, on_delete))
}

/// Large agent choice. It fills the centered start column.
pub fn start_choice(
    id: SharedString,
    label: SharedString,
    current: bool,
    on_click: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let rest = if current { selected() } else { raised() };
    let hover = if current {
        selected_hover()
    } else {
        row_hover()
    };
    let pressed = if current {
        selected_pressed()
    } else {
        row_pressed()
    };
    clickable(
        div()
            .w_full()
            .px_4()
            .py_3()
            .flex()
            .justify_center()
            .rounded(control_radius())
            .bg(rest)
            .text_base()
            .child(line_ink(label)),
        id,
        hover,
        pressed,
        on_click,
    )
}

/// One menu line.
pub fn menu_row(
    id: SharedString,
    label: SharedString,
    on_click: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    clickable(
        div()
            .px_2()
            .py_1()
            .rounded(control_radius())
            .text_sm()
            .child(line_ink(label)),
        id,
        menu_hover(),
        menu_pressed(),
        on_click,
    )
}

/// Quiet text action. It stays plain until the pointer is over it.
pub fn text_line(
    id: SharedString,
    label: SharedString,
    on_click: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    clickable(
        div()
            .px_2()
            .py(px(2.))
            .rounded(control_radius())
            .text_xs()
            .text_color(text())
            .child(line_ink(label)),
        id,
        row_hover(),
        row_pressed(),
        on_click,
    )
}

/// Allow or deny decision.
pub fn decision_button(
    id: &'static str,
    label: &'static str,
    allow_choice: bool,
    on_click: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let tone = if allow_choice {
        Tone::Allow
    } else {
        Tone::Deny
    };
    button(id, label, tone, on_click)
}

/// Small icon in a dense row. `hot` uses the danger color.
pub fn mark_button(
    id: impl Into<ElementId>,
    glyph: impl Into<SharedString>,
    hot: bool,
    on_click: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let glyph = glyph.into();
    let rest = if hot { danger() } else { muted() };
    let hover_text = if hot { danger() } else { text() };
    let hover_fill = if hot { danger_hover() } else { row_hover() };
    let pressed_fill = if hot { danger_pressed() } else { row_pressed() };
    div()
        .id(id)
        .flex_none()
        .w(px(22.))
        .h(px(22.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(control_radius())
        .text_color(rest)
        .cursor_pointer()
        .hover(move |mark| mark.bg(hover_fill).text_color(hover_text))
        .active(move |mark| mark.bg(pressed_fill).text_color(hover_text))
        .child(super::mark::dense(&glyph))
        .on_mouse_down(MouseButton::Left, on_click)
}

/// Agent-owned job name.
pub fn badge(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on_click: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    clickable(
        div()
            .px_2()
            .py(px(1.))
            .rounded_full()
            .text_xs()
            .text_color(danger())
            .child(line_ink(label)),
        id,
        row_hover(),
        row_pressed(),
        on_click,
    )
}

/// Service state. The icon and the service tests share this map.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusKind {
    Running,
    Starting,
    Stopped,
    Unhealthy,
    BackingOff,
    Failed,
    Unknown,
}

pub fn status_kind(state: &str) -> StatusKind {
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

/// Service state mark.
pub fn status_icon(state: &str) -> AnyElement {
    let mark = match status_kind(state) {
        StatusKind::Running => dot(allow(), true),
        StatusKind::Starting => dot(focus_border(), false),
        StatusKind::Stopped => square(muted()),
        StatusKind::Unhealthy => dot(danger(), false),
        StatusKind::BackingOff => wait_dots(),
        StatusKind::Failed => div()
            .text_color(danger())
            // A 9px box at the shared ink ratio matches the 7px status dot.
            .child(super::mark::at("×", 9.))
            .into_any_element(),
        StatusKind::Unknown => dot(muted(), false),
    };
    div()
        .w(px(12.))
        .h(px(12.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .child(mark)
        .into_any_element()
}

/// Rail splitter.
pub fn resize_bar() -> Stateful<Div> {
    div()
        .id("rail-resize")
        .w(gutter())
        .h_full()
        .flex_shrink_0()
        .cursor_col_resize()
        .bg(border())
        .hover(|style| style.bg(focus_border()))
}

pub(super) fn accent_fill() -> Rgba {
    rgb(0x3a468f)
}

pub(super) fn accent_fill_hover() -> Rgba {
    rgb(0x4654a8)
}

fn accent_fill_pressed() -> Rgba {
    rgb(0x2e3874)
}

fn on_accent() -> Rgba {
    rgb(0xf5f7ff)
}

fn tone_colors(tone: Tone) -> (Rgba, Rgba, Rgba, Rgba) {
    match tone {
        Tone::Primary => (
            accent_fill(),
            accent_fill_hover(),
            accent_fill_pressed(),
            on_accent(),
        ),
        Tone::Ghost => (rgba(0x00000000), row_hover(), row_pressed(), muted()),
        Tone::Allow => (allow(), allow_hover(), allow_pressed(), on_accent()),
        Tone::Deny => (deny(), deny_hover(), deny_pressed(), on_accent()),
    }
}

fn quiet_delete(
    id: SharedString,
    on_click: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .flex_none()
        .w(px(22.))
        .h(px(22.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(control_radius())
        .text_color(muted())
        .cursor_pointer()
        .hover(|mark| mark.bg(danger_hover()).text_color(danger()))
        .active(|mark| mark.bg(danger_pressed()).text_color(danger()))
        .child(super::mark::dense("×"))
        .on_mouse_down(MouseButton::Left, on_click)
}

fn clickable(
    element: Div,
    id: impl Into<ElementId>,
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

fn dot(color: Rgba, filled: bool) -> AnyElement {
    let mut mark = div().w(px(7.)).h(px(7.)).rounded_full();
    if filled {
        mark = mark.bg(color);
    } else {
        mark = mark.border_1().border_color(color);
    }
    mark.into_any_element()
}

fn square(color: Rgba) -> AnyElement {
    div()
        .w(px(7.))
        .h(px(7.))
        .rounded(px(1.))
        .bg(color)
        .into_any_element()
}

fn wait_dots() -> AnyElement {
    let dot = || div().w(px(2.)).h(px(2.)).rounded_full().bg(danger());
    div()
        .w(px(8.))
        .flex()
        .items_center()
        .justify_between()
        .child(dot())
        .child(dot())
        .child(dot())
        .into_any_element()
}
