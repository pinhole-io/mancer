//! Code editor. One rope per open file, painted a screen at a time.

use std::ops::Range;
use std::sync::OnceLock;

use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, Element, ElementId, ElementInputHandler,
    Entity, EntityInputHandler, EventEmitter, FocusHandle, Focusable, GlobalElementId, Hsla,
    InspectorElementId, IntoElement, KeyDownEvent, LayoutId, MouseButton, MouseDownEvent,
    MouseMoveEvent, PaintQuad, Pixels, Point, ScrollDelta, ScrollWheelEvent, ShapedLine,
    SharedString, Style, TextRun, UTF16Selection, UnderlineStyle, Window, deferred, div, fill,
    point, prelude::*, px, relative, size,
};
use ropey::Rope;

use crate::style;

use super::highlight::{self, Ink};

const UNDO_CAP: usize = 64;
const GUTTER: f32 = 52.;

pub(crate) enum EditorEvent {
    Save {
        path: String,
        text: String,
        version: Option<String>,
    },
    Reload {
        path: String,
    },
    /// The last file tab closed. The editor pane should leave the layout.
    PaneClosed,
}

pub(crate) struct CodeEditor {
    focus: FocusHandle,
    tabs: Vec<FileTab>,
    active: usize,
    conflict: Option<String>,
    status: String,
    force: Vec<String>,
    selecting: bool,
    view_lines: usize,
    laid: Vec<LaidLine>,
    line_height: Pixels,
    origin: Option<Point<Pixels>>,
    tab_menu: Option<usize>,
    wants_focus: bool,
}

struct FileTab {
    path: String,
    rope: Rope,
    version: String,
    dirty: bool,
    cursor: usize,
    anchor: usize,
    scroll: usize,
    ink: Vec<Vec<Ink>>,
    undo: Vec<Snap>,
    redo: Vec<Snap>,
    pending: Option<String>,
}

struct Snap {
    text: String,
    cursor: usize,
    anchor: usize,
}

struct LaidLine {
    line: usize,
    start: usize,
    shaped: ShapedLine,
}

impl EventEmitter<EditorEvent> for CodeEditor {}

