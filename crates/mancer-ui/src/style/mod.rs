//! Visual system for the desktop window.
//!
//! Color, type, and controls live here. The window and the style guide use these
//! constructors. A hover fill sits next to the rest fill it replaces.

use gpui::{
    AnyElement, Div, ElementId, FontWeight, Pixels, Rgba, SharedString, Stateful, div, prelude::*,
    px, rems, rgb, rgba,
};

const CONTROL: f32 = 8.;
const CARD: f32 = 12.;

/// Near-black window fill.
pub fn window() -> Rgba {
    rgb(0x09090b)
}

/// Pane fill. The rail and the thread share it.
pub fn canvas() -> Rgba {
    rgb(0x101012)
}

/// Same fill as [`canvas`]. An idle row uses it and sits flat on the pane.
pub fn rail() -> Rgba {
    canvas()
}

/// Card, field, and menu fill.
pub fn raised() -> Rgba {
    rgb(0x17171b)
}

/// Fill of the composer card.
pub fn composer_fill() -> Rgba {
    raised()
}

/// Quiet control fill. Chips and code use it.
pub fn chip() -> Rgba {
    rgb(0x26262c)
}

/// Selected row wash.
pub fn selected() -> Rgba {
    rgb(0x1b2433)
}

/// Primary text.
pub fn text() -> Rgba {
    rgb(0xf4f4f5)
}

/// Typed text on a field.
pub fn input_text() -> Rgba {
    rgb(0xfafafa)
}

/// Hint text on a field.
pub fn placeholder() -> Rgba {
    rgb(0x7e7e8a)
}

/// Secondary text.
pub fn muted() -> Rgba {
    rgb(0xa1a1aa)
}

/// Danger text and danger marks.
pub fn danger() -> Rgba {
    rgb(0xf0b4b4)
}

/// Allow fill.
pub fn allow() -> Rgba {
    rgb(0x2c6e4e)
}

/// Deny fill.
pub fn deny() -> Rgba {
    rgb(0x7a3838)
}

/// Hairline.
pub fn border() -> Rgba {
    rgb(0x2c2c34)
}

/// Focus and link color.
pub fn focus_border() -> Rgba {
    rgb(0xb4c0ff)
}

/// Idle row hover.
pub fn row_hover() -> Rgba {
    rgb(0x1c1c21)
}

/// Idle row press.
pub fn row_pressed() -> Rgba {
    rgb(0x121215)
}

/// Selected row hover.
pub fn selected_hover() -> Rgba {
    rgb(0x243044)
}

/// Selected row press.
pub fn selected_pressed() -> Rgba {
    rgb(0x151c29)
}

/// Chip hover.
pub fn chip_hover() -> Rgba {
    rgb(0x32323a)
}

/// Chip press.
pub fn chip_pressed() -> Rgba {
    rgb(0x1e1e24)
}

/// Menu row hover.
pub fn menu_hover() -> Rgba {
    rgb(0x2a2a32)
}

/// Menu row press.
pub fn menu_pressed() -> Rgba {
    rgb(0x1a1a20)
}

/// Width of the rail splitter.
pub fn gutter() -> Pixels {
    px(1.)
}

/// Max width of the thread column.
pub fn column() -> Pixels {
    px(560.)
}

/// Height of a bar and a single-line field.
pub fn bar() -> Pixels {
    px(36.)
}

/// Move a single line down so its ink sits on the center.
///
/// The line box includes the font descent. A bar label has no descenders,
/// so the ink sits high until it moves down by this amount.
pub fn ink_drop() -> Pixels {
    px(1.)
}

/// One line of text, shifted onto the optical center of its line box.
pub fn line_ink(label: impl Into<SharedString>) -> Div {
    div().relative().top(ink_drop()).child(label.into())
}

/// Square pane. It fills one side of the window.
pub fn pane() -> Div {
    div().overflow_hidden().bg(canvas())
}

/// Danger hover wash.
pub fn danger_hover() -> Rgba {
    rgb(0x3a2224)
}

/// Danger press wash.
pub fn danger_pressed() -> Rgba {
    rgb(0x2a181a)
}

