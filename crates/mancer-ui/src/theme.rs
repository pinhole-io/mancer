//! Mancer dark theme configuration for `gpui-kit`.

use std::rc::Rc;

use gpui_kit::component::{Theme, ThemeConfig};
use gpui_kit::{App, Rgba, rgb};

const MANCER_THEME_JSON: &str = r##"{
  "name": "Mancer Dark",
  "mode": "dark",
  "font.size": 14,
  "mono_font.size": 13,
  "radius": 8,
  "radius.lg": 12,
  "window.radius": 0,
  "shadow": false,
  "colors": {
    "background": "#09090b",
    "foreground": "#f4f4f5",
    "border": "#2c2c34",
    "input.border": "#2c2c34",
    "ring": "#b4c0ff",
    "caret": "#fafafa",
    "muted.background": "#26262c",
    "muted.foreground": "#a1a1aa",
    "accent.background": "#1c1c21",
    "accent.foreground": "#f4f4f5",
    "primary.background": "#3a468f",
    "primary.foreground": "#f4f4f5",
    "primary.hover.background": "#4755a8",
    "primary.active.background": "#2e3875",
    "secondary.background": "#26262c",
    "secondary.foreground": "#f4f4f5",
    "secondary.hover.background": "#32323a",
    "secondary.active.background": "#1e1e24",
    "button.background": "#17171b",
    "button.foreground": "#f4f4f5",
    "button.hover.background": "#26262c",
    "button.active.background": "#121215",
    "button.primary.background": "#3a468f",
    "button.primary.foreground": "#f4f4f5",
    "button.primary.hover.background": "#4755a8",
    "button.primary.active.background": "#2e3875",
    "button.secondary.background": "#26262c",
    "button.secondary.foreground": "#f4f4f5",
    "button.secondary.hover.background": "#32323a",
    "button.secondary.active.background": "#1e1e24",
    "button.success.background": "#2c6e4e",
    "button.success.foreground": "#f4f4f5",
    "button.success.hover.background": "#387e5c",
    "button.success.active.background": "#21543c",
    "button.danger.background": "#7a3838",
    "button.danger.foreground": "#f0b4b4",
    "button.danger.hover.background": "#8e4848",
    "button.danger.active.background": "#5e2c2c",
    "success.background": "#2c6e4e",
    "success.foreground": "#f4f4f5",
    "success.hover.background": "#387e5c",
    "success.active.background": "#21543c",
    "danger.background": "#7a3838",
    "danger.foreground": "#f0b4b4",
    "danger.hover.background": "#8e4848",
    "danger.active.background": "#5e2c2c",
    "info.background": "#1b2433",
    "info.foreground": "#b4c0ff",
    "warning.background": "#4a3b18",
    "warning.foreground": "#fcd34d",
    "popover.background": "#17171b",
    "popover.foreground": "#f4f4f5",
    "group_box.background": "#17171b",
    "group_box.foreground": "#f4f4f5",
    "group_box.title.foreground": "#a1a1aa",
    "sidebar.background": "#101012",
    "sidebar.foreground": "#f4f4f5",
    "sidebar.border": "#2c2c34",
    "sidebar.accent.background": "#1c1c21",
    "sidebar.accent.foreground": "#f4f4f5",
    "sidebar.primary.background": "#3a468f",
    "sidebar.primary.foreground": "#f4f4f5",
    "list.background": "#101012",
    "list.even.background": "#101012",
    "list.head.background": "#101012",
    "list.hover.background": "#1c1c21",
    "list.active.background": "#4f82d633",
    "list.active.border": "#b4c0ff",
    "list.highlight.foreground": "#b4c0ff",
    "tab_bar.background": "#101012",
    "tab_bar.segmented.background": "#17171b",
    "tab.background": "#10101200",
    "tab.foreground": "#a1a1aa",
    "tab.active.background": "#17171b",
    "tab.active.foreground": "#f4f4f5",
    "title_bar.background": "#09090b",
    "title_bar.border": "#2c2c34",
    "status_bar.background": "#09090b",
    "status_bar.border": "#2c2c34",
    "scrollbar.background": "#10101200",
    "scrollbar.thumb.background": "#45454f88",
    "scrollbar.thumb.hover.background": "#7e7e8acc",
    "selection.background": "#3a468f4d",
    "link": "#b4c0ff",
    "link.hover": "#d4dcff",
    "link.active": "#93c5fd",
    "drag.border": "#b4c0ffa6",
    "drop_target.background": "#3a468f33",
    "overlay": "#00000099",
    "window.border": "#2c2c34",
    "base.red": "#f0b4b4",
    "base.green": "#86efac",
    "base.blue": "#93c5fd",
    "base.yellow": "#fcd34d",
    "base.magenta": "#c4b5fd",
    "base.cyan": "#67e8f9"
  },
  "highlight": {
    "editor.foreground": "#f4f4f5",
    "editor.background": "#101012",
    "editor.active_line.background": "#1c1c21",
    "editor.line_number": "#7e7e8a",
    "editor.active_line_number": "#f4f4f5",
    "editor.invisible": "#45454f",
    "conflict": "#fcd34d",
    "conflict.background": "#4a3b1844",
    "conflict.border": "#fcd34d66",
    "created": "#86efac",
    "created.background": "#2c6e4e33",
    "created.border": "#2c6e4e88",
    "deleted": "#f0b4b4",
    "deleted.background": "#7a383833",
    "deleted.border": "#7a383888",
    "error": "#f0b4b4",
    "error.background": "#3a2224",
    "error.border": "#7a3838",
    "info": "#93c5fd",
    "modified": "#fcd34d",
    "success": "#86efac",
    "warning": "#fcd34d",
    "syntax": {
      "attribute": { "color": "#93c5fd" },
      "boolean": { "color": "#fcd34d" },
      "comment": { "color": "#71717a", "font_style": "italic" },
      "comment.doc": { "color": "#71717a", "font_style": "italic" },
      "constant": { "color": "#fcd34d" },
      "constructor": { "color": "#67e8f9" },
      "embedded": { "color": "#f4f4f5" },
      "emphasis": { "color": "#b4c0ff", "font_style": "italic" },
      "emphasis.strong": { "color": "#f4f4f5", "font_weight": 700 },
      "enum": { "color": "#67e8f9" },
      "function": { "color": "#93c5fd" },
      "keyword": { "color": "#c4b5fd" },
      "label": { "color": "#93c5fd" },
      "link_text": { "color": "#b4c0ff" },
      "link_uri": { "color": "#86efac" },
      "namespace": { "color": "#67e8f9" },
      "number": { "color": "#fcd34d" },
      "operator": { "color": "#a1a1aa" },
      "preproc": { "color": "#c4b5fd" },
      "property": { "color": "#93c5fd" },
      "punctuation": { "color": "#a1a1aa" },
      "punctuation.bracket": { "color": "#a1a1aa" },
      "punctuation.delimiter": { "color": "#a1a1aa" },
      "punctuation.list_marker": { "color": "#b4c0ff" },
      "punctuation.special": { "color": "#c4b5fd" },
      "string": { "color": "#86efac" },
      "string.escape": { "color": "#67e8f9" },
      "string.regex": { "color": "#67e8f9" },
      "string.special": { "color": "#fcd34d" },
      "tag": { "color": "#c4b5fd" },
      "text.literal": { "color": "#86efac" },
      "title": { "color": "#f4f4f5", "font_weight": 700 },
      "type": { "color": "#67e8f9" },
      "variable": { "color": "#f4f4f5" },
      "variant": { "color": "#67e8f9" }
    }
  }
}"##;

