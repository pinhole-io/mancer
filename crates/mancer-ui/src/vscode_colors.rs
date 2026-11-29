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

fn copy(colors: &Map<String, Value>, key: &str, slots: &mut [&mut Option<SharedString>]) {
    copy_first(colors, &[key], slots);
}

/// Use the first color id that parses. Skip a slot that already has a color.
fn copy_first(colors: &Map<String, Value>, keys: &[&str], slots: &mut [&mut Option<SharedString>]) {
    let Some(raw) = keys.iter().find_map(|key| {
        colors
            .get(*key)
            .and_then(Value::as_str)
            .filter(|raw| try_parse_color(raw).is_ok())
    }) else {
        return;
    };
    let value = SharedString::from(raw.to_string());
    for slot in slots {
        if slot.is_none() {
            **slot = Some(value.clone());
        }
    }
}

/// Probe scope, then the kit syntax slots that use that probe.
const PROBES: &[(&str, &[&str])] = &[
    ("comment.line", &["comment"]),
    ("comment.block.documentation", &["comment.doc"]),
    ("keyword.control", &["keyword"]),
    ("string.quoted", &["string"]),
    ("constant.character.escape", &["string.escape"]),
    ("string.regexp", &["string.regex"]),
    ("constant.numeric", &["number"]),
    ("constant.language", &["boolean", "constant"]),
    ("entity.name.function", &["function"]),
    ("entity.name.type", &["type"]),
    ("variable", &["variable"]),
    ("variable.language", &["variable.special"]),
    ("variable.other.property", &["property"]),
    ("entity.name.tag", &["tag"]),
    ("entity.other.attribute-name", &["attribute"]),
    ("keyword.operator", &["operator"]),
    ("punctuation", &["punctuation"]),
    ("markup.heading", &["title"]),
    ("markup.italic", &["emphasis"]),
    ("markup.bold", &["emphasis.strong"]),
    ("markup.inline.raw", &["text.literal", "text.code.span"]),
    ("markup.underline.link", &["link_text", "link_uri"]),
];

struct TokenRule {
    scopes: Vec<String>,
    foreground: Option<String>,
    font_style: Option<String>,
}

fn token_rules(value: Option<&Value>) -> Vec<TokenRule> {
    let Some(items) = value.and_then(Value::as_array) else {
        return Vec::new();
    };
    items.iter().filter_map(token_rule).collect()
}

fn token_rule(value: &Value) -> Option<TokenRule> {
    let settings = value.get("settings")?;
    let foreground = settings
        .get("foreground")
        .and_then(Value::as_str)
        .map(str::to_string);
    let font_style = settings
        .get("fontStyle")
        .and_then(Value::as_str)
        .map(str::to_string);
    if foreground.is_none() && font_style.is_none() {
        return None;
    }
    let scopes = match value.get("scope")? {
        Value::String(text) => split_scopes(text),
        Value::Array(items) => items
            .iter()
            .filter_map(Value::as_str)
            .flat_map(split_scopes)
            .collect(),
        _ => return None,
    };
    if scopes.is_empty() {
        return None;
    }
    Some(TokenRule {
        scopes,
        foreground,
        font_style,
    })
}

fn split_scopes(text: &str) -> Vec<String> {
    text.split(',')
        .map(str::trim)
        .filter(|scope| !scope.is_empty())
        .map(str::to_string)
        .collect()
}

/// Longest matching scope wins. A later rule wins a tie.
fn best_rule<'a>(rules: &'a [TokenRule], probe: &str) -> Option<&'a TokenRule> {
    let mut best: Option<(usize, usize, &TokenRule)> = None;
    for (index, rule) in rules.iter().enumerate() {
        for scope in &rule.scopes {
            let Some(score) = scope_score(scope, probe) else {
                continue;
            };
            let replace = match best {
                None => true,
                Some((best_score, best_index, _)) => {
                    score > best_score || (score == best_score && index >= best_index)
                }
            };
            if replace {
                best = Some((score, index, rule));
            }
        }
    }
    best.map(|(_, _, rule)| rule)
}