/// Allow hover fill.
pub fn allow_hover() -> Rgba {
    rgb(0x387e5c)
}

/// Allow press fill.
pub fn allow_pressed() -> Rgba {
    rgb(0x21543c)
}

/// Deny hover fill.
pub fn deny_hover() -> Rgba {
    rgb(0x8e4848)
}

/// Deny press fill.
pub fn deny_pressed() -> Rgba {
    rgb(0x5e2c2c)
}

/// Syntax keyword.
pub fn syntax_keyword() -> Rgba {
    rgb(0xc4b5fd)
}

/// Syntax function or method.
pub fn syntax_function() -> Rgba {
    rgb(0x93c5fd)
}

/// Syntax type name.
pub fn syntax_type() -> Rgba {
    rgb(0x67e8f9)
}

/// Syntax string.
pub fn syntax_string() -> Rgba {
    rgb(0x86efac)
}

/// Syntax comment.
pub fn syntax_comment() -> Rgba {
    rgb(0x71717a)
}

/// Syntax number.
pub fn syntax_number() -> Rgba {
    rgb(0xfcd34d)
}

/// One of the 16 ANSI colors on the dark window.
pub fn ansi16(index: u8) -> Rgba {
    const COLORS: [u32; 16] = [
        0x18181b, 0xf0b4b4, 0x86efac, 0xfcd34d, 0x93c5fd, 0xd8b4fe, 0x67e8f9, 0xe4e4e7, 0x71717a,
        0xfca5a5, 0x4ade80, 0xfde68a, 0xbfdbfe, 0xe9d5ff, 0xa5f3fc, 0xfafafa,
    ];
    rgb(COLORS[usize::from(index.min(15))])
}

/// A 256-color index, including the ANSI cube and the gray ramp.
pub fn ansi256(index: u8) -> Rgba {
    if index < 16 {
        return ansi16(index);
    }
    if index >= 232 {
        let level = 8 + u32::from(index - 232) * 10;
        return rgb((level << 16) | (level << 8) | level);
    }
    let cube = index - 16;
    let red = cube / 36;
    let green = (cube % 36) / 6;
    let blue = cube % 6;
    let step = |part: u8| {
        if part == 0 {
            0
        } else {
            55 + 40 * u32::from(part)
        }
    };
    rgb((step(red) << 16) | (step(green) << 8) | step(blue))
}

/// Hairline under the pointer.
pub fn border_hover() -> Rgba {
    rgb(0x45454f)
}

/// Role of a labeled button.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// Accent fill. Use it for the one primary action in a group.
    Primary,
    /// No fill. Use it to leave a group.
    Ghost,
    /// Green fill for an allow decision.
    Allow,
    /// Red fill for a deny decision.
    Deny,
}

/// Section title in a dialog or the style guide.
pub fn title(label: impl Into<SharedString>) -> Div {
    line_ink(label)
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(text())
}

/// Quiet label. Section names, field names, and empty lines use it.
pub fn meta(text: impl Into<SharedString>) -> Div {
    line_ink(text).text_xs().text_color(muted())
}

/// Short danger line.
pub fn alarm(text: impl Into<SharedString>) -> Div {
    line_ink(text).text_xs().text_color(danger())
}

/// Disclosure mark. Open points down. Closed points right.
pub fn disclosure(open: bool) -> AnyElement {
    mark::at(if open { "▾" } else { "▸" }, 12.)
}

/// A disclosure mark and a label.
///
/// The mark stays on the first line. A long label wraps beside the mark.
pub fn disclosure_line(open: bool, label: impl Into<SharedString>) -> Div {
    // `text_sm` is 0.875rem. The default line height is phi.
    // The mark box is one line, so a wrapped label does not pull the mark down.
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .items_start()
        .gap(px(6.))
        .text_sm()
        .child(
            div()
                .flex_none()
                .h(rems(0.875 * 1.618_034))
                .flex()
                .items_center()
                .child(disclosure(open)),
        )
        .child(line_ink(label).flex_1().min_w(px(0.)).whitespace_normal())
}