impl CodeEditor {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            tabs: Vec::new(),
            active: 0,
            conflict: None,
            status: String::new(),
            force: Vec::new(),
            selecting: false,
            view_lines: 24,
            laid: Vec::new(),
            line_height: px(0.),
            origin: None,
            tab_menu: None,
            wants_focus: false,
        }
    }

    pub(crate) fn open_file(
        &mut self,
        path: &str,
        text: &str,
        version: &str,
        cx: &mut Context<Self>,
    ) {
        let force = self.force.iter().position(|item| item == path);
        if let Some(index) = force {
            self.force.remove(index);
        }
        if let Some(index) = self.tabs.iter().position(|tab| tab.path == path) {
            let tab = &self.tabs[index];
            if tab.dirty && tab.version != version && force.is_none() {
                self.active = index;
                self.conflict = Some(path.to_string());
                self.status = "the file changed".to_string();
                cx.notify();
                return;
            }
            if !tab.dirty || force.is_some() {
                self.tabs[index] = FileTab::open(path, text, version);
            }
            self.active = index;
        } else {
            self.tabs.push(FileTab::open(path, text, version));
            self.active = self.tabs.len() - 1;
        }
        self.conflict = None;
        self.status.clear();
        self.wants_focus = true;
        cx.notify();
    }

    pub(crate) fn note_written(&mut self, path: &str, version: &str, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.path == path) else {
            return;
        };
        tab.version = version.to_string();
        if tab.pending.as_deref() == Some(tab.rope.to_string().as_str()) {
            tab.dirty = false;
            tab.pending = None;
        }
        self.conflict = None;
        self.status = "saved".to_string();
        cx.notify();
    }

    pub(crate) fn has_file(&self) -> bool {
        !self.tabs.is_empty()
    }

    pub(crate) fn note_failed(&mut self, path: &str, message: &str, cx: &mut Context<Self>) {
        if self.tabs.iter().any(|tab| tab.path == path) {
            self.status = message.to_string();
            if message == "the file changed" {
                self.conflict = Some(path.to_string());
            }
            cx.notify();
        }
    }

    fn tab(&self) -> Option<&FileTab> {
        self.tabs.get(self.active)
    }

    fn tab_mut(&mut self) -> Option<&mut FileTab> {
        self.tabs.get_mut(self.active)
    }

    fn after_edit(&mut self) {
        if let Some(tab) = self.tab_mut() {
            tab.recolor();
            tab.dirty = true;
        }
        self.follow();
        self.status.clear();
    }

    fn follow(&mut self) {
        let view = self.view_lines.max(1);
        let Some(tab) = self.tab_mut() else {
            return;
        };
        let line = tab.rope.char_to_line(tab.cursor.min(tab.rope.len_chars()));
        if line < tab.scroll {
            tab.scroll = line;
        } else if line >= tab.scroll + view {
            tab.scroll = line + 1 - view;
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if self.tab().is_none() {
            return;
        }
        let key = event.keystroke.key.to_ascii_lowercase();
        let mods = &event.keystroke.modifiers;
        if mods.secondary() && !mods.shift && !mods.alt && (key == "b" || key == "`") {
            return;
        }
        let handled = self.handle_key(&key, mods.secondary(), mods.shift, mods.alt, cx);
        if handled {
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn handle_key(
        &mut self,
        key: &str,
        secondary: bool,
        shift: bool,
        alt: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if alt {
            return false;
        }
        if !secondary && shift && key == "insert" {
            self.paste(cx);
            return true;
        }
        if secondary && self.handle_chord(key, shift, cx) {
            return true;
        }
        let page = self.view_lines.max(1) as isize;
        let Some(tab) = self.tab_mut() else {
            return false;
        };
        let handled = match key {
            "left" if secondary => tab.move_word(-1, shift),
            "right" if secondary => tab.move_word(1, shift),
            "home" if secondary => tab.move_to_edge(true, shift),
            "end" if secondary => tab.move_to_edge(false, shift),
            "backspace" if secondary => tab.delete_word(-1),
            "delete" if secondary => tab.delete_word(1),
            "left" => tab.move_by(-1, shift),
            "right" => tab.move_by(1, shift),
            "up" => tab.move_line(-1, shift),
            "down" => tab.move_line(1, shift),
            "home" => tab.move_home(shift),
            "end" => tab.move_end(shift),
            "pageup" => tab.move_line(-page, shift),
            "pagedown" => tab.move_line(page, shift),
            "backspace" => tab.backspace(),
            "delete" => tab.delete(),
            "enter" => tab.insert("\n"),
            "tab" if shift => tab.outdent(),
            "tab" => tab.insert("  "),
            _ => false,
        };
        if !handled {
            return false;
        }
        if matches!(key, "backspace" | "delete" | "enter" | "tab") {
            self.after_edit();
        } else {
            self.follow();
        }
        true
    }

    fn handle_chord(&mut self, key: &str, shift: bool, cx: &mut Context<Self>) -> bool {
        match key {
            "s" if !shift => self.save(false, cx),
            "z" if shift => self.redo(),
            "z" => self.undo(),
            "y" if !shift => self.redo(),
            "a" if !shift => self.select_all(),
            "c" if !shift => self.copy(cx),
            "x" if !shift => self.cut(cx),
            "v" if !shift => self.paste(cx),
            "l" if !shift => self.select_line(),
            _ => return false,
        }
        true
    }

    fn close_index(&mut self, index: usize, cut: TabCut, cx: &mut Context<Self>) -> bool {
        let closed = close_tabs(&mut self.tabs, &mut self.active, index, cut);
        if closed {
            self.tab_menu = None;
            if self.tabs.is_empty() {
                cx.emit(EditorEvent::PaneClosed);
            }
        }
        closed
    }

    fn save(&mut self, overwrite: bool, cx: &mut Context<Self>) {
        let Some(tab) = self.tab_mut() else {
            return;
        };
        let text = tab.rope.to_string();
        tab.pending = Some(text.clone());
        let version = if overwrite {
            None
        } else {
            Some(tab.version.clone())
        };
        let path = tab.path.clone();
        cx.emit(EditorEvent::Save {
            path,
            text,
            version,
        });
    }

    fn undo(&mut self) {
        let changed = self.tab_mut().is_some_and(FileTab::undo);
        if changed {
            self.after_edit();
        }
    }

    fn redo(&mut self) {
        let changed = self.tab_mut().is_some_and(FileTab::redo);
        if changed {
            self.after_edit();
        }
    }

    fn select_all(&mut self) {
        if let Some(tab) = self.tab_mut() {
            tab.select_all();
        }
        self.follow();
    }

    fn select_line(&mut self) {
        if let Some(tab) = self.tab_mut() {
            tab.select_line();
        }
        self.follow();
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        let Some(text) = self.tab().and_then(FileTab::copy_text) else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }

    fn cut(&mut self, cx: &mut Context<Self>) {
        let empty = self.tab().is_some_and(|tab| tab.cursor == tab.anchor);
        if empty && let Some(tab) = self.tab_mut() {
            tab.select_line();
        }
        self.copy(cx);
        if let Some(tab) = self.tab_mut()
            && tab.cursor != tab.anchor
        {
            tab.insert("");
            self.after_edit();
        }
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        if let Some(tab) = self.tab_mut() {
            tab.insert(&text);
            self.after_edit();
        }
    }

    fn place(&mut self, point: Point<Pixels>, extend: bool) {
        let Some(origin) = self.origin else {
            return;
        };
        if self.line_height == px(0.) {
            return;
        }
        let local_y = f32::from(point.y) - f32::from(origin.y);
        let local_x = f32::from(point.x) - f32::from(origin.x) - GUTTER;
        let row = (local_y / f32::from(self.line_height)).floor().max(0.) as usize;
        let row = row.min(self.laid.len().saturating_sub(1));
        let Some(laid) = self.laid.get(row) else {
            return;
        };
        let start = laid.start;
        let line = laid.line;
        let byte = laid
            .shaped
            .index_for_x(px(local_x.max(0.)))
            .unwrap_or(laid.shaped.len());
        let line_text = self
            .tab()
            .map(|tab| tab.line_string(line))
            .unwrap_or_default();
        let chars = line_text
            .get(..byte.min(line_text.len()))
            .unwrap_or("")
            .chars()
            .count();
        if let Some(tab) = self.tab_mut() {
            let cursor = (start + chars).min(tab.rope.len_chars());
            tab.move_to(cursor, extend);
        }
    }

    fn on_scroll(&mut self, event: &ScrollWheelEvent, cx: &mut Context<Self>) {
        let lines = match event.delta {
            ScrollDelta::Lines(delta) => delta.y.round() as isize,
            ScrollDelta::Pixels(delta) => {
                let height = f32::from(self.line_height).max(1.);
                (f32::from(delta.y) / height).round() as isize
            }
        };
        if let Some(tab) = self.tab_mut() {
            let next = tab.scroll as isize - lines;
            let max = tab.rope.len_lines().saturating_sub(1);
            tab.scroll = next.clamp(0, max as isize) as usize;
            cx.notify();
        }
    }
}

impl FileTab {
    fn open(path: &str, text: &str, version: &str) -> Self {
        let mut tab = Self {
            path: path.to_string(),
            rope: Rope::from_str(text),
            version: version.to_string(),
            dirty: false,
            cursor: 0,
            anchor: 0,
            scroll: 0,
            ink: Vec::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            pending: None,
        };
        tab.recolor();
        tab
    }

    fn recolor(&mut self) {
        self.ink = highlight::color_lines(&self.path, &self.rope.to_string());
    }

    fn selected_range(&self) -> Range<usize> {
        let start = self.cursor.min(self.anchor);
        let end = self.cursor.max(self.anchor).min(self.rope.len_chars());
        start..end
    }

    fn selected_text(&self) -> Option<String> {
        let range = self.selected_range();
        if range.start == range.end {
            return None;
        }
        Some(self.rope.slice(range).to_string())
    }

    fn push_undo(&mut self) {
        self.undo.push(Snap {
            text: self.rope.to_string(),
            cursor: self.cursor,
            anchor: self.anchor,
        });
        if self.undo.len() > UNDO_CAP {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    fn restore(&mut self, snap: Snap) {
        self.rope = Rope::from_str(&snap.text);
        self.cursor = snap.cursor.min(self.rope.len_chars());
        self.anchor = snap.anchor.min(self.rope.len_chars());
    }

    fn undo(&mut self) -> bool {
        let Some(snap) = self.undo.pop() else {
            return false;
        };
        let current = Snap {
            text: self.rope.to_string(),
            cursor: self.cursor,
            anchor: self.anchor,
        };
        self.redo.push(current);
        self.restore(snap);
        true
    }

    fn redo(&mut self) -> bool {
        let Some(snap) = self.redo.pop() else {
            return false;
        };
        self.undo.push(Snap {
            text: self.rope.to_string(),
            cursor: self.cursor,
            anchor: self.anchor,
        });
        self.restore(snap);
        true
    }

    fn insert(&mut self, text: &str) -> bool {
        self.push_undo();
        let range = self.selected_range();
        let text = if text == "\n" {
            let indent = self.indent_of(self.rope.char_to_line(range.start));
            format!("\n{indent}")
        } else {
            text.to_string()
        };
        self.rope.remove(range.clone());
        self.rope.insert(range.start, &text);
        self.cursor = range.start + text.chars().count();
        self.anchor = self.cursor;
        self.dirty = true;
        true
    }

    fn indent_of(&self, line: usize) -> String {
        self.line_string(line)
            .chars()
            .take_while(|ch| *ch == ' ' || *ch == '\t')
            .collect()
    }

    fn backspace(&mut self) -> bool {
        if self.cursor != self.anchor {
            return self.insert("");
        }
        if self.cursor == 0 {
            return false;
        }
        self.push_undo();
        let end = self.cursor;
        let start = prev_char(end);
        self.rope.remove(start..end);
        self.cursor = start;
        self.anchor = start;
        self.dirty = true;
        true
    }

    fn delete(&mut self) -> bool {
        if self.cursor != self.anchor {
            return self.insert("");
        }
        if self.cursor >= self.rope.len_chars() {
            return false;
        }
        self.anchor = self.cursor + 1;
        self.insert("")
    }

    fn outdent(&mut self) -> bool {
        let line = self
            .rope
            .char_to_line(self.cursor.min(self.rope.len_chars()));
        let start = self.rope.line_to_char(line);
        let text = self.line_string(line);
        let remove = text.chars().take_while(|ch| *ch == ' ').take(2).count();
        if remove == 0 {
            return false;
        }
        self.push_undo();
        self.rope.remove(start..start + remove);
        self.cursor = self.cursor.saturating_sub(remove).max(start);
        self.anchor = self.cursor;
        self.dirty = true;
        true
    }

    fn move_to(&mut self, cursor: usize, extend: bool) {
        self.cursor = cursor.min(self.rope.len_chars());
        if !extend {
            self.anchor = self.cursor;
        }
    }

    fn move_by(&mut self, delta: isize, extend: bool) -> bool {
        if !extend && self.cursor != self.anchor {
            let edge = if delta < 0 {
                self.cursor.min(self.anchor)
            } else {
                self.cursor.max(self.anchor)
            };
            self.move_to(edge, false);
            return true;
        }
        let next = if delta < 0 {
            prev_char(self.cursor)
        } else {
            (self.cursor + 1).min(self.rope.len_chars())
        };
        self.move_to(next, extend);
        true
    }

    fn move_line(&mut self, delta: isize, extend: bool) -> bool {
        let line = self
            .rope
            .char_to_line(self.cursor.min(self.rope.len_chars()));
        let column = self.cursor - self.rope.line_to_char(line);
        let next = (line as isize + delta).max(0) as usize;
        let next = next.min(self.rope.len_lines().saturating_sub(1));
        let start = self.rope.line_to_char(next);
        let end = line_limit(&self.rope, next);
        self.move_to(start + column.min(end - start), extend);
        true
    }

    fn move_home(&mut self, extend: bool) -> bool {
        let line = self
            .rope
            .char_to_line(self.cursor.min(self.rope.len_chars()));
        self.move_to(self.rope.line_to_char(line), extend);
        true
    }

    fn move_end(&mut self, extend: bool) -> bool {
        let line = self
            .rope
            .char_to_line(self.cursor.min(self.rope.len_chars()));
        self.move_to(line_limit(&self.rope, line), extend);
        true
    }

    fn line_string(&self, line: usize) -> String {
        if self.rope.len_lines() == 0 {
            return String::new();
        }
        let line = line.min(self.rope.len_lines() - 1);
        let mut text = self.rope.line(line).to_string();
        if text.ends_with('\n') {
            text.pop();
        }
        if text.ends_with('\r') {
            text.pop();
        }
        text
    }

    fn caret(&self) -> (usize, usize) {
        let cursor = self.cursor.min(self.rope.len_chars());
        let line = self.rope.char_to_line(cursor);
        (line, cursor - self.rope.line_to_char(line))
    }

    fn select_all(&mut self) {
        self.anchor = 0;
        self.cursor = self.rope.len_chars();
    }

    fn select_line(&mut self) {
        let bounds = self.line_bounds();
        self.anchor = bounds.start;
        self.cursor = bounds.end;
    }

    fn copy_text(&self) -> Option<String> {
        if let Some(text) = self.selected_text() {
            return Some(text);
        }
        let bounds = self.line_bounds();
        if bounds.is_empty() {
            return None;
        }
        Some(self.rope.slice(bounds).to_string())
    }

    fn line_bounds(&self) -> Range<usize> {
        let len = self.rope.len_chars();
        if len == 0 {
            return 0..0;
        }
        let line = self.rope.char_to_line(self.cursor.min(len));
        let start = self.rope.line_to_char(line);
        let end = if line + 1 >= self.rope.len_lines() {
            len
        } else {
            self.rope.line_to_char(line + 1)
        };
        start..end
    }

    fn move_word(&mut self, delta: isize, extend: bool) -> bool {
        let len = self.rope.len_chars();
        let mut cursor = self.cursor.min(len);
        if delta < 0 {
            while cursor > 0 && !word_char(self.rope.char(cursor - 1)) {
                cursor -= 1;
            }
            while cursor > 0 && word_char(self.rope.char(cursor - 1)) {
                cursor -= 1;
            }
        } else {
            while cursor < len && !word_char(self.rope.char(cursor)) {
                cursor += 1;
            }
            while cursor < len && word_char(self.rope.char(cursor)) {
                cursor += 1;
            }
        }
        self.move_to(cursor, extend);
        true
    }

    fn move_to_edge(&mut self, start: bool, extend: bool) -> bool {
        let cursor = if start { 0 } else { self.rope.len_chars() };
        self.move_to(cursor, extend);
        true
    }

    fn delete_word(&mut self, delta: isize) -> bool {
        if self.cursor != self.anchor {
            return self.insert("");
        }
        self.move_word(delta, true);
        if self.cursor == self.anchor {
            return false;
        }
        self.insert("")
    }
}

fn word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

fn prev_char(index: usize) -> usize {
    index.saturating_sub(1)
}

fn line_limit(rope: &Rope, line: usize) -> usize {
    let start = rope.line_to_char(line);
    if line + 1 >= rope.len_lines() {
        return rope.len_chars();
    }
    let next = rope.line_to_char(line + 1);
    if next > start { next - 1 } else { start }
}

impl Focusable for CodeEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for CodeEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.wants_focus {
            self.focus.focus(window);
            self.wants_focus = false;
        }
        let focused = self.focus.is_focused(window);
        let mut column = div()
            .key_context("CodeEditor")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(style::canvas())
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.focus.focus(window);
                    this.selecting = true;
                    this.place(event.position, event.modifiers.shift);
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if this.selecting && event.dragging() {
                    this.place(event.position, true);
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.selecting = false;
                    cx.notify();
                }),
            )
            .on_scroll_wheel(cx.listener(|this, event, _, cx| this.on_scroll(event, cx)));
        column = column.child(tab_strip(cx, &self.tabs, self.active, self.tab_menu));
        if let Some(path) = self.conflict.clone() {
            column = column.child(conflict_bar(cx, path));
        }
        column = column.child(
            div()
                .flex_1()
                .min_h(px(0.))
                .cursor(CursorStyle::IBeam)
                .child(EditorElement {
                    editor: cx.entity(),
                    focused,
                }),
        );
        column.child(status_bar(self))
    }
}

