//! One-line field. A click focuses it, and the platform input handler receives text.

use std::ops::Range;

use gpui::{
    App, Bounds, Context, CursorStyle, Element, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, GlobalElementId, InspectorElementId,
    IntoElement, LayoutId, MouseButton, PaintQuad, Pixels, Point, ShapedLine, SharedString, Style,
    TextRun, UTF16Selection, Window, actions, div, fill, point, prelude::*, px, relative, size,
};

use crate::style;

actions!(
    mancer_composer,
    [Submit, InsertNewline, Backspace, MoveLeft, MoveRight, Paste]
);

pub struct Composer {
    focus: FocusHandle,
    text: String,
    placeholder: SharedString,
    compact: bool,
    boxed: bool,
    selected: Range<usize>,
    marked: Option<Range<usize>>,
    rows: Vec<LaidRow>,
    line_height: Pixels,
    last_bounds: Option<Bounds<Pixels>>,
}

struct LaidRow {
    start: usize,
    line: ShapedLine,
}

pub enum ComposerEvent {
    Submit(String),
    Edit { text: String, cursor: usize },
}

impl EventEmitter<ComposerEvent> for Composer {}

impl Composer {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self::field(
            "Message mancer — @ to include context, / for commands",
            false,
            false,
            cx,
        )
    }

    pub fn search(cx: &mut Context<Self>) -> Self {
        Self::field("Search threads...", true, false, cx)
    }

    pub fn query(cx: &mut Context<Self>) -> Self {
        Self::field("Search...", true, false, cx)
    }

    pub fn line(placeholder: &str, cx: &mut Context<Self>) -> Self {
        Self::field(placeholder, true, true, cx)
    }

    pub fn area(placeholder: &str, cx: &mut Context<Self>) -> Self {
        Self::field(placeholder, false, false, cx)
    }

    fn field(placeholder: &str, compact: bool, boxed: bool, cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            text: String::new(),
            placeholder: placeholder.to_string().into(),
            compact,
            boxed,
            selected: 0..0,
            marked: None,
            rows: Vec::new(),
            line_height: px(0.),
            last_bounds: None,
        }
    }

    pub fn focus(&self, window: &mut Window) {
        self.focus.focus(window);
    }

    pub fn is_focused(&self, window: &Window) -> bool {
        self.focus.is_focused(window)
    }

    /// Submit the current draft. An empty draft does nothing.
    pub fn submit_current(&mut self, cx: &mut Context<Self>) {
        let text = self.text.trim().to_string();
        if text.is_empty() {
            return;
        }
        cx.emit(ComposerEvent::Submit(text));
    }

    /// Insert a mark at the cursor. A space is added when the cursor is mid-word.
    pub fn insert_mark(&mut self, mark: &str, cx: &mut Context<Self>) {
        let cursor = self.cursor();
        let needs_space = self.text[..cursor]
            .chars()
            .next_back()
            .is_some_and(|ch| !ch.is_whitespace());
        let token = if needs_space {
            format!(" {mark}")
        } else {
            mark.to_string()
        };
        self.insert(&token, cx);
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.text.clear();
        self.selected = 0..0;
        self.marked = None;
        cx.notify();
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn apply_text(&mut self, text: String, cursor: usize, cx: &mut Context<Self>) {
        self.text = text;
        let cursor = self.text.floor_char_boundary(cursor.min(self.text.len()));
        self.selected = cursor..cursor;
        self.marked = None;
        self.emit_edit(cx);
        cx.notify();
    }

    fn cursor(&self) -> usize {
        self.selected.end
    }

    /// Bar labels sit high inside the line box. A compact field drops by the same amount.
    fn ink_offset(&self) -> Pixels {
        if self.compact {
            style::ink_drop()
        } else {
            px(0.)
        }
    }

    fn submit(&mut self, _: &Submit, _: &mut Window, cx: &mut Context<Self>) {
        let text = self.text.trim().to_string();
        if text.is_empty() {
            return;
        }
        cx.emit(ComposerEvent::Submit(text));
    }

    fn insert_newline(&mut self, _: &InsertNewline, _: &mut Window, cx: &mut Context<Self>) {
        self.insert("\n", cx);
    }

    fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected.is_empty() {
            let cursor = self.cursor();
            let start = prev_char(&self.text, cursor);
            self.selected = start..cursor;
        }
        self.insert("", cx);
    }

    fn move_left(&mut self, _: &MoveLeft, _: &mut Window, cx: &mut Context<Self>) {
        let next = prev_char(&self.text, self.cursor());
        self.selected = next..next;
        self.marked = None;
        self.emit_edit(cx);
        cx.notify();
    }

    fn move_right(&mut self, _: &MoveRight, _: &mut Window, cx: &mut Context<Self>) {
        let next = next_char(&self.text, self.cursor());
        self.selected = next..next;
        self.marked = None;
        self.emit_edit(cx);
        cx.notify();
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .as_deref()
            .and_then(paste_text)
        else {
            return;
        };
        self.insert(&text, cx);
    }

    fn insert(&mut self, new_text: &str, cx: &mut Context<Self>) {
        let range = self.marked.clone().unwrap_or(self.selected.clone());
        let start = self
            .text
            .floor_char_boundary(range.start.min(self.text.len()));
        let end = self
            .text
            .floor_char_boundary(range.end.min(self.text.len()).max(start));
        self.text.replace_range(start..end, new_text);
        let cursor = start + new_text.len();
        self.selected = cursor..cursor;
        self.marked = None;
        self.emit_edit(cx);
        cx.notify();
    }

    fn emit_edit(&mut self, cx: &mut Context<Self>) {
        cx.emit(ComposerEvent::Edit {
            text: self.text.clone(),
            cursor: self.cursor(),
        });
    }

    fn range_from_utf16(&self, range: &Range<usize>) -> Range<usize> {
        from_utf16(&self.text, range.start)..from_utf16(&self.text, range.end)
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        to_utf16(&self.text, range.start)..to_utf16(&self.text, range.end)
    }
}

