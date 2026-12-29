//! Embeddable terminal. The daemon owns the PTY. This pane paints the grid.

use std::ops::Range;

use alacritty_terminal::event::VoidListener;
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::{Color, NamedColor, Processor};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Copy, Paste};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::{
    App, Bounds, ClipboardItem, Context, Element, ElementId, Entity, EventEmitter, FocusHandle,
    Focusable, GlobalElementId, InspectorElementId, IntoElement, KeyDownEvent, LayoutId,
    MouseButton, MouseDownEvent, MouseMoveEvent, PaintQuad, Pixels, Point as UiPoint, Rgba,
    ScrollDelta, ScrollEvent, ShapedLine, SharedString, Style, TextAlign, TextRun, Window, actions,
    div, fill, point, prelude::*, px, relative, size,
};

use crate::theme::{ansi16, ansi256};

mod key;
mod mark;
mod paste;

pub(crate) use key::{bracket_paste, encode_key};
pub(crate) use paste::grid_size;
use paste::{back_quads, mono, shape_cells, shape_run};

actions!(mancer_terminal, [SendInterrupt]);

const CELL_FLOOR: f32 = 1.;
const TERMINAL_LINE_HEIGHT: f32 = 1.4;

pub(crate) enum TerminalEvent {
    Open { cols: u16, rows: u16 },
    Write { data: Vec<u8> },
    Resize { cols: u16, rows: u16 },
    Close,
    Restart { cols: u16, rows: u16 },
}

pub(crate) struct TerminalView {
    focus: FocusHandle,
    term: Term<VoidListener>,
    parser: Processor,
    id: Option<String>,
    cwd: String,
    error: String,
    exited: Option<i32>,
    opening: bool,
    cols: u16,
    rows: u16,
    selection: Option<Range<usize>>,
    selecting: bool,
    origin: Option<UiPoint<Pixels>>,
    cell: gpui::Size<Pixels>,
}

struct GridSize {
    cols: usize,
    rows: usize,
}

impl Dimensions for GridSize {
    fn total_lines(&self) -> usize {
        self.rows
    }

    fn screen_lines(&self) -> usize {
        self.rows
    }

    fn columns(&self) -> usize {
        self.cols
    }
}

impl EventEmitter<TerminalEvent> for TerminalView {}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TerminalView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view_for_menu = cx.entity();
        div()
            .key_context("Terminal")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(cx.theme().background)
            .on_action(cx.listener(Self::on_copy))
            .on_action(cx.listener(Self::on_paste))
            .on_action(cx.listener(Self::on_interrupt))
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.focus.focus(window, cx);
                    this.selecting = true;
                    if let Some(index) = this.cell_at(event.position) {
                        this.selection = Some(index..index);
                    }
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|this, _, window, cx| {
                    this.focus.focus(window, cx);
                    this.paste_primary(cx);
                    cx.stop_propagation();
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if this.selecting
                    && event.dragging()
                    && let Some(index) = this.cell_at(event.position)
                {
                    let start = this.selection.as_ref().map_or(index, |range| range.start);
                    this.selection = Some(start.min(index)..start.max(index).saturating_add(1));
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.selecting = false;
                    if let Some(text) = this.selected_text() {
                        crate::clipboard::write_primary_selection(&text, cx);
                    }
                }),
            )
            .on_scroll(cx.listener(|this, event, _, cx| this.on_scroll(event, cx)))
            .child(
                div()
                    .id("terminal-grid")
                    .flex_1()
                    .min_h(px(0.))
                    .px_3()
                    .py_2()
                    .context_menu(move |menu, _, cx| {
                        let has_selection = view_for_menu.read(cx).selected_text().is_some();
                        let can_paste = {
                            let view = view_for_menu.read(cx);
                            view.id.is_some()
                                && view.exited.is_none()
                                && cx
                                    .read_from_clipboard()
                                    .and_then(|item| item.text())
                                    .is_some_and(|text| !text.is_empty())
                        };
                        let copy_view = view_for_menu.clone();
                        let paste_view = view_for_menu.clone();
                        menu.item(
                            PopupMenuItem::new("Copy")
                                .disabled(!has_selection)
                                .on_click(move |_, _, cx| {
                                    copy_view.update(cx, |term, cx| term.copy_selection(cx));
                                }),
                        )
                        .item(
                            PopupMenuItem::new("Paste").disabled(!can_paste).on_click(
                                move |_, _, cx| {
                                    paste_view.update(cx, |term, cx| term.paste_clipboard(cx));
                                },
                            ),
                        )
                    })
                    .child(TerminalElement { view: cx.entity() }),
            )
    }
}