fn tab_strip(
    cx: &mut Context<CodeEditor>,
    tabs: &[FileTab],
    active: usize,
    menu: Option<usize>,
) -> gpui::Div {
    let mut row = div()
        .h(style::bar())
        .min_h(style::bar())
        .flex()
        .items_center()
        .gap_1()
        .px_1()
        .border_b_1()
        .border_color(style::border());
    if tabs.is_empty() {
        return row.child(style::meta("No file"));
    }
    for (index, tab) in tabs.iter().enumerate() {
        let name = tab
            .path
            .rsplit('/')
            .next()
            .unwrap_or(tab.path.as_str())
            .to_string();
        let label: SharedString = if tab.dirty {
            format!("{name} •").into()
        } else {
            name.into()
        };
        let on = index == active;
        let mut face = div()
            .relative()
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .h(px(24.))
            .rounded(px(6.))
            .bg(if on {
                style::selected()
            } else {
                style::canvas()
            })
            .child(style::line_ink(label).text_xs())
            .child(style::mark_button(
                SharedString::from(format!("tab-close-{index}")),
                "×",
                false,
                cx.listener(move |editor, _, _, cx| {
                    editor.close_index(index, TabCut::One, cx);
                    cx.stop_propagation();
                    cx.notify();
                }),
            ))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |editor, _, window, cx| {
                    editor.active = index;
                    editor.tab_menu = None;
                    editor.focus.focus(window);
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |editor, _, window, cx| {
                    editor.tab_menu = Some(index);
                    editor.focus.focus(window);
                    cx.stop_propagation();
                    cx.notify();
                }),
            );
        if menu == Some(index) {
            face = face.child(tab_menu(cx, index, tabs.len()));
        }
        row = row.child(face);
    }
    row.child(div().flex_1().min_w(px(0.)))
        .child(style::mark_button(
            "editor-pane-close",
            "×",
            false,
            cx.listener(|editor, _, _, cx| {
                editor.close_index(0, TabCut::All, cx);
                cx.stop_propagation();
                cx.notify();
            }),
        ))
}

