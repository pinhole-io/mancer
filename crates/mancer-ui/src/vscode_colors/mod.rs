// Copyright (c) 2026 Nick <nick@nyoung.dev> (https://github.com/Bioto)
//
// Adapted from Runebook. The Runebook source is MIT.
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.

//! Map a VS Code `colors` object and `tokenColors` onto a GPUI Kit theme.

use gpui_kit::SharedString;
use gpui_kit::component::highlighter::HighlightThemeStyle;
use gpui_kit::component::{Colorize, ThemeConfig, try_parse_color};
use serde_json::{Map, Value};

mod rule;

#[cfg(test)]
pub(crate) use rule::scope_score;
use rule::{copy, copy_first, highlight_style, token_rules};

/// Dark terminal inks used when a dark theme omits `terminal.ansi*`.
pub(crate) const DARK_ANSI: [u32; 16] = [
    0x18181b, 0xf0b4b4, 0x86efac, 0xfcd34d, 0x93c5fd, 0xd8b4fe, 0x67e8f9, 0xe4e4e7, 0x71717a,
    0xfca5a5, 0x4ade80, 0xfde68a, 0xbfdbfe, 0xe9d5ff, 0xa5f3fc, 0xfafafa,
];

/// Light terminal inks. A light theme must not keep the dark palette.
pub(crate) const LIGHT_ANSI: [u32; 16] = [
    0x24292f, 0xcf222e, 0x116329, 0x4d2d00, 0x0969da, 0x8250df, 0x1b7c83, 0x6e7781, 0x57606a,
    0xa40e26, 0x1a7f37, 0x633c01, 0x218bff, 0xa475f9, 0x3192aa, 0x8c959f,
];

const ANSI_KEYS: [&str; 16] = [
    "terminal.ansiBlack",
    "terminal.ansiRed",
    "terminal.ansiGreen",
    "terminal.ansiYellow",
    "terminal.ansiBlue",
    "terminal.ansiMagenta",
    "terminal.ansiCyan",
    "terminal.ansiWhite",
    "terminal.ansiBrightBlack",
    "terminal.ansiBrightRed",
    "terminal.ansiBrightGreen",
    "terminal.ansiBrightYellow",
    "terminal.ansiBrightBlue",
    "terminal.ansiBrightMagenta",
    "terminal.ansiBrightCyan",
    "terminal.ansiBrightWhite",
];

/// ANSI colors from `terminal.ansi*`, when the file sets at least one.
pub(crate) fn terminal_palette(colors: &Map<String, Value>) -> Option<[u32; 16]> {
    let mut any = false;
    let mut out = [0u32; 16];
    for (index, key) in ANSI_KEYS.iter().enumerate() {
        let Some(raw) = colors.get(*key).and_then(Value::as_str) else {
            continue;
        };
        let Some(value) = parse_rgb_u32(raw) else {
            continue;
        };
        out[index] = value;
        any = true;
    }
    if !any {
        return None;
    }
    // Missing slots stay 0 here. The caller fills them from the mode palette.
    Some(out)
}

pub(crate) fn parse_rgb_u32(raw: &str) -> Option<u32> {
    if try_parse_color(raw).is_err() {
        return None;
    }
    let hex = raw.trim().strip_prefix('#')?;
    let body = match hex.len() {
        6 => hex,
        8 => &hex[..6],
        _ => return None,
    };
    u32::from_str_radix(body, 16).ok()
}

/// Fill unset ANSI slots from `fallback`. `present` marks colors the file set.
pub(crate) fn finish_palette(
    raw: [u32; 16],
    colors: &Map<String, Value>,
    fallback: [u32; 16],
) -> [u32; 16] {
    let mut out = raw;
    for (index, key) in ANSI_KEYS.iter().enumerate() {
        let set = colors
            .get(*key)
            .and_then(Value::as_str)
            .and_then(parse_rgb_u32)
            .is_some();
        if !set {
            out[index] = fallback[index];
        }
    }
    out
}

/// Paint `colors` and `tokenColors` onto `config`.
pub(crate) fn paint(config: &mut ThemeConfig, colors: &Map<String, Value>, tokens: Option<&Value>) {
    let rules = token_rules(tokens);
    config.highlight = Some(highlight_style(colors, &rules));
    apply_colors(config, colors);
}

