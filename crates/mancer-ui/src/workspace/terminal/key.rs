use super::*;

impl TerminalView {
    pub(super) fn on_key(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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

    pub(super) fn send(&mut self, data: Vec<u8>, cx: &mut Context<Self>) {
        if data.is_empty() || self.id.is_none() {
            return;
        }
        cx.emit(TerminalEvent::Write { data });
    }

    pub(super) fn on_scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let lines = match event.delta {
            ScrollDelta::Lines(delta) => delta.y.round() as i32,
            ScrollDelta::Pixels(delta) => (f32::from(delta.y) / 16.).round() as i32,
        };
        if lines != 0 {
            self.term.scroll_display(Scroll::Delta(lines));
            cx.notify();
        }
    }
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

pub(super) fn arrow(letter: u8, app_cursor: bool, shift: bool) -> Vec<u8> {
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