#[derive(Clone, Copy)]
enum TabCut {
    One,
    Others,
    Left,
    Right,
    All,
}

fn close_tabs(tabs: &mut Vec<FileTab>, active: &mut usize, index: usize, cut: TabCut) -> bool {
    if tabs.is_empty() || (index >= tabs.len() && !matches!(cut, TabCut::All)) {
        return false;
    }
    let active_path = tabs.get(*active).map(|tab| tab.path.clone());
    let clicked_path = tabs.get(index).map(|tab| tab.path.clone());
    let kept = std::mem::take(tabs);
    for (slot, tab) in kept.into_iter().enumerate() {
        let keep = match cut {
            TabCut::One => slot != index,
            TabCut::Others => slot == index,
            TabCut::Left => slot >= index,
            TabCut::Right => slot <= index,
            TabCut::All => false,
        };
        if keep {
            tabs.push(tab);
        }
    }
    *active = tabs
        .iter()
        .position(|tab| Some(&tab.path) == active_path.as_ref())
        .or_else(|| {
            tabs.iter()
                .position(|tab| Some(&tab.path) == clicked_path.as_ref())
        })
        .unwrap_or(0);
    if tabs.is_empty() {
        *active = 0;
    }
    true
}

fn tab_menu(cx: &mut Context<CodeEditor>, index: usize, count: usize) -> impl IntoElement {
    let commands = [
        (TabCut::One, "Close", true),
        (TabCut::Others, "Close others", count > 1),
        (TabCut::Left, "Close to the left", index > 0),
        (TabCut::Right, "Close to the right", index + 1 < count),
        (TabCut::All, "Close all", count > 0),
    ];
    let mut list = div().flex().flex_col();
    for (slot, (cut, label, enabled)) in commands.into_iter().enumerate() {
        if !enabled {
            continue;
        }
        let row_id: SharedString = format!("tab-menu-{index}-{slot}").into();
        list = list.child(style::menu_row(
            row_id,
            label.into(),
            cx.listener(move |editor, _, _, cx| {
                editor.close_index(index, cut, cx);
                cx.stop_propagation();
                cx.notify();
            }),
        ));
    }
    deferred(
        style::popover()
            .id("tab-menu")
            .occlude()
            .absolute()
            .top_full()
            .left(px(0.))
            .mt_1()
            .min_w(px(168.))
            .flex()
            .flex_col()
            .p_1()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|editor, _, _, cx| {
                editor.tab_menu = None;
                cx.notify();
            }))
            .child(list),
    )
}