fn apply_colors(config: &mut ThemeConfig, colors: &Map<String, Value>) {
    let slots = &mut config.colors;
    // The dock paints `tab_bar` behind every split. That surface is the note.
    copy(
        colors,
        "editor.background",
        &mut [&mut slots.background, &mut slots.tab_bar],
    );
    copy(colors, "editor.foreground", &mut [&mut slots.foreground]);
    copy(colors, "editorCursor.foreground", &mut [&mut slots.caret]);
    copy(
        colors,
        "editor.selectionBackground",
        &mut [&mut slots.selection],
    );
    copy(colors, "sideBar.background", &mut [&mut slots.sidebar]);
    copy(
        colors,
        "sideBar.foreground",
        &mut [&mut slots.sidebar_foreground],
    );
    copy(colors, "sideBar.border", &mut [&mut slots.sidebar_border]);
    copy(
        colors,
        "list.activeSelectionBackground",
        &mut [
            &mut slots.list_active,
            &mut slots.table_active,
            &mut slots.sidebar_accent,
        ],
    );
    copy(
        colors,
        "list.activeSelectionForeground",
        &mut [&mut slots.sidebar_accent_foreground],
    );
    copy(
        colors,
        "list.hoverBackground",
        &mut [&mut slots.list_hover, &mut slots.table_hover],
    );
    copy(
        colors,
        "list.inactiveSelectionBackground",
        &mut [&mut slots.list_even, &mut slots.table_even],
    );
    copy(
        colors,
        "titleBar.activeBackground",
        &mut [&mut slots.title_bar],
    );
    copy(
        colors,
        "titleBar.border",
        &mut [&mut slots.title_bar_border],
    );
    copy(colors, "statusBar.background", &mut [&mut slots.status_bar]);
    copy(
        colors,
        "statusBar.border",
        &mut [&mut slots.status_bar_border],
    );
    copy(colors, "tab.activeBackground", &mut [&mut slots.tab_active]);
    copy(colors, "tab.inactiveBackground", &mut [&mut slots.tab]);
    copy(
        colors,
        "tab.activeForeground",
        &mut [&mut slots.tab_active_foreground],
    );
    copy(
        colors,
        "tab.inactiveForeground",
        &mut [&mut slots.tab_foreground],
    );
    copy(
        colors,
        "editorGroupHeader.tabsBackground",
        &mut [&mut slots.tab_bar_segmented],
    );
    copy(
        colors,
        "button.background",
        &mut [&mut slots.primary, &mut slots.button_primary],
    );
    copy(
        colors,
        "button.foreground",
        &mut [
            &mut slots.primary_foreground,
            &mut slots.button_primary_foreground,
        ],
    );
    copy(
        colors,
        "button.hoverBackground",
        &mut [&mut slots.primary_hover, &mut slots.button_primary_hover],
    );
    copy(
        colors,
        "button.secondaryBackground",
        &mut [&mut slots.secondary, &mut slots.button_secondary],
    );
    copy(
        colors,
        "button.secondaryForeground",
        &mut [
            &mut slots.secondary_foreground,
            &mut slots.button_secondary_foreground,
        ],
    );
    copy(
        colors,
        "button.secondaryHoverBackground",
        &mut [
            &mut slots.secondary_hover,
            &mut slots.button_secondary_hover,
        ],
    );
    copy_first(
        colors,
        &["focusBorder", "contrastBorder", "list.focusOutline"],
        &mut [&mut slots.ring],
    );
    copy_first(
        colors,
        &["panel.border", "widget.border", "editorGroup.border"],
        &mut [&mut slots.border, &mut slots.window_border],
    );
    copy_first(
        colors,
        &["input.border", "checkbox.border", "dropdown.border"],
        &mut [&mut slots.input],
    );
    copy_first(
        colors,
        &[
            "editorWidget.background",
            "dropdown.background",
            "menu.background",
        ],
        &mut [&mut slots.popover],
    );
    copy_first(
        colors,
        &[
            "editorWidget.foreground",
            "dropdown.foreground",
            "menu.foreground",
        ],
        &mut [&mut slots.popover_foreground],
    );
    copy(colors, "textLink.foreground", &mut [&mut slots.link]);
    copy(
        colors,
        "textLink.activeForeground",
        &mut [&mut slots.link_active],
    );
    copy(
        colors,
        "descriptionForeground",
        &mut [&mut slots.muted_foreground],
    );
    // The window paints `danger` as text and icons. The error fill is too dark for that.
    copy_first(
        colors,
        &["editorError.foreground", "errorForeground"],
        &mut [&mut slots.danger],
    );
    copy_first(
        colors,
        &["editor.background", "button.foreground"],
        &mut [&mut slots.danger_foreground],
    );
    copy_first(
        colors,
        &["editorWarning.foreground"],
        &mut [&mut slots.warning],
    );
    copy_first(
        colors,
        &["editorInfo.foreground", "textLink.foreground"],
        &mut [&mut slots.info],
    );
    copy_first(
        colors,
        &[
            "gitDecoration.addedResourceForeground",
            "terminal.ansiGreen",
        ],
        &mut [&mut slots.success],
    );
    copy_first(
        colors,
        &["menu.selectionBackground", "list.activeSelectionBackground"],
        &mut [&mut slots.accent],
    );
    copy_first(
        colors,
        &[
            "menu.selectionForeground",
            "list.activeSelectionForeground",
            "editor.foreground",
        ],
        &mut [&mut slots.accent_foreground],
    );
    copy_first(
        colors,
        &["input.background", "list.hoverBackground"],
        &mut [&mut slots.muted],
    );
    copy_first(
        colors,
        &[
            "input.background",
            "checkbox.background",
            "list.hoverBackground",
        ],
        &mut [&mut slots.switch],
    );
    copy(colors, "editor.foreground", &mut [&mut slots.switch_thumb]);
    copy_first(
        colors,
        &["textLink.activeForeground", "textLink.foreground"],
        &mut [&mut slots.link_hover],
    );
    copy(
        colors,
        "scrollbarSlider.background",
        &mut [&mut slots.scrollbar_thumb],
    );
    copy(
        colors,
        "scrollbarSlider.hoverBackground",
        &mut [&mut slots.scrollbar_thumb_hover],
    );
}