/// Build Mancer's dark theme configuration for `gpui-kit`.
pub(crate) fn mancer_theme_config() -> Rc<ThemeConfig> {
    let config: ThemeConfig = serde_json::from_str(MANCER_THEME_JSON).unwrap_or_else(|error| {
        eprintln!("mancer: invalid embedded theme config: {error}");
        ThemeConfig::default()
    });
    Rc::new(config)
}

/// Apply Mancer's dark theme to the global `gpui-kit` `Theme`.
pub(crate) fn apply_mancer_theme(cx: &mut App) {
    let config = mancer_theme_config();
    Theme::update(cx, |theme| {
        theme.apply_config(&config);
    });
}

/// One of the 16 ANSI colors on the dark terminal surface.
pub(crate) fn ansi16(index: u8) -> Rgba {
    const COLORS: [u32; 16] = [
        0x18181b, 0xf0b4b4, 0x86efac, 0xfcd34d, 0x93c5fd, 0xd8b4fe, 0x67e8f9, 0xe4e4e7, 0x71717a,
        0xfca5a5, 0x4ade80, 0xfde68a, 0xbfdbfe, 0xe9d5ff, 0xa5f3fc, 0xfafafa,
    ];
    rgb(COLORS[usize::from(index.min(15))])
}

/// A 256-color index, including the ANSI cube and the gray ramp.
pub(crate) fn ansi256(index: u8) -> Rgba {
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
            0u32
        } else {
            55 + u32::from(part) * 40
        }
    };
    rgb((step(red) << 16) | (step(green) << 8) | step(blue))
}

#[cfg(test)]
mod tests {
    use super::mancer_theme_config;
    use gpui_kit::component::ThemeMode;

    #[test]
    fn mancer_theme_config_parses_dark_mode() {
        let cfg = mancer_theme_config();
        assert_eq!(cfg.name.as_ref(), "Mancer Dark");
        assert_eq!(cfg.mode, ThemeMode::Dark);
        assert!(cfg.highlight.is_some());
    }
}