impl Focusable for Composer {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Composer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.is_focused(window);
        let mut field = div()
            .key_context("Composer")
            .track_focus(&self.focus)
            .w_full()
            .cursor(CursorStyle::IBeam)
            .text_color(style::input_text());
        if self.compact {
            field = field.text_sm();
        }
        if self.compact && self.boxed {
            let border = if focused {
                style::focus_border()
            } else {
                style::border()
            };
            field = field
                .h(style::bar())
                .min_h(style::bar())
                .max_h(style::bar())
                .px_3()
                .flex()
                .items_center()
                .rounded(px(8.))
                .bg(style::raised())
                .border_1()
                .border_color(border);
            if !focused {
                field = field.hover(|refine| refine.border_color(style::border_hover()));
            }
        } else if self.compact {
            field = field.h_full().flex().items_center();
        } else {
            field = field.min_h(px(72.)).px_4().pt_3().pb_2();
        }
        field
            .on_action(cx.listener(Self::submit))
            .on_action(cx.listener(Self::insert_newline))
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::move_left))
            .on_action(cx.listener(Self::move_right))
            .on_action(cx.listener(Self::paste))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.focus(window);
                    cx.notify();
                }),
            )
            .child(FieldElement {
                composer: cx.entity(),
            })
    }
}

impl EntityInputHandler for Composer {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        let start = self
            .text
            .floor_char_boundary(range.start.min(self.text.len()));
        let end = self
            .text
            .floor_char_boundary(range.end.min(self.text.len()).max(start));
        actual_range.replace(self.range_to_utf16(&(start..end)));
        Some(self.text[start..end].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected),
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked.as_ref().map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        self.marked = None;
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if new_text == "\n" || new_text == "\r" {
            self.submit(&Submit, _window, cx);
            return;
        }
        if let Some(range) = range_utf16 {
            self.selected = self.range_from_utf16(&range);
        }
        self.insert(new_text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_utf16: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range| self.range_from_utf16(range))
            .or_else(|| self.marked.clone())
            .unwrap_or(self.selected.clone());
        let start = self
            .text
            .floor_char_boundary(range.start.min(self.text.len()));
        let end = self
            .text
            .floor_char_boundary(range.end.min(self.text.len()).max(start));
        self.text.replace_range(start..end, new_text);
        if new_text.is_empty() {
            self.marked = None;
        } else {
            self.marked = Some(start..start + new_text.len());
        }
        self.selected = new_selected_utf16
            .as_ref()
            .map(|range| self.range_from_utf16(range))
            .map(|chosen| start + chosen.start..start + chosen.end)
            .unwrap_or(start + new_text.len()..start + new_text.len());
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.range_from_utf16(&range_utf16);
        let Some(origin) = self.last_bounds else {
            return Some(bounds);
        };
        let (row, column) = caret_column(&self.rows, range.start);
        let Some(laid) = self.rows.get(row) else {
            return Some(bounds);
        };
        let x = laid.line.x_for_index(column.min(laid.line.len()));
        let top = origin.top() + self.line_height * row + self.ink_offset();
        Some(Bounds::from_corners(
            point(origin.left() + x, top),
            point(origin.left() + x + px(1.), top + self.line_height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        origin: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        if self.text.is_empty() || self.rows.is_empty() || self.line_height == px(0.) {
            return Some(0);
        }
        let local = self.last_bounds?.localize(&origin)?;
        let row = (local.y / self.line_height) as usize;
        let row = row.min(self.rows.len() - 1);
        let laid = &self.rows[row];
        let index = laid
            .line
            .index_for_x(local.x)
            .unwrap_or(laid.line.len())
            .min(laid.line.len());
        Some(to_utf16(&self.text, laid.start + index))
    }
}

struct FieldElement {
    composer: Entity<Composer>,
}

struct FieldPaint {
    rows: Vec<LaidRow>,
    cursor: Option<PaintQuad>,
    line_height: Pixels,
    ink_offset: Pixels,
}

impl IntoElement for FieldElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for FieldElement {
    type RequestLayoutState = ();
    type PrepaintState = FieldPaint;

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
        let composer = self.composer.read(cx);
        let count = visible_lines(&composer.text, composer.cursor())
            .len()
            .max(1);
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = (window.line_height() * count).into();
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
        let composer = self.composer.read(cx);
        let cursor = composer.cursor();
        let ink_offset = composer.ink_offset();
        let style = window.text_style();
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line_height = window.line_height();
        let font = style.font();
        let rows = if composer.text.is_empty() {
            let placeholder = composer.placeholder.clone();
            vec![shape_row(
                window,
                0,
                placeholder,
                font.clone(),
                font_size,
                style::placeholder().into(),
            )]
        } else {
            visible_lines(&composer.text, cursor)
                .into_iter()
                .map(|(start, line)| {
                    shape_row(
                        window,
                        start,
                        line.into(),
                        font.clone(),
                        font_size,
                        style::input_text().into(),
                    )
                })
                .collect()
        };
        let caret = if composer.focus.is_focused(window) {
            let (row, column) = if composer.text.is_empty() {
                (0, 0)
            } else {
                caret_column(&rows, cursor)
            };
            let x = rows
                .get(row)
                .map(|laid| laid.line.x_for_index(column.min(laid.line.len())))
                .unwrap_or(px(0.));
            Some(fill(
                Bounds::new(
                    point(
                        bounds.left() + x,
                        bounds.top() + line_height * row + ink_offset,
                    ),
                    size(px(1.5), line_height),
                ),
                style::input_text(),
            ))
        } else {
            None
        };
        FieldPaint {
            rows,
            cursor: caret,
            line_height,
            ink_offset,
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
        let focus = self.composer.read(cx).focus.clone();
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.composer.clone()),
            cx,
        );
        if let Some(cursor) = prepaint.cursor.take() {
            window.paint_quad(cursor);
        }
        let line_height = prepaint.line_height;
        let ink_offset = prepaint.ink_offset;
        for (index, row) in prepaint.rows.iter().enumerate() {
            let origin = point(
                bounds.left(),
                bounds.top() + line_height * index + ink_offset,
            );
            let _ = row.line.paint(origin, line_height, window, cx);
        }
        let rows = std::mem::take(&mut prepaint.rows);
        self.composer.update(cx, |composer, _cx| {
            composer.rows = rows;
            composer.line_height = line_height;
            composer.last_bounds = Some(bounds);
        });
    }
}