fn conflict_bar(cx: &mut Context<CodeEditor>, path: String) -> gpui::Div {
    let reload = path;
    div()
        .px_2()
        .py_1()
        .flex()
        .items_center()
        .gap_2()
        .bg(style::raised())
        .child(style::alarm("The file changed on disk."))
        .child(style::text_line(
            "editor-reload".into(),
            "Reload".into(),
            cx.listener(move |editor, _, _, cx| {
                editor.force.push(reload.clone());
                cx.emit(EditorEvent::Reload {
                    path: reload.clone(),
                });
            }),
        ))
        .child(style::text_line(
            "editor-overwrite".into(),
            "Overwrite".into(),
            cx.listener(|editor, _, _, cx| editor.save(true, cx)),
        ))
}

fn status_bar(editor: &CodeEditor) -> gpui::Div {
    let (path, line, column, language) = editor
        .tab()
        .map(|tab| {
            let (line, column) = tab.caret();
            (
                tab.path.clone(),
                line + 1,
                column + 1,
                highlight::language_name(&tab.path),
            )
        })
        .unwrap_or_else(|| (String::new(), 1, 1, "text"));
    let state = if editor.status.is_empty() {
        if editor.tab().is_some_and(|tab| tab.dirty) {
            "edited".to_string()
        } else {
            String::new()
        }
    } else {
        editor.status.clone()
    };
    div()
        .h(px(24.))
        .px_2()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .border_t_1()
        .border_color(style::border())
        .child(style::meta(path).text_xs().truncate())
        .child(
            div()
                .flex()
                .gap_2()
                .child(style::meta(format!("{line}:{column}")))
                .child(style::meta(language))
                .child(style::meta(state)),
        )
}

