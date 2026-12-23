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

//! A VS Code color theme, mapped onto a GPUI Kit theme.
use std::fs::File;
use std::io::Read;
use std::path::Path;

use gpui_kit::SharedString;
use gpui_kit::component::{ThemeConfig, ThemeMode};
use serde_json::{Map, Value};

use crate::vscode_colors;

/// Largest theme file the app will read.
pub(crate) const MAX_THEME_BYTES: u64 = 1024 * 1024;

const DEFAULT_FONT: &str = "Noto Sans";
const DEFAULT_MONO: &str = "Noto Sans Mono";
const DEFAULT_FONT_SIZE: f32 = 14.;
const DEFAULT_MONO_SIZE: f32 = 13.;
const DEFAULT_RADIUS: usize = 6;
const DEFAULT_RADIUS_LG: usize = 8;

/// One theme the window can apply.
#[derive(Clone, Debug)]
pub(crate) struct LoadedTheme {
    pub(crate) name: String,
    pub(crate) config: ThemeConfig,
    /// Set when the file has at least one `terminal.ansi*` color.
    pub(crate) ansi: Option<[u32; 16]>,
}

/// Why a theme file was not used.
///
/// The text is the file name and a short reason. It does not include the file body.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ThemeError {
    file: String,
    reason: &'static str,
}

impl std::fmt::Display for ThemeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.file, self.reason)
    }
}

impl ThemeError {
    fn new(file: &str, reason: &'static str) -> Self {
        Self {
            file: file.to_string(),
            reason,
        }
    }
}

/// Read one theme file. `include` is resolved in the parent folder.
pub(crate) fn read_theme_path(path: &Path) -> Result<LoadedTheme, ThemeError> {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("theme");
    let text = read_regular(path, file_name, "not a theme")?;
    parse_named(file_name, &text, path.parent())
}

/// Read every regular `.json` file in `dir`. A bad file is skipped.
///
/// A symlink is skipped. Two files with one name keep the later file name.
pub(crate) fn load_dir(dir: &Path) -> Vec<LoadedTheme> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            continue;
        }
        paths.push(path);
    }
    paths.sort();
    let mut themes: Vec<LoadedTheme> = Vec::new();
    for path in paths {
        match read_theme_path(&path) {
            Ok(theme) => {
                if let Some(slot) = themes.iter_mut().find(|item| item.name == theme.name) {
                    *slot = theme;
                } else {
                    themes.push(theme);
                }
            }
            Err(err) => eprintln!("mancer: skipped theme {err}"),
        }
    }
    themes
}

/// Parse theme JSON. `dir` is the folder used for `include`.
pub(crate) fn parse_named(
    file_name: &str,
    text: &str,
    dir: Option<&Path>,
) -> Result<LoadedTheme, ThemeError> {
    let value: Value =
        serde_json::from_str(text).map_err(|_| ThemeError::new(file_name, "not a color theme"))?;
    let value = resolve_include(file_name, value, dir)?;
    map_theme(file_name, &value)
}

fn resolve_include(file_name: &str, value: Value, dir: Option<&Path>) -> Result<Value, ThemeError> {
    let Some(include) = value.get("include") else {
        return Ok(value);
    };
    let Some(include) = include.as_str() else {
        return Err(ThemeError::new(file_name, "bad include"));
    };
    let Some(dir) = dir else {
        return Err(ThemeError::new(file_name, "bad include"));
    };
    let base = read_include(dir, include, file_name)?;
    Ok(merge_theme(base, value))
}

fn read_include(dir: &Path, include: &str, theme_file: &str) -> Result<Value, ThemeError> {
    let Some(name) = include_file_name(include) else {
        return Err(ThemeError::new(theme_file, "bad include"));
    };
    if name == theme_file {
        return Err(ThemeError::new(theme_file, "bad include"));
    }
    let path = dir.join(name);
    if path.parent() != Some(dir) {
        return Err(ThemeError::new(theme_file, "bad include"));
    }
    let text = read_regular(&path, theme_file, "bad include")?;
    serde_json::from_str(&text).map_err(|_| ThemeError::new(theme_file, "bad include"))
}