pub(crate) fn scope_score(selector: &str, probe: &str) -> Option<usize> {
    let scope = selector.split_whitespace().next_back()?.trim();
    if scope.is_empty() {
        return None;
    }
    let matches = probe == scope
        || probe
            .strip_prefix(scope)
            .is_some_and(|rest| rest.starts_with('.'));
    if !matches {
        return None;
    }
    Some(scope.split('.').filter(|part| !part.is_empty()).count())
}

fn highlight_style(colors: &Map<String, Value>, rules: &[TokenRule]) -> HighlightThemeStyle {
    let mut obj = Map::new();
    set_highlight(&mut obj, colors, "editor.background", "editor.background");
    set_highlight(&mut obj, colors, "editor.foreground", "editor.foreground");
    set_highlight(
        &mut obj,
        colors,
        "editor.active_line.background",
        "editor.lineHighlightBackground",
    );
    set_highlight(
        &mut obj,
        colors,
        "editor.line_number",
        "editorLineNumber.foreground",
    );
    set_highlight(
        &mut obj,
        colors,
        "editor.active_line_number",
        "editorLineNumber.activeForeground",
    );
    set_highlight(
        &mut obj,
        colors,
        "editor.invisible",
        "editorWhitespace.foreground",
    );
    set_highlight(
        &mut obj,
        colors,
        "editor.gutter.background",
        "editorGutter.background",
    );
    set_highlight(&mut obj, colors, "error", "editorError.foreground");
    set_highlight(&mut obj, colors, "warning", "editorWarning.foreground");
    set_highlight(&mut obj, colors, "info", "editorInfo.foreground");
    set_highlight(&mut obj, colors, "hint", "editorHint.foreground");

    let mut syntax = Map::new();
    for (probe, slots) in PROBES {
        let Some(rule) = best_rule(rules, probe) else {
            continue;
        };
        let Some(style) = style_json(rule) else {
            continue;
        };
        for slot in *slots {
            syntax.insert((*slot).to_string(), style.clone());
        }
    }
    if !syntax.is_empty() {
        obj.insert("syntax".to_string(), Value::Object(syntax));
    }
    serde_json::from_value(Value::Object(obj)).unwrap_or_default()
}

fn set_highlight(
    obj: &mut Map<String, Value>,
    colors: &Map<String, Value>,
    kit: &str,
    vscode: &str,
) {
    let Some(raw) = colors.get(vscode).and_then(Value::as_str) else {
        return;
    };
    let Some(hex) = highlight_hex(raw) else {
        return;
    };
    obj.insert(kit.to_string(), Value::String(hex));
}

fn style_json(rule: &TokenRule) -> Option<Value> {
    let mut style = Map::new();
    if let Some(raw) = rule.foreground.as_deref()
        && let Some(hex) = highlight_hex(raw)
    {
        style.insert("color".to_string(), Value::String(hex));
    }
    if let Some(font_style) = rule.font_style.as_deref() {
        let words: Vec<&str> = font_style.split_whitespace().collect();
        if words.iter().any(|word| word.eq_ignore_ascii_case("italic")) {
            style.insert(
                "font_style".to_string(),
                Value::String("italic".to_string()),
            );
        }
        if words.iter().any(|word| word.eq_ignore_ascii_case("bold")) {
            style.insert("font_weight".to_string(), serde_json::json!(700));
        }
    }
    if style.is_empty() {
        None
    } else {
        Some(Value::Object(style))
    }
}

fn highlight_hex(raw: &str) -> Option<String> {
    let parsed = try_parse_color(raw).ok()?;
    if raw.starts_with('#') {
        Some(raw.to_string())
    } else {
        Some(parsed.to_hex())
    }
}