impl EntityInputHandler for CodeEditor {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let tab = self.tab()?;
        let start = utf16_to_char(&tab.rope, range_utf16.start);
        let end = utf16_to_char(&tab.rope, range_utf16.end).max(start);
        actual_range.replace(char_to_utf16(&tab.rope, start)..char_to_utf16(&tab.rope, end));
        Some(tab.rope.slice(start..end).to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let tab = self.tab()?;
        Some(UTF16Selection {
            range: char_to_utf16(&tab.rope, tab.anchor)..char_to_utf16(&tab.rope, tab.cursor),
            reversed: tab.cursor < tab.anchor,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        None
    }

    fn unmark_text(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {}

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if new_text == "\n" || new_text == "\r" {
            return;
        }
        let Some(tab) = self.tab_mut() else {
            return;
        };
        if let Some(range) = range_utf16 {
            let start = utf16_to_char(&tab.rope, range.start);
            let end = utf16_to_char(&tab.rope, range.end);
            tab.anchor = start;
            tab.cursor = end;
        }
        tab.insert(new_text);
        self.after_edit();
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _new_selected_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.replace_text_in_range(range_utf16, new_text, window, cx);
    }

    fn bounds_for_range(
        &mut self,
        _range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(self.origin.map_or(bounds, |origin| {
            Bounds::new(origin, size(px(1.), self.line_height))
        }))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        self.place(point, false);
        self.tab().map(|tab| char_to_utf16(&tab.rope, tab.cursor))
    }
}

fn utf16_to_char(rope: &Rope, utf16: usize) -> usize {
    let mut units = 0usize;
    for (index, ch) in rope.chars().enumerate() {
        if units >= utf16 {
            return index;
        }
        units += ch.len_utf16();
    }
    rope.len_chars()
}

fn char_to_utf16(rope: &Rope, chars: usize) -> usize {
    rope.chars().take(chars).map(char::len_utf16).sum()
}

struct EditorElement {
    editor: Entity<CodeEditor>,
    focused: bool,
}

struct EditorPaint {
    rows: Vec<PaintRow>,
    selection: Vec<PaintQuad>,
    caret: Option<PaintQuad>,
    active: Option<PaintQuad>,
    line_height: Pixels,
}

struct PaintRow {
    origin_line: usize,
    number: ShapedLine,
    text: ShapedLine,
}

impl IntoElement for EditorElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for EditorElement {
    type RequestLayoutState = ();
    type PrepaintState = EditorPaint;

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
        let _ = window;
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
        let editor = self.editor.read(cx);
        let font_size = window.text_style().font_size.to_pixels(window.rem_size());
        let line_height = window.line_height();
        let view_lines =
            (f32::from(bounds.size.height) / f32::from(line_height).max(1.)).floor() as usize;
        let font = editor_font(window, false);
        let number_font = editor_font(window, false);
        let Some(tab) = editor.tab() else {
            return EditorPaint {
                rows: Vec::new(),
                selection: Vec::new(),
                caret: None,
                active: None,
                line_height,
            };
        };
        let scroll = tab.scroll;
        let total = tab.rope.len_lines().max(1);
        let count = view_lines.max(1).min(total.saturating_sub(scroll).max(1));
        let (caret_line, caret_col) = tab.caret();
        let selected = tab.selected_range();
        let mut rows = Vec::new();
        let mut selection = Vec::new();
        let mut active = None;
        for offset in 0..count {
            let line = scroll + offset;
            if line >= tab.rope.len_lines() {
                break;
            }
            let start = tab.rope.line_to_char(line);
            let text = tab.line_string(line);
            let ink = tab.ink.get(line).cloned().unwrap_or_default();
            let shaped = shape_code(window, &text, &ink, font.clone(), font_size);
            let number = shape_plain(
                window,
                format!("{:>4}", line + 1),
                number_font.clone(),
                font_size,
                style::muted().into(),
            );
            let top = bounds.top() + line_height * offset;
            if line == caret_line {
                active = Some(fill(
                    Bounds::new(
                        point(bounds.left(), top),
                        size(bounds.size.width, line_height),
                    ),
                    style::row_hover(),
                ));
            }
            if let Some(quad) = selection_quad(
                &text,
                start,
                &selected,
                &shaped,
                bounds.left(),
                top,
                line_height,
            ) {
                selection.push(quad);
            }
            rows.push(PaintRow {
                origin_line: line,
                number,
                text: shaped,
            });
        }
        let caret = if self.focused && caret_line >= scroll && caret_line < scroll + count {
            let row = caret_line - scroll;
            let x = rows.get(row).map(|row| {
                let byte = caret_byte(&tab.line_string(caret_line), caret_col);
                row.text.x_for_index(byte)
            });
            Some(fill(
                Bounds::new(
                    point(
                        bounds.left() + px(GUTTER) + x.unwrap_or(px(0.)),
                        bounds.top() + line_height * row,
                    ),
                    size(px(1.5), line_height),
                ),
                style::text(),
            ))
        } else {
            None
        };
        let _ = tab;
        EditorPaint {
            rows,
            selection,
            caret,
            active,
            line_height,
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
        let focus = self.editor.read(cx).focus.clone();
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.editor.clone()),
            cx,
        );
        if let Some(active) = prepaint.active.take() {
            window.paint_quad(active);
        }
        for quad in prepaint.selection.drain(..) {
            window.paint_quad(quad);
        }
        if let Some(caret) = prepaint.caret.take() {
            window.paint_quad(caret);
        }
        let line_height = prepaint.line_height;
        let mut laid = Vec::new();
        for (index, row) in prepaint.rows.iter().enumerate() {
            let top = bounds.top() + line_height * index;
            let _ = row
                .number
                .paint(point(bounds.left() + px(4.), top), line_height, window, cx);
            let _ = row.text.paint(
                point(bounds.left() + px(GUTTER), top),
                line_height,
                window,
                cx,
            );
            laid.push(LaidLine {
                line: row.origin_line,
                start: 0,
                shaped: row.text.clone(),
            });
        }
        let view_lines =
            (f32::from(bounds.size.height) / f32::from(line_height).max(1.)).floor() as usize;
        self.editor.update(cx, |editor, _cx| {
            for laid_line in &mut laid {
                if let Some(tab) = editor.tab() {
                    laid_line.start = tab.rope.line_to_char(laid_line.line);
                }
            }
            editor.laid = laid;
            editor.line_height = line_height;
            editor.origin = Some(bounds.origin);
            editor.view_lines = view_lines.max(1);
        });
    }
}