/// A single `.json` file name. No slash, no `..`, and no second path segment.
fn include_file_name(value: &str) -> Option<&str> {
    if value.is_empty()
        || value.contains('/')
        || value.contains('\\')
        || value.contains("..")
        || !value.ends_with(".json")
    {
        return None;
    }
    if Path::new(value).components().count() != 1 {
        return None;
    }
    Some(value)
}

fn read_regular(path: &Path, file_name: &str, reason: &'static str) -> Result<String, ThemeError> {
    let meta = std::fs::symlink_metadata(path).map_err(|_| ThemeError::new(file_name, reason))?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(ThemeError::new(file_name, reason));
    }
    if meta.len() > MAX_THEME_BYTES {
        return Err(ThemeError::new(file_name, "too large"));
    }
    let mut file = File::open(path).map_err(|_| ThemeError::new(file_name, reason))?;
    let mut buf = Vec::new();
    file.by_ref()
        .take(MAX_THEME_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|_| ThemeError::new(file_name, reason))?;
    if buf.len() as u64 > MAX_THEME_BYTES {
        return Err(ThemeError::new(file_name, "too large"));
    }
    String::from_utf8(buf).map_err(|_| ThemeError::new(file_name, "not a color theme"))
}

fn merge_theme(mut base: Value, outer: Value) -> Value {
    let Some(outer_obj) = outer.as_object().cloned() else {
        return base;
    };
    if !base.is_object() {
        base = Value::Object(Map::new());
    }
    let Some(base_obj) = base.as_object_mut() else {
        return Value::Object(outer_obj);
    };
    merge_object(base_obj, &outer_obj, "colors");
    merge_object(base_obj, &outer_obj, "mancer");
    merge_object(base_obj, &outer_obj, "runebook");
    let mut tokens = Vec::new();
    if let Some(Value::Array(items)) = base_obj.get("tokenColors") {
        tokens.extend(items.clone());
    }
    if let Some(Value::Array(items)) = outer_obj.get("tokenColors") {
        tokens.extend(items.clone());
    }
    if !tokens.is_empty() {
        base_obj.insert("tokenColors".to_string(), Value::Array(tokens));
    }
    for key in ["name", "type"] {
        if let Some(value) = outer_obj.get(key) {
            base_obj.insert(key.to_string(), value.clone());
        }
    }
    base_obj.remove("include");
    base
}

fn merge_object(base: &mut Map<String, Value>, outer: &Map<String, Value>, key: &str) {
    let Some(outer_value) = outer.get(key) else {
        return;
    };
    let Some(outer_map) = outer_value.as_object() else {
        base.insert(key.to_string(), outer_value.clone());
        return;
    };
    match base.get_mut(key) {
        Some(Value::Object(base_map)) => {
            for (name, value) in outer_map {
                base_map.insert(name.clone(), value.clone());
            }
        }
        _ => {
            base.insert(key.to_string(), outer_value.clone());
        }
    }
}

fn map_theme(file_name: &str, value: &Value) -> Result<LoadedTheme, ThemeError> {
    let Some(root) = value.as_object() else {
        return Err(ThemeError::new(file_name, "not a color theme"));
    };
    let name = root
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| ThemeError::new(file_name, "not a color theme"))?;
    let mode = match root.get("type").and_then(Value::as_str) {
        Some("dark") => ThemeMode::Dark,
        Some("light") => ThemeMode::Light,
        _ => return Err(ThemeError::new(file_name, "not a color theme")),
    };
    let colors = root.get("colors").and_then(Value::as_object);
    let empty = Map::new();
    let colors = colors.unwrap_or(&empty);
    let font = font_extras(root);
    let mut config = ThemeConfig::default();
    config.name = SharedString::from(name.to_string());
    config.mode = mode;
    config.font_family = Some(SharedString::from(font.family));
    config.font_size = Some(font.size);
    config.mono_font_family = Some(SharedString::from(font.mono));
    config.mono_font_size = Some(font.mono_size);
    config.radius = Some(font.radius);
    config.radius_lg = Some(font.radius_lg);
    vscode_colors::paint(&mut config, colors, root.get("tokenColors"));
    if root.get("mancer").is_some() {
        config.shadow = Some(false);
    }
    let ansi_fallback = if config.mode.is_dark() {
        vscode_colors::DARK_ANSI
    } else {
        vscode_colors::LIGHT_ANSI
    };
    let ansi = vscode_colors::terminal_palette(colors)
        .map(|raw| vscode_colors::finish_palette(raw, colors, ansi_fallback));
    Ok(LoadedTheme {
        name: name.to_string(),
        config,
        ansi,
    })
}