fn shape_row(
    window: &mut Window,
    start: usize,
    text: SharedString,
    font: gpui::Font,
    font_size: Pixels,
    color: gpui::Hsla,
) -> LaidRow {
    let len = text.len();
    let run = TextRun {
        len,
        font,
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window
        .text_system()
        .shape_line(text, font_size, &[run], None);
    LaidRow { start, line }
}

const MAX_ROWS: usize = 8;

fn visual_lines(text: &str) -> Vec<(usize, String)> {
    let mut rows = Vec::new();
    let mut start = 0;
    for (index, ch) in text.char_indices() {
        if ch == '\n' {
            rows.push((start, text[start..index].to_string()));
            start = index + ch.len_utf8();
        }
    }
    rows.push((start, text[start..].to_string()));
    rows
}

fn visible_lines(text: &str, cursor: usize) -> Vec<(usize, String)> {
    let rows = visual_lines(text);
    if rows.len() <= MAX_ROWS {
        return rows;
    }
    let caret = caret_on(&rows, cursor);
    let start = caret.saturating_add(1).saturating_sub(MAX_ROWS);
    let start = start.min(rows.len() - MAX_ROWS);
    rows.into_iter().skip(start).take(MAX_ROWS).collect()
}

fn caret_on(rows: &[(usize, String)], cursor: usize) -> usize {
    for (index, (start, line)) in rows.iter().enumerate() {
        if cursor <= start + line.len() {
            return index;
        }
    }
    rows.len().saturating_sub(1)
}

fn caret_column(rows: &[LaidRow], cursor: usize) -> (usize, usize) {
    for (index, row) in rows.iter().enumerate() {
        if cursor <= row.start + row.line.len() {
            return (index, cursor.saturating_sub(row.start));
        }
    }
    let last = rows.len().saturating_sub(1);
    let column = rows.get(last).map(|row| row.line.len()).unwrap_or(0);
    (last, column)
}

fn paste_text(raw: &str) -> Option<String> {
    let text = raw.replace('\r', "");
    if text.is_empty() { None } else { Some(text) }
}

fn prev_char(text: &str, offset: usize) -> usize {
    let offset = offset.min(text.len());
    text[..offset]
        .char_indices()
        .next_back()
        .map(|(index, _)| index)
        .unwrap_or(0)
}

fn next_char(text: &str, offset: usize) -> usize {
    let offset = text.floor_char_boundary(offset.min(text.len()));
    text[offset..]
        .chars()
        .next()
        .map(|ch| offset + ch.len_utf8())
        .unwrap_or(text.len())
}

fn from_utf16(text: &str, utf16_offset: usize) -> usize {
    let mut utf16_count = 0;
    for (index, ch) in text.char_indices() {
        if utf16_count >= utf16_offset {
            return index;
        }
        utf16_count += ch.len_utf16();
    }
    text.len()
}

fn to_utf16(text: &str, byte_offset: usize) -> usize {
    let end = text.floor_char_boundary(byte_offset.min(text.len()));
    text[..end].chars().map(|ch| ch.len_utf16()).sum()
}

#[cfg(test)]
mod tests {
    use super::{caret_on, paste_text, visual_lines};

    #[test]
    fn a_paste_keeps_line_breaks() -> Result<(), String> {
        let text = paste_text("one\r\ntwo").ok_or("the paste was empty")?;
        if text != "one\ntwo" {
            return Err(text);
        }
        if paste_text("\r").is_some() {
            return Err("a bare return was kept".to_string());
        }
        let rows = visual_lines("a\nb\n");
        if rows.len() != 3 || rows[0].1 != "a" || rows[1].1 != "b" || !rows[2].1.is_empty() {
            return Err(format!("rows were {rows:?}"));
        }
        if caret_on(&rows, 2) != 1 {
            return Err("the caret stayed on the first line".to_string());
        }
        Ok(())
    }
}
