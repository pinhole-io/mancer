use super::*;

impl TerminalView {
    pub(super) fn cell_at(&self, position: UiPoint<Pixels>) -> Option<usize> {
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

    pub(super) fn selected_text(&self) -> Option<String> {
        let range = self.selection.clone()?;
        let text = selection_text(&self.term, self.cols, range);
        (!text.is_empty()).then_some(text)
    }

    pub(super) fn copy_selection(&self, cx: &mut Context<Self>) {
        if let Some(text) = self.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    pub(super) fn paste_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if text.is_empty() || self.exited.is_some() || self.id.is_none() {
            return;
        }
        let bracketed = self.term.mode().contains(TermMode::BRACKETED_PASTE);
        self.send(bracket_paste(text, bracketed), cx);
    }

    pub(super) fn paste_clipboard(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.paste_text(&text, cx);
        }
    }

    pub(super) fn paste_primary(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = crate::clipboard::read_primary_or_clipboard(cx) {
            self.paste_text(&text, cx);
        }
    }

    pub(super) fn on_copy(&mut self, _: &Copy, _window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_text().is_some() {
            self.copy_selection(cx);
            cx.stop_propagation();
        } else {
            cx.propagate();
        }
    }

    pub(super) fn on_paste(&mut self, _: &Paste, _window: &mut Window, cx: &mut Context<Self>) {
        self.paste_clipboard(cx);
        cx.stop_propagation();
    }

    pub(super) fn on_interrupt(
        &mut self,
        _: &SendInterrupt,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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

impl PaintCell {
    pub(super) fn from_indexed(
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

pub(super) fn color_of(color: Color, foreground: bool, palette: &TermPalette) -> Rgba {
    match color {
        Color::Named(named) => named_color(named, foreground, palette),
        Color::Spec(rgb) => style_rgb(rgb.r, rgb.g, rgb.b),
        Color::Indexed(index) => ansi256(index),
    }
}

pub(super) fn named_color(named: NamedColor, _foreground: bool, palette: &TermPalette) -> Rgba {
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

pub(super) fn style_rgb(red: u8, green: u8, blue: u8) -> Rgba {
    gpui::rgb((u32::from(red) << 16) | (u32::from(green) << 8) | u32::from(blue))
}

pub(super) fn back_quads(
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

pub(super) fn shape_cells(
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

pub(super) fn same_ink(left: &PaintCell, right: &PaintCell) -> bool {
    left.fg == right.fg
        && left.bold == right.bold
        && left.italic == right.italic
        && left.underline == right.underline
}

pub(super) fn shape_run(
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

pub(super) fn mono(window: &mut Window, bold: bool) -> gpui::Font {
    let mut font = window.text_style().font();
    let family = crate::theme::mono_family();
    font.family = if family.is_empty() {
        "monospace".into()
    } else {
        family.into()
    };
    if bold {
        font.weight = gpui::FontWeight::BOLD;
    }
    font
}

pub(super) fn selection_text(term: &Term<VoidListener>, cols: u16, range: Range<usize>) -> String {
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