struct FontExtras {
    family: String,
    size: f32,
    mono: String,
    mono_size: f32,
    radius: usize,
    radius_lg: usize,
}

fn font_extras(root: &Map<String, Value>) -> FontExtras {
    let obj = root
        .get("mancer")
        .and_then(Value::as_object)
        .or_else(|| root.get("runebook").and_then(Value::as_object));
    FontExtras {
        family: obj
            .and_then(|item| item.get("font.family"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| DEFAULT_FONT.to_string()),
        size: obj
            .and_then(|item| item.get("font.size"))
            .and_then(Value::as_f64)
            .map(|size| size as f32)
            .unwrap_or(DEFAULT_FONT_SIZE),
        mono: obj
            .and_then(|item| item.get("mono_font.family"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| DEFAULT_MONO.to_string()),
        mono_size: obj
            .and_then(|item| item.get("mono_font.size"))
            .and_then(Value::as_f64)
            .map(|size| size as f32)
            .unwrap_or(DEFAULT_MONO_SIZE),
        radius: obj
            .and_then(|item| item.get("radius"))
            .and_then(Value::as_u64)
            .and_then(|size| usize::try_from(size).ok())
            .unwrap_or(DEFAULT_RADIUS),
        radius_lg: obj
            .and_then(|item| item.get("radius.lg"))
            .and_then(Value::as_u64)
            .and_then(|size| usize::try_from(size).ok())
            .unwrap_or(DEFAULT_RADIUS_LG),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::{MAX_THEME_BYTES, load_dir, parse_named, read_theme_path};
    use crate::vscode_colors::scope_score;
    use gpui_kit::component::try_parse_color;

    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new() -> Self {
            static N: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "mancer-theme-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&path).unwrap_or_else(|error| panic!("{error:?}"));
            Self(path)
        }

        fn path(&self) -> &std::path::Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_vscode_fixture_sets_sidebar_line_and_keyword() {
        let theme = parse_named(
            "fixture.json",
            r##"{
                "name": "Fixture",
                "type": "dark",
                "colors": {
                    "sideBar.background": "#112233",
                    "editor.lineHighlightBackground": "#F5F5F5",
                    "not.a.slot": "#ffffff",
                    "editor.background": "not-a-color"
                },
                "tokenColors": [
                    {
                        "scope": "keyword",
                        "settings": { "foreground": "#0433ff" }
                    }
                ],
                "semanticTokenColors": { "keyword": "#ffffff" }
            }"##,
            None,
        )
        .unwrap_or_else(|error| panic!("{error:?}"));
        assert_eq!(theme.config.colors.sidebar.as_deref(), Some("#112233"));
        assert!(theme.config.colors.primary.is_none());
        assert!(theme.config.colors.background.is_none());
        assert!(theme.config.colors.tab_bar.is_none());
        let highlight = theme
            .config
            .highlight
            .as_ref()
            .unwrap_or_else(|| panic!("missing value"));
        assert_eq!(
            highlight.editor_active_line,
            Some(try_parse_color("#F5F5F5").unwrap_or_else(|error| panic!("{error:?}")))
        );
        let keyword = highlight
            .syntax
            .style("keyword")
            .unwrap_or_else(|| panic!("missing value"));
        assert_eq!(
            keyword.color,
            Some(try_parse_color("#0433ff").unwrap_or_else(|error| panic!("{error:?}")))
        );
    }

    #[test]
    fn the_note_surface_uses_the_editor_and_danger_uses_the_error_ink() {
        let theme = parse_named(
            "surfaces.json",
            r##"{
                "name": "Surfaces",
                "type": "dark",
                "colors": {
                    "editor.background": "#111111",
                    "editor.foreground": "#eeeeee",
                    "editorGroupHeader.tabsBackground": "#222222",
                    "editorError.foreground": "#cc0000",
                    "errorForeground": "#ff0000",
                    "inputValidation.errorBackground": "#330000",
                    "list.activeSelectionBackground": "#303030",
                    "list.activeSelectionForeground": "#eeeeee",
                    "editorWarning.foreground": "#cc8800",
                    "editorInfo.foreground": "#0088cc"
                }
            }"##,
            None,
        )
        .unwrap_or_else(|error| panic!("{error:?}"));
        assert_eq!(theme.config.colors.background.as_deref(), Some("#111111"));
        assert_eq!(theme.config.colors.tab_bar.as_deref(), Some("#111111"));
        assert_eq!(
            theme.config.colors.tab_bar_segmented.as_deref(),
            Some("#222222")
        );
        assert_eq!(theme.config.colors.danger.as_deref(), Some("#cc0000"));
        assert_eq!(
            theme.config.colors.danger_foreground.as_deref(),
            Some("#111111")
        );
        assert_eq!(theme.config.colors.accent.as_deref(), Some("#303030"));
        assert_eq!(theme.config.colors.warning.as_deref(), Some("#cc8800"));
        assert_eq!(theme.config.colors.info.as_deref(), Some("#0088cc"));
        assert_eq!(theme.config.colors.switch_thumb.as_deref(), Some("#eeeeee"));
    }

    #[test]
    fn a_longer_scope_beats_a_shorter_one_and_a_later_rule_wins_a_tie() {
        let theme = parse_named(
            "scopes.json",
            r##"{
                "name": "Scopes",
                "type": "light",
                "colors": {},
                "tokenColors": [
                    { "scope": "keyword.control", "settings": { "foreground": "#222222" } },
                    { "scope": "keyword", "settings": { "foreground": "#111111" } },
                    { "scope": "string.quoted", "settings": { "foreground": "#aaaaaa" } },
                    { "scope": ["string.quoted", "comment"], "settings": { "foreground": "#bbbbbb" } }
                ]
            }"##,
            None,
        )
        .unwrap_or_else(|error| panic!("{error:?}"));
        let syntax = &theme
            .config
            .highlight
            .as_ref()
            .unwrap_or_else(|| panic!("missing value"))
            .syntax;
        assert_eq!(
            syntax
                .style("keyword")
                .unwrap_or_else(|| panic!("missing value"))
                .color,
            Some(try_parse_color("#222222").unwrap_or_else(|error| panic!("{error:?}")))
        );
        assert_eq!(
            syntax
                .style("string")
                .unwrap_or_else(|| panic!("missing value"))
                .color,
            Some(try_parse_color("#bbbbbb").unwrap_or_else(|error| panic!("{error:?}")))
        );
        assert_eq!(scope_score("keyword.control", "keyword"), None);
    }

    #[test]
    fn italic_and_bold_map_onto_the_kit_style() {
        let theme = parse_named(
            "style.json",
            r#"{
                "name": "Style",
                "type": "dark",
                "tokenColors": [
                    { "scope": "markup.italic", "settings": { "fontStyle": "italic" } },
                    { "scope": "markup.bold", "settings": { "fontStyle": "bold" } }
                ]
            }"#,
            None,
        )
        .unwrap_or_else(|error| panic!("{error:?}"));
        let syntax = &theme
            .config
            .highlight
            .as_ref()
            .unwrap_or_else(|| panic!("missing value"))
            .syntax;
        assert_eq!(
            syntax
                .style("emphasis")
                .unwrap_or_else(|| panic!("missing value"))
                .font_style,
            Some(gpui_kit::FontStyle::Italic)
        );
        assert_eq!(
            syntax
                .style("emphasis.strong")
                .unwrap_or_else(|| panic!("missing value"))
                .font_weight,
            Some(gpui_kit::FontWeight::BOLD)
        );
    }

    #[test]
    fn an_error_names_the_file_and_not_the_body() {
        let err = parse_named("bad.json", r#"{"secret":"hunter2"}"#, None)
            .map_or_else(|error| error, |_| panic!("expected error"));
        let text = err.to_string();
        assert_eq!(text, "bad.json: not a color theme");
        assert!(!text.contains("hunter2"));
    }

    #[test]
    fn a_bad_include_a_symlink_and_a_large_file_are_skipped() {
        let root = TempDir::new();
        let dir = root.path().join("themes");
        std::fs::create_dir(&dir).unwrap_or_else(|error| panic!("{error:?}"));
        let secret = root.path().join("secret.json");
        std::fs::write(&secret, r#"{"name":"Secret","type":"dark","colors":{}}"#)
            .unwrap_or_else(|error| panic!("{error:?}"));
        std::fs::write(
            dir.join("bad-include.json"),
            r#"{"name":"Nope","type":"dark","include":"../secret.json","colors":{}}"#,
        )
        .unwrap_or_else(|error| panic!("{error:?}"));
        std::fs::write(
            dir.join("ok.json"),
            r##"{"name":"Ok","type":"light","colors":{"sideBar.background":"#010101"}}"##,
        )
        .unwrap_or_else(|error| panic!("{error:?}"));
        let outside = root.path().join("linked.json");
        std::fs::write(
            &outside,
            r##"{"name":"Linked","type":"dark","colors":{"sideBar.background":"#abcdef"}}"##,
        )
        .unwrap_or_else(|error| panic!("{error:?}"));
        std::os::unix::fs::symlink(&outside, dir.join("link.json"))
            .unwrap_or_else(|error| panic!("{error:?}"));
        let mut large = vec![b'x'; MAX_THEME_BYTES as usize + 1];
        large.splice(0..2, *b"{ ");
        std::fs::write(dir.join("large.json"), large).unwrap_or_else(|error| panic!("{error:?}"));

        let themes = load_dir(&dir);
        let names: Vec<_> = themes.iter().map(|theme| theme.name.as_str()).collect();
        assert_eq!(names, ["Ok"]);
        assert!(read_theme_path(&dir.join("bad-include.json")).is_err());
        assert!(read_theme_path(&dir.join("large.json")).is_err());
        let err = read_theme_path(&dir.join("bad-include.json"))
            .map_or_else(|error| error, |_| panic!("expected error"));
        assert_eq!(err.to_string(), "bad-include.json: bad include");
        assert!(!err.to_string().contains("Secret"));
    }

    #[test]
    fn include_merges_colors_and_the_outer_file_wins() {
        let dir = TempDir::new();
        std::fs::write(
            dir.path().join("base.json"),
            r##"{
                "name": "Base",
                "type": "dark",
                "colors": { "sideBar.background": "#111111", "editor.background": "#222222" },
                "tokenColors": [
                    { "scope": "keyword", "settings": { "foreground": "#111111" } }
                ]
            }"##,
        )
        .unwrap_or_else(|error| panic!("{error:?}"));
        std::fs::write(
            dir.path().join("outer.json"),
            r##"{
                "include": "base.json",
                "name": "Outer",
                "type": "light",
                "colors": { "editor.background": "#333333" },
                "tokenColors": [
                    { "scope": "keyword.control", "settings": { "foreground": "#444444" } }
                ]
            }"##,
        )
        .unwrap_or_else(|error| panic!("{error:?}"));
        let theme = read_theme_path(&dir.path().join("outer.json"))
            .unwrap_or_else(|error| panic!("{error:?}"));
        assert_eq!(theme.name, "Outer");
        assert!(!theme.config.mode.is_dark());
        assert_eq!(theme.config.colors.sidebar.as_deref(), Some("#111111"));
        assert_eq!(theme.config.colors.background.as_deref(), Some("#333333"));
        let keyword = theme
            .config
            .highlight
            .as_ref()
            .unwrap_or_else(|| panic!("missing value"))
            .syntax
            .style("keyword")
            .unwrap_or_else(|| panic!("missing value"));
        assert_eq!(
            keyword.color,
            Some(try_parse_color("#444444").unwrap_or_else(|error| panic!("{error:?}")))
        );
    }

    #[test]
    fn the_later_file_name_wins_the_same_theme_name() {
        let dir = TempDir::new();
        std::fs::write(
            dir.path().join("a.json"),
            r##"{"name":"Zed","type":"dark","colors":{"sideBar.background":"#111111"}}"##,
        )
        .unwrap_or_else(|error| panic!("{error:?}"));
        std::fs::write(
            dir.path().join("b.json"),
            r##"{"name":"Zed","type":"dark","colors":{"sideBar.background":"#222222"}}"##,
        )
        .unwrap_or_else(|error| panic!("{error:?}"));
        let themes = load_dir(dir.path());
        assert_eq!(themes.len(), 1);
        assert_eq!(themes[0].config.colors.sidebar.as_deref(), Some("#222222"));
    }
}