fn selection_quad(
    text: &str,
    start: usize,
    selected: &Range<usize>,
    shaped: &ShapedLine,
    left: Pixels,
    top: Pixels,
    line_height: Pixels,
) -> Option<PaintQuad> {
    let line_end = start + text.chars().count();
    let from = selected.start.max(start);
    let to = selected.end.min(line_end);
    if from >= to {
        return None;
    }
    let x0 = shaped.x_for_index(caret_byte(text, from - start));
    let x1 = shaped.x_for_index(caret_byte(text, to - start));
    Some(fill(
        Bounds::new(
            point(left + px(GUTTER) + x0, top),
            size((x1 - x0).max(px(1.)), line_height),
        ),
        style::selected(),
    ))
}

fn caret_byte(text: &str, chars: usize) -> usize {
    text.chars().take(chars).map(char::len_utf8).sum()
}

fn shape_code(
    window: &mut Window,
    text: &str,
    ink: &[Ink],
    font: gpui::Font,
    font_size: Pixels,
) -> ShapedLine {
    let shown = visible_line(text);
    let runs = if ink.is_empty() {
        vec![run(shown.len(), font, style::text().into(), false)]
    } else {
        runs_for(&shown, ink, font)
    };
    window
        .text_system()
        .shape_line(shown.into(), font_size, &runs, None)
}

fn visible_line(text: &str) -> String {
    if text.is_empty() {
        return " ".to_string();
    }
    text.chars()
        .map(|ch| if ch == '\n' || ch == '\r' { ' ' } else { ch })
        .collect()
}

fn runs_for(text: &str, ink: &[Ink], font: gpui::Font) -> Vec<TextRun> {
    let mut runs = Vec::new();
    let mut cursor = 0usize;
    for span in ink {
        if span.start > cursor {
            let len = text.get(cursor..span.start).map_or(0, str::len);
            if len > 0 {
                runs.push(run(len, font.clone(), style::text().into(), false));
            }
        }
        let end = span.end.min(text.len());
        let start = span.start.min(end);
        let len = text.get(start..end).map_or(0, str::len);
        if len > 0 {
            runs.push(run(len, font.clone(), span.color.into(), false));
        }
        cursor = end;
    }
    if cursor < text.len() {
        runs.push(run(
            text.len() - cursor,
            font.clone(),
            style::text().into(),
            false,
        ));
    }
    if runs.is_empty() {
        runs.push(run(text.len().max(1), font, style::text().into(), false));
    }
    runs
}

