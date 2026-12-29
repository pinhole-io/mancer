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
    let theme =
        read_theme_path(&dir.path().join("outer.json")).unwrap_or_else(|error| panic!("{error:?}"));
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