/// Search mark for a query row.
pub fn search_mark() -> Div {
    div()
        .flex_none()
        .text_color(placeholder())
        .child(mark::icon("⌕"))
}

/// Lower rail block. The caller sets the max height.
pub fn side_block(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .flex_shrink_0()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap(px(2.))
        .px_2()
        .py_2()
        .border_t_1()
        .border_color(border())
}

/// Rounded list row. The caller adds the label and the click.
pub fn hover_row(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .rounded(control_radius())
        .px_2()
        .py_1()
        .cursor_pointer()
        .hover(|row| row.bg(row_hover()))
        .active(|row| row.bg(row_pressed()))
}

/// Quiet transcript line. A tool name uses it.
pub fn quiet_line(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .w_full()
        .min_w(px(0.))
        .py_1()
        .text_sm()
        .text_color(muted())
        .cursor_pointer()
        .hover(|row| row.text_color(text()))
}

/// Composer shell. Focus draws the accent hairline.
pub fn composer_card(focused: bool) -> Div {
    let edge = if focused { focus_border() } else { border() };
    let mut card = div()
        .w_full()
        .relative()
        .flex()
        .flex_col()
        .rounded(card_radius())
        .border_1()
        .border_color(edge)
        .bg(composer_fill());
    if !focused {
        card = card.hover(|mark| mark.border_color(border_hover()));
    }
    card
}

/// Permission strip inside the thread column.
pub fn notice() -> Div {
    div()
        .w_full()
        .flex()
        .gap_2()
        .items_center()
        .px_3()
        .py_2()
        .rounded(card_radius())
        .border_1()
        .border_color(border())
        .bg(raised())
}

/// Floating menu shell.
pub fn popover() -> Div {
    div()
        .overflow_hidden()
        .rounded(px(10.))
        .border_1()
        .border_color(border())
        .bg(raised())
}

/// Flat sample of a dialog surface.
pub fn sheet() -> Div {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap_3()
        .p_4()
        .rounded(card_radius())
        .border_1()
        .border_color(border())
        .bg(canvas())
}

/// Modal dimmer. A click on it belongs to the caller.
pub fn scrim(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .occlude()
        .absolute()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgba(0x00000099))
}

/// Modal card. The caller adds the title, the body, and the dismiss click.
pub fn dialog(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .occlude()
        .w(px(440.))
        .max_h(px(640.))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap_3()
        .p_4()
        .rounded(card_radius())
        .border_1()
        .border_color(border())
        .bg(canvas())
}

/// Open tool card.
pub fn panel() -> Div {
    div()
        .w_full()
        .max_w(column())
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap_2()
        .p_2()
        .rounded(card_radius())
        .border_1()
        .border_color(border())
        .bg(canvas())
}

/// Code or log well.
pub fn code_well() -> Div {
    div()
        .w_full()
        .min_w(px(0.))
        .px_3()
        .py_2()
        .rounded(control_radius())
        .bg(chip())
        .text_color(text())
        .flex()
        .flex_col()
}

/// User message bubble. The caller places it at the end of the row.
pub fn bubble() -> Div {
    div()
        .max_w(px(420.))
        .px_3()
        .py_2()
        .rounded(card_radius())
        .bg(chip())
        .text_sm()
        .text_color(text())
        .flex()
        .flex_col()
        .gap_1()
}

/// Closed or open select face.
mod control;
mod mark;

pub use control::*;

fn control_radius() -> Pixels {
    px(CONTROL)
}

fn card_radius() -> Pixels {
    px(CARD)
}

#[cfg(test)]
mod tests {
    use super::control::{accent_fill, accent_fill_hover};
    use super::{
        allow, allow_hover, border, border_hover, chip, chip_hover, danger, danger_hover, deny,
        deny_hover, focus_border, muted, placeholder, rail, row_hover, selected, selected_hover,
        text,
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
        assert_ne!(accent_fill(), accent_fill_hover());
    }

    #[test]
    fn type_and_focus_colors_stay_distinct() {
        assert_ne!(text(), muted());
        assert_ne!(muted(), placeholder());
        assert_ne!(focus_border(), border());
    }
}
