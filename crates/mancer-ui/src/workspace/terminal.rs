//! Embeddable terminal. The daemon owns the PTY. This pane paints the grid.

use std::ops::Range;

use alacritty_terminal::event::VoidListener;
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::{Color, NamedColor, Processor};
use gpui_kit::component::badge::Badge;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Copy, Paste};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, h_flex};
use gpui_kit::{
    App, Bounds, ClipboardItem, Context, Element, ElementId, Entity, EventEmitter, FocusHandle,
    Focusable, GlobalElementId, InspectorElementId, IntoElement, KeyDownEvent, LayoutId,
    MouseButton, MouseDownEvent, MouseMoveEvent, PaintQuad, Pixels, Point as UiPoint, Rgba,
    ScrollDelta, ScrollEvent, ShapedLine, SharedString, Style, TextAlign, TextRun, Window, actions,
    div, fill, point, prelude::*, px, relative, size,
};

use crate::theme::{ansi16, ansi256};

actions!(mancer_terminal, [SendInterrupt]);

const CELL_FLOOR: f32 = 1.;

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

impl TerminalView {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        let grid = GridSize { cols: 80, rows: 24 };
        Self {
            focus: cx.focus_handle(),
            term: Term::new(Config::default(), &grid, VoidListener),
            parser: Processor::new(),
            id: None,
            cwd: String::new(),
            error: String::new(),
            exited: None,
            opening: false,
            cols: 80,
            rows: 24,
            selection: None,
            selecting: false,
            origin: None,
            cell: size(px(8.), px(16.)),
        }
    }

    pub(crate) fn session_id(&self) -> Option<&str> {
        self.id.as_deref()
    }

    pub(crate) fn open_if_needed(&mut self, cx: &mut Context<Self>) {
        if self.id.is_some() || self.opening {
            return;
        }
        self.opening = true;
        self.exited = None;
        self.error.clear();
        cx.emit(TerminalEvent::Open {
            cols: self.cols,
            rows: self.rows,
        });
    }

    pub(crate) fn mark_open(&mut self, id: String, cwd: String, cx: &mut Context<Self>) {
        self.id = Some(id);
        self.cwd = cwd;
        self.error.clear();
        self.exited = None;
        self.opening = false;
        cx.notify();
    }

    pub(crate) fn mark_failed(&mut self, message: String, cx: &mut Context<Self>) {
        self.opening = false;
        self.error = message;
        cx.notify();
    }

    pub(crate) fn push_bytes(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        self.parser.advance(&mut self.term, bytes);
        cx.notify();
    }

    pub(crate) fn mark_exit(&mut self, code: i32, cx: &mut Context<Self>) {
        self.exited = Some(code);
        self.id = None;
        self.opening = false;
        cx.notify();
    }

    fn close_session(&mut self, cx: &mut Context<Self>) {
        if self.id.is_some() {
            cx.emit(TerminalEvent::Close);
        }
        self.id = None;
        self.opening = false;
    }

    fn restart(&mut self, cx: &mut Context<Self>) {
        cx.emit(TerminalEvent::Restart {
            cols: self.cols,
            rows: self.rows,
        });
        self.id = None;
        self.exited = None;
        self.error.clear();
        self.opening = true;
    }

    fn apply_grid(&mut self, cols: u16, rows: u16, cx: &mut Context<Self>) {
        if self.cols == cols && self.rows == rows {
            return;
        }
        self.cols = cols;
        self.rows = rows;
        self.term.resize(GridSize {
            cols: usize::from(cols),
            rows: usize::from(rows),
        });
        if self.id.is_some() {
            cx.emit(TerminalEvent::Resize { cols, rows });
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let mods = &event.keystroke.modifiers;
        if mods.secondary(cx) && !mods.shift && !mods.alt && (key == "b" || key == "`") {
            return;
        }
        if mods.secondary(cx) && mods.shift && key == "c" {
            self.copy_selection(cx);
            cx.stop_propagation();
            return;
        }
        if mods.shift && key == "pageup" {
            self.term.scroll_display(Scroll::PageUp);
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if mods.shift && key == "pagedown" {
            self.term.scroll_display(Scroll::PageDown);
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if self.exited.is_some() || self.id.is_none() {
            return;
        }
        let app_cursor = self.term.mode().contains(TermMode::APP_CURSOR);
        if mods.secondary(cx) && key == "v" {
            self.paste_clipboard(cx);
            cx.stop_propagation();
            return;
        }
        if let Some(bytes) = encode_key(
            key,
            event.keystroke.key_char.as_deref(),
            mods.control,
            mods.alt,
            mods.shift,
            app_cursor,
        ) {
            self.send(bytes, cx);
            cx.stop_propagation();
        }
    }

    fn send(&mut self, data: Vec<u8>, cx: &mut Context<Self>) {
        if data.is_empty() || self.id.is_none() {
            return;
        }
        cx.emit(TerminalEvent::Write { data });
    }

    fn on_scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let lines = match event.delta {
            ScrollDelta::Lines(delta) => delta.y.round() as i32,
            ScrollDelta::Pixels(delta) => (f32::from(delta.y) / 16.).round() as i32,
        };
        if lines != 0 {
            self.term.scroll_display(Scroll::Delta(lines));
            cx.notify();
        }
    }

    fn cell_at(&self, position: UiPoint<Pixels>) -> Option<usize> {
        let origin = self.origin?;
        let width = f32::from(self.cell.width).max(CELL_FLOOR);
        let height = f32::from(self.cell.height).max(CELL_FLOOR);
        let col = ((f32::from(position.x) - f32::from(origin.x)) / width).floor();
        let row = ((f32::from(position.y) - f32::from(origin.y)) / height).floor();
        if col < 0. || row < 0. {
            return None;
        }
        let col = (col as usize).min(usize::from(self.cols).saturating_sub(1));
        let row = (row as usize).min(usize::from(self.rows).saturating_sub(1));
        Some(row * usize::from(self.cols) + col)
    }

    fn selected_text(&self) -> Option<String> {
        let range = self.selection.clone()?;
        let text = selection_text(&self.term, self.cols, range);
        (!text.is_empty()).then_some(text)
    }

    fn copy_selection(&self, cx: &mut Context<Self>) {
        if let Some(text) = self.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn paste_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if text.is_empty() || self.exited.is_some() || self.id.is_none() {
            return;
        }
        let bracketed = self.term.mode().contains(TermMode::BRACKETED_PASTE);
        self.send(bracket_paste(text, bracketed), cx);
    }

    fn paste_clipboard(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.paste_text(&text, cx);
        }
    }

    fn paste_primary(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = crate::clipboard::read_primary_or_clipboard(cx) {
            self.paste_text(&text, cx);
        }
    }

    fn on_copy(&mut self, _: &Copy, _window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_text().is_some() {
            self.copy_selection(cx);
            cx.stop_propagation();
        } else {
            cx.propagate();
        }
    }

    fn on_paste(&mut self, _: &Paste, _window: &mut Window, cx: &mut Context<Self>) {
        self.paste_clipboard(cx);
        cx.stop_propagation();
    }

    fn on_interrupt(&mut self, _: &SendInterrupt, _window: &mut Window, cx: &mut Context<Self>) {
        if self.exited.is_some() || self.id.is_none() {
            return;
        }
        let app_cursor = self.term.mode().contains(TermMode::APP_CURSOR);
        if let Some(bytes) = encode_key("c", Some("c"), true, false, false, app_cursor) {
            self.send(bytes, cx);
            cx.stop_propagation();
        }
    }
}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TerminalView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title: SharedString = if !self.error.is_empty() {
            self.error.clone().into()
        } else if let Some(code) = self.exited {
            format!("exited {code}").into()
        } else if self.cwd.is_empty() {
            "shell".into()
        } else {
            self.cwd.clone().into()
        };
        let live = self.id.is_some() && self.exited.is_none();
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
                h_flex()
                    .h(px(36.))
                    .min_h(px(36.))
                    .max_h(px(36.))
                    .px_2()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().foreground)
                            .truncate()
                            .child(title),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1p5()
                            .child(Badge::new().dot().color(if live {
                                cx.theme().green
                            } else {
                                cx.theme().muted_foreground
                            }))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(if live { "live" } else { "idle" }),
                            )
                            .child(
                                Button::new("term-restart")
                                    .icon(IconName::RotateCw)
                                    .xsmall()
                                    .ghost()
                                    .on_click(cx.listener(|this, _, _, cx| this.restart(cx))),
                            )
                            .child(
                                Button::new("term-close")
                                    .icon(IconName::Close)
                                    .xsmall()
                                    .ghost()
                                    .on_click(cx.listener(|this, _, _, cx| this.close_session(cx))),
                            ),
                    ),
            )
            .child(
                div()
                    .id("terminal-grid")
                    .flex_1()
                    .min_h(px(0.))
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
        let font_size = window.text_style().font_size.to_pixels(window.rem_size());
        let palette = TermPalette {
            bg: cx.theme().background.into(),
            fg: cx.theme().foreground.into(),
            selection: cx.theme().selection.into(),
            cursor: cx.theme().foreground.into(),
        };
        let cell_h = window.line_height();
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

impl PaintCell {
    fn from_indexed(
        cell: &alacritty_terminal::term::cell::Cell,
        selected: bool,
        palette: &TermPalette,
    ) -> Self {
        let bg = if selected {
            palette.selection
        } else {
            color_of(cell.bg, false, palette)
        };
        Self {
            ch: if cell.c == '\0' { ' ' } else { cell.c },
            fg: color_of(cell.fg, true, palette),
            bg,
            bold: cell.flags.contains(Flags::BOLD),
            italic: cell.flags.contains(Flags::ITALIC),
            underline: cell.flags.intersects(Flags::UNDERLINE),
        }
    }
}

fn color_of(color: Color, foreground: bool, palette: &TermPalette) -> Rgba {
    match color {
        Color::Named(named) => named_color(named, foreground, palette),
        Color::Spec(rgb) => style_rgb(rgb.r, rgb.g, rgb.b),
        Color::Indexed(index) => ansi256(index),
    }
}

fn named_color(named: NamedColor, _foreground: bool, palette: &TermPalette) -> Rgba {
    match named {
        NamedColor::Black => ansi16(0),
        NamedColor::Red => ansi16(1),
        NamedColor::Green => ansi16(2),
        NamedColor::Yellow => ansi16(3),
        NamedColor::Blue => ansi16(4),
        NamedColor::Magenta => ansi16(5),
        NamedColor::Cyan => ansi16(6),
        NamedColor::White => ansi16(7),
        NamedColor::BrightBlack | NamedColor::DimBlack => ansi16(8),
        NamedColor::BrightRed | NamedColor::DimRed => ansi16(9),
        NamedColor::BrightGreen | NamedColor::DimGreen => ansi16(10),
        NamedColor::BrightYellow | NamedColor::DimYellow => ansi16(11),
        NamedColor::BrightBlue | NamedColor::DimBlue => ansi16(12),
        NamedColor::BrightMagenta | NamedColor::DimMagenta => ansi16(13),
        NamedColor::BrightCyan | NamedColor::DimCyan => ansi16(14),
        NamedColor::BrightWhite | NamedColor::DimWhite => ansi16(15),
        NamedColor::Foreground
        | NamedColor::BrightForeground
        | NamedColor::DimForeground
        | NamedColor::Cursor => palette.fg,
        NamedColor::Background => palette.bg,
    }
}

fn style_rgb(red: u8, green: u8, blue: u8) -> Rgba {
    gpui::rgb((u32::from(red) << 16) | (u32::from(green) << 8) | u32::from(blue))
}

fn back_quads(
    cells: &[PaintCell],
    left: Pixels,
    top: Pixels,
    cell_w: Pixels,
    cell_h: Pixels,
    default_bg: Rgba,
) -> Vec<PaintQuad> {
    let mut quads = Vec::new();
    let mut index = 0;
    while index < cells.len() {
        let bg = cells[index].bg;
        let start = index;
        index += 1;
        while index < cells.len() && cells[index].bg == bg {
            index += 1;
        }
        if bg == default_bg {
            continue;
        }
        quads.push(fill(
            Bounds::new(
                point(left + cell_w * start, top),
                size(cell_w * (index - start), cell_h),
            ),
            bg,
        ));
    }
    quads
}

fn shape_cells(
    window: &mut Window,
    cells: &[PaintCell],
    font_size: Pixels,
    default_fg: Rgba,
) -> ShapedLine {
    if cells.is_empty() {
        let font = mono(window, false);
        return shape_run(window, " ", font, font_size, default_fg);
    }
    let mut text = String::new();
    let mut runs = Vec::new();
    let mut start = 0;
    while start < cells.len() {
        let sample = &cells[start];
        let mut end = start + 1;
        while end < cells.len() && same_ink(&cells[end], sample) {
            end += 1;
        }
        let piece: String = cells[start..end].iter().map(|cell| cell.ch).collect();
        let len = piece.len();
        text.push_str(&piece);
        let mut font = mono(window, sample.bold);
        if sample.italic {
            font.style = gpui::FontStyle::Italic;
        }
        runs.push(TextRun {
            len,
            font,
            color: sample.fg.into(),
            background_color: None,
            underline: sample.underline.then(|| gpui::UnderlineStyle {
                thickness: px(1.),
                color: Some(sample.fg.into()),
                wavy: false,
            }),
            strikethrough: None,
        });
        start = end;
    }
    window
        .text_system()
        .shape_line(text.into(), font_size, &runs, None)
}

fn same_ink(left: &PaintCell, right: &PaintCell) -> bool {
    left.fg == right.fg
        && left.bold == right.bold
        && left.italic == right.italic
        && left.underline == right.underline
}

fn shape_run(
    window: &mut Window,
    text: &str,
    font: gpui::Font,
    font_size: Pixels,
    color: Rgba,
) -> ShapedLine {
    let run = TextRun {
        len: text.len(),
        font,
        color: color.into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(text.to_string().into(), font_size, &[run], None)
}

fn mono(window: &mut Window, bold: bool) -> gpui::Font {
    let mut font = window.text_style().font();
    font.family = "monospace".into();
    if bold {
        font.weight = gpui::FontWeight::BOLD;
    }
    font
}

fn selection_text(term: &Term<VoidListener>, cols: u16, range: Range<usize>) -> String {
    let cols = usize::from(cols).max(1);
    let offset = term.grid().display_offset() as i32;
    let mut text = String::new();
    let mut last_row = range.start / cols;
    for index in range {
        let row = index / cols;
        let col = index % cols;
        if row != last_row {
            text.push('\n');
            last_row = row;
        }
        let point = Point::new(Line(row as i32 - offset), Column(col));
        let cell = &term.grid()[point];
        if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
            continue;
        }
        text.push(cell.c);
    }
    text
}

pub(crate) fn grid_size(width: f32, height: f32, cell_w: f32, cell_h: f32) -> (u16, u16) {
    let cols = (width / cell_w.max(CELL_FLOOR)).floor() as u16;
    let rows = (height / cell_h.max(CELL_FLOOR)).floor() as u16;
    (cols.clamp(2, 500), rows.clamp(2, 200))
}

pub(crate) fn encode_key(
    key: &str,
    key_char: Option<&str>,
    control: bool,
    alt: bool,
    shift: bool,
    app_cursor: bool,
) -> Option<Vec<u8>> {
    if control && !alt && !shift && key.len() == 1 {
        let byte = key.as_bytes()[0];
        if byte.is_ascii_alphabetic() {
            return Some(vec![byte.to_ascii_lowercase() & 0x1f]);
        }
    }
    let sequence = match key {
        "enter" => vec![b'\r'],
        "tab" => vec![b'\t'],
        "backspace" => vec![0x7f],
        "escape" => vec![0x1b],
        "delete" => b"\x1b[3~".to_vec(),
        "up" => arrow(b'A', app_cursor, shift),
        "down" => arrow(b'B', app_cursor, shift),
        "right" => arrow(b'C', app_cursor, shift),
        "left" => arrow(b'D', app_cursor, shift),
        "home" => {
            if app_cursor {
                b"\x1bOH".to_vec()
            } else {
                b"\x1b[H".to_vec()
            }
        }
        "end" => {
            if app_cursor {
                b"\x1bOF".to_vec()
            } else {
                b"\x1b[F".to_vec()
            }
        }
        "pageup" => b"\x1b[5~".to_vec(),
        "pagedown" => b"\x1b[6~".to_vec(),
        "f1" => b"\x1bOP".to_vec(),
        "f2" => b"\x1bOQ".to_vec(),
        "f3" => b"\x1bOR".to_vec(),
        "f4" => b"\x1bOS".to_vec(),
        "f5" => b"\x1b[15~".to_vec(),
        "f6" => b"\x1b[17~".to_vec(),
        "f7" => b"\x1b[18~".to_vec(),
        "f8" => b"\x1b[19~".to_vec(),
        "f9" => b"\x1b[20~".to_vec(),
        "f10" => b"\x1b[21~".to_vec(),
        "f11" => b"\x1b[23~".to_vec(),
        "f12" => b"\x1b[24~".to_vec(),
        _ => {
            let ch = key_char?;
            if control || ch.chars().count() != 1 {
                return None;
            }
            let mut bytes = Vec::new();
            if alt {
                bytes.push(0x1b);
            }
            bytes.extend(ch.as_bytes());
            bytes
        }
    };
    Some(sequence)
}

fn arrow(letter: u8, app_cursor: bool, shift: bool) -> Vec<u8> {
    if shift {
        return vec![0x1b, b'[', b'1', b';', b'2', letter];
    }
    if app_cursor {
        vec![0x1b, b'O', letter]
    } else {
        vec![0x1b, b'[', letter]
    }
}

pub(crate) fn bracket_paste(text: &str, enabled: bool) -> Vec<u8> {
    if !enabled {
        return text.as_bytes().to_vec();
    }
    let mut bytes = b"\x1b[200~".to_vec();
    bytes.extend(text.as_bytes());
    bytes.extend(b"\x1b[201~");
    bytes
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use alacritty_terminal::term::TermMode;
    use gpui_kit::TestAppContext;
    use gpui_kit::base::Root;
    use gpui_kit::component::input::{Copy, Paste};
    use gpui_kit::{AppContext as _, ClipboardItem, Entity, px, size};

    use super::{TerminalEvent, TerminalView, bracket_paste, encode_key, grid_size};

    #[test]
    fn keys_match_the_terminal_modes() {
        assert_eq!(
            encode_key("a", Some("a"), true, false, false, false).as_deref(),
            Some(&[1][..])
        );
        assert_eq!(
            encode_key("up", None, false, false, false, true).as_deref(),
            Some(&b"\x1bOA"[..])
        );
        assert_eq!(
            encode_key("up", None, false, false, false, false).as_deref(),
            Some(&b"\x1b[A"[..])
        );
        assert_eq!(bracket_paste("hi", true), b"\x1b[200~hi\x1b[201~".to_vec());
    }

    #[test]
    fn the_grid_stays_inside_the_protocol_limits() {
        assert_eq!(grid_size(10_000., 10_000., 8., 16.), (500, 200));
        assert_eq!(grid_size(1., 1., 8., 16.), (2, 2));
        assert_eq!(grid_size(80. * 8., 24. * 16., 8., 16.), (80, 24));
    }

    #[gpui_kit::test]
    fn terminal_copy_and_paste_actions_and_shortcuts_work(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::theme::apply_mancer_theme(cx);
            cx.bind_keys(crate::desk::app_key_bindings(cx));
        });

        let holder: Rc<RefCell<Option<Entity<TerminalView>>>> = Rc::new(RefCell::new(None));
        let slot = holder.clone();
        let (_, cx) = cx.add_window_view(move |window, cx| {
            let term = cx.new(TerminalView::new);
            *slot.borrow_mut() = Some(term.clone());
            Root::new(term, window, cx)
        });
        cx.simulate_resize(size(px(800.), px(400.)));
        cx.run_until_parked();

        let Some(term) = holder.borrow_mut().take() else {
            panic!("terminal was not initialized");
        };

        let written: Rc<RefCell<Vec<Vec<u8>>>> = Rc::new(RefCell::new(Vec::new()));
        let written_ref = written.clone();
        let _sub = cx.update(|_, cx| {
            cx.subscribe(&term, move |_, event: &TerminalEvent, _| {
                if let TerminalEvent::Write { data } = event {
                    written_ref.borrow_mut().push(data.clone());
                }
            })
        });

        cx.update(|window, cx| {
            term.update(cx, |t, cx| {
                t.mark_open("term-1".to_string(), "/tmp".to_string(), cx);
                t.push_bytes(b"echo ok", cx);
                t.selection = Some(0..7);
                t.focus.focus(window, cx);
            });
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();

        // Copy via action and Ctrl+Insert.
        cx.update(|window, cx| window.dispatch_action(Box::new(Copy), cx));
        cx.run_until_parked();
        assert_eq!(
            cx.update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text())),
            Some("echo ok".to_string())
        );

        cx.update(|_, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string("ls -la".to_string()));
        });
        cx.simulate_keystrokes("shift-insert");
        cx.run_until_parked();
        assert_eq!(written.borrow().as_slice(), [b"ls -la".to_vec()]);

        // Bracketed paste mode wraps pasted payloads.
        cx.update(|window, cx| {
            term.update(cx, |t, cx| {
                t.push_bytes(b"\x1b[?2004h", cx);
                assert!(t.term.mode().contains(TermMode::BRACKETED_PASTE));
            });
            window.dispatch_action(Box::new(Paste), cx);
        });
        cx.run_until_parked();
        assert_eq!(
            written.borrow().last().cloned(),
            Some(b"\x1b[200~ls -la\x1b[201~".to_vec())
        );

        // Ctrl+C still sends SIGINT (0x03), while Ctrl+Shift+C copies selection.
        cx.simulate_keystrokes("ctrl-c");
        cx.run_until_parked();
        assert_eq!(written.borrow().last().cloned(), Some(vec![3]));
    }
}