struct TerminalElement {
    view: Entity<TerminalView>,
}

struct TerminalPaint {
    rows: Vec<ShapedLine>,
    backs: Vec<PaintQuad>,
    cursor: Option<PaintQuad>,
    cell: gpui::Size<Pixels>,
}

impl Element for TerminalElement {
    type RequestLayoutState = ();
    type PrepaintState = TerminalPaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let font_size = cx.theme().mono_font_size;
        let palette = TermPalette {
            bg: cx.theme().background.into(),
            fg: cx.theme().foreground.into(),
            selection: cx.theme().selection.into(),
            cursor: cx.theme().foreground.into(),
        };
        let cell_h = px((f32::from(font_size) * TERMINAL_LINE_HEIGHT).round()).max(px(CELL_FLOOR));
        let sample_font = mono(window, false);
        let sample = shape_run(window, "M", sample_font, font_size, palette.fg);
        let cell_w = sample.width.max(px(CELL_FLOOR));
        let (cols, rows) = grid_size(
            f32::from(bounds.size.width),
            f32::from(bounds.size.height),
            f32::from(cell_w),
            f32::from(cell_h),
        );
        self.view.update(cx, |view, cx| {
            view.apply_grid(cols, rows, cx);
            view.cell = size(cell_w, cell_h);
            view.origin = Some(bounds.origin);
        });
        let view = self.view.read(cx);
        let content = view.term.renderable_content();
        let offset = content.display_offset as i32;
        let cursor_point = content.cursor.point;
        let selected = view.selection.clone();
        let cols_usize = usize::from(cols);
        let mut lines = Vec::with_capacity(usize::from(rows));
        for _ in 0..rows {
            lines.push(Vec::new());
        }
        for indexed in content.display_iter {
            let row = indexed.point.line.0 + offset;
            let col = indexed.point.column.0;
            if row < 0 || row >= i32::from(rows) || col >= cols_usize {
                continue;
            }
            let index = row as usize * cols_usize + col;
            let selected = selected
                .as_ref()
                .is_some_and(|range| range.contains(&index));
            lines[row as usize].push(PaintCell::from_indexed(indexed.cell, selected, &palette));
        }
        let cursor_row = cursor_point.line.0 + offset;
        let cursor = if cursor_row >= 0 && cursor_row < i32::from(rows) {
            Some(fill(
                Bounds::new(
                    point(
                        bounds.left() + cell_w * cursor_point.column.0,
                        bounds.top() + cell_h * (cursor_row as usize),
                    ),
                    size(cell_w, cell_h),
                ),
                palette.cursor,
            ))
        } else {
            None
        };
        let mut backs = Vec::new();
        let mut shaped = Vec::new();
        for (row_index, cells) in lines.iter().enumerate() {
            let top = bounds.top() + cell_h * row_index;
            backs.extend(back_quads(
                cells,
                bounds.left(),
                top,
                cell_w,
                cell_h,
                palette.bg,
            ));
            shaped.push(shape_cells(window, cells, font_size, palette.fg));
        }
        TerminalPaint {
            rows: shaped,
            backs,
            cursor,
            cell: size(cell_w, cell_h),
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        for quad in prepaint.backs.drain(..) {
            window.paint_quad(quad);
        }
        if let Some(cursor) = prepaint.cursor.take() {
            window.paint_quad(cursor);
        }
        let cell_h = prepaint.cell.height;
        for (index, line) in prepaint.rows.iter().enumerate() {
            let _ = line.paint(
                point(bounds.left(), bounds.top() + cell_h * index),
                cell_h,
                TextAlign::Left,
                None,
                window,
                cx,
            );
        }
    }
}

#[derive(Clone, Copy)]
struct TermPalette {
    bg: Rgba,
    fg: Rgba,
    selection: Rgba,
    cursor: Rgba,
}

struct PaintCell {
    ch: char,
    fg: Rgba,
    bg: Rgba,
    bold: bool,
    italic: bool,
    underline: bool,
}

#[cfg(test)]
mod tests;