fn shape_plain(
    window: &mut Window,
    text: String,
    font: gpui::Font,
    font_size: Pixels,
    color: Hsla,
) -> ShapedLine {
    let len = text.len();
    window.text_system().shape_line(
        text.into(),
        font_size,
        &[run(len, font, color, false)],
        None,
    )
}

fn run(len: usize, font: gpui::Font, color: Hsla, underline: bool) -> TextRun {
    TextRun {
        len,
        font,
        color,
        background_color: None,
        underline: underline.then(|| UnderlineStyle {
            thickness: px(1.),
            color: Some(color),
            wavy: false,
        }),
        strikethrough: None,
    }
}

fn editor_font(window: &mut Window, bold: bool) -> gpui::Font {
    let mut font = window.text_style().font();
    font.family = editor_family(window);
    font.weight = if bold {
        gpui::FontWeight::BOLD
    } else {
        gpui::FontWeight::NORMAL
    };
    font
}

fn editor_family(window: &Window) -> SharedString {
    static FAMILY: OnceLock<SharedString> = OnceLock::new();
    FAMILY
        .get_or_init(|| calm_family(&window.text_system().all_font_names()))
        .clone()
}

fn calm_family(names: &[String]) -> SharedString {
    const ORDER: &[&str] = &[
        "Ubuntu Sans Mono",
        "Noto Sans Mono",
        "DejaVu Sans Mono",
        "Liberation Mono",
    ];
    for face in ORDER {
        if names.iter().any(|name| name == face) {
            return (*face).into();
        }
    }
    "monospace".into()
}

#[cfg(test)]
mod tests {
    use super::{FileTab, TabCut, calm_family, close_tabs};

    #[test]
    fn typing_undo_and_selection_round_trip() {
        let mut tab = FileTab::open("src/main.rs", "let n = 1;\n", "1:0:10");
        tab.insert("x");
        assert!(tab.rope.to_string().starts_with('x'));
        assert!(tab.dirty);
        assert!(tab.undo());
        assert_eq!(tab.rope.to_string(), "let n = 1;\n");
        tab.move_to(4, false);
        tab.move_to(5, true);
        assert_eq!(tab.selected_text().as_deref(), Some("n"));
        tab.insert("");
        assert_eq!(tab.rope.to_string(), "let  = 1;\n");
    }

    #[test]
    fn a_word_move_and_select_all_cover_the_buffer() {
        let mut tab = FileTab::open("a.rs", "let name = 1;\n", "0");
        tab.move_word(1, false);
        assert_eq!(tab.cursor, 3);
        tab.move_word(1, false);
        assert_eq!(tab.cursor, 8);
        tab.select_all();
        assert_eq!(tab.anchor, 0);
        assert_eq!(tab.cursor, tab.rope.len_chars());
        assert!(tab.copy_text().is_some_and(|text| text.contains("name")));
    }

    #[test]
    fn close_left_keeps_the_clicked_file() {
        let mut tabs = vec![
            FileTab::open("a.rs", "a\n", "0"),
            FileTab::open("b.rs", "b\n", "0"),
            FileTab::open("c.rs", "c\n", "0"),
        ];
        let mut active = 0;
        assert!(close_tabs(&mut tabs, &mut active, 1, TabCut::Left));
        assert_eq!(
            tabs.iter().map(|tab| tab.path.as_str()).collect::<Vec<_>>(),
            ["b.rs", "c.rs"]
        );
        assert_eq!(active, 0);
        assert!(close_tabs(&mut tabs, &mut active, 0, TabCut::All));
        assert!(tabs.is_empty());
    }

    #[test]
    fn a_calm_face_wins_over_the_generic_mono() {
        let names = vec!["DejaVu Sans Mono".into(), "Ubuntu Sans Mono".into()];
        assert_eq!(calm_family(&names).as_ref(), "Ubuntu Sans Mono");
    }

    #[test]
    fn a_painted_line_keeps_the_keyword_and_drops_the_break() {
        let tab = FileTab::open("src/main.rs", "fn main() {}\nlet n = 1;\n", "0");
        let first = tab.line_string(0);
        assert_eq!(first, "fn main() {}");
        assert!(!first.contains('\n'));
        assert!(!tab.line_string(1).contains('\n'));
        let keyword = crate::style::syntax_keyword();
        let marked = tab.ink.first().is_some_and(|line| {
            line.iter()
                .any(|ink| ink.color == keyword && first.get(ink.start..ink.end) == Some("fn"))
        });
        assert!(marked);
    }

    #[test]
    fn enter_keeps_the_indent() {
        let mut tab = FileTab::open("a.rs", "  fn\n", "0");
        tab.move_end(false);
        tab.insert("\n");
        assert!(tab.rope.to_string().contains("\n  "));
    }
}
