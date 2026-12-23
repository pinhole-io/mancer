//! The window theme.
//!
//! Built-in files are VS Code color themes. User files live in
//! [`crate::prefs::themes_dir`]. A missing font family is left unset,
//! so text layout does not panic on a missing name.

use std::path::Path;
use std::rc::Rc;
use std::sync::{Mutex, OnceLock};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::{Theme, ThemeConfig};
use gpui_kit::{App, Rgba, px, rgb};

use crate::prefs::TextSize;
use crate::vscode_colors::{DARK_ANSI, LIGHT_ANSI};
use crate::vscode_theme::{self, LoadedTheme};

const DARK_RAW: &str = include_str!("../../../themes/mancer-dark.json");
const LIGHT_RAW: &str = include_str!("../../../themes/mancer-light.json");
const RUNEBOOK_DARK_RAW: &str = include_str!("../../../themes/runebook-dark.json");
const RUNEBOOK_LIGHT_RAW: &str = include_str!("../../../themes/runebook-light.json");
const OBSIDIAN_DARK_RAW: &str = include_str!("../../../themes/obsidian-dark.json");
const OBSIDIAN_LIGHT_RAW: &str = include_str!("../../../themes/obsidian-light.json");
const BLUE_TOPAZ_DARK_RAW: &str = include_str!("../../../themes/blue-topaz-dark.json");
const BLUE_TOPAZ_LIGHT_RAW: &str = include_str!("../../../themes/blue-topaz-light.json");

/// Marketplace themes, in install order. `themes/NOTICE` names each source.
const VENDORED: &[(&str, &str)] = &[
    (
        "github-dark-default.json",
        include_str!("../../../themes/github-dark-default.json"),
    ),
    (
        "one-dark-pro.json",
        include_str!("../../../themes/one-dark-pro.json"),
    ),
    ("dracula.json", include_str!("../../../themes/dracula.json")),
    (
        "atom-one-dark.json",
        include_str!("../../../themes/atom-one-dark.json"),
    ),
    (
        "ayu-dark.json",
        include_str!("../../../themes/ayu-dark.json"),
    ),
    (
        "winter-is-coming.json",
        include_str!("../../../themes/winter-is-coming.json"),
    ),
    (
        "night-owl.json",
        include_str!("../../../themes/night-owl.json"),
    ),
    (
        "tokyo-night.json",
        include_str!("../../../themes/tokyo-night.json"),
    ),
    (
        "one-monokai.json",
        include_str!("../../../themes/one-monokai.json"),
    ),
    (
        "palenight.json",
        include_str!("../../../themes/palenight.json"),
    ),
    (
        "synthwave-84.json",
        include_str!("../../../themes/synthwave-84.json"),
    ),
    (
        "shades-of-purple.json",
        include_str!("../../../themes/shades-of-purple.json"),
    ),
    ("cobalt2.json", include_str!("../../../themes/cobalt2.json")),
    (
        "andromeda.json",
        include_str!("../../../themes/andromeda.json"),
    ),
    ("theme.json", include_str!("../../../themes/theme.json")),
];

/// Name of the built-in dark theme.
pub(crate) const DARK_NAME: &str = "Mancer Dark";
/// Name of the built-in light theme.
pub(crate) const LIGHT_NAME: &str = "Mancer Light";

const DEFAULT_BODY: f32 = 14.;
const DEFAULT_MONO: f32 = 13.;

struct ActiveLook {
    body: f32,
    mono: f32,
    mono_family: String,
}

static ACTIVE: Mutex<ActiveLook> = Mutex::new(ActiveLook {
    body: DEFAULT_BODY,
    mono: DEFAULT_MONO,
    mono_family: String::new(),
});
static ANSI: Mutex<Option<[u32; 16]>> = Mutex::new(None);

/// Built-in themes, then user themes. A user file replaces a built-in name.
pub(crate) struct Catalog {
    themes: Vec<LoadedTheme>,
}

impl Catalog {
    /// Load the built-in themes and every theme in `dir`.
    pub(crate) fn load(dir: &Path) -> Self {
        Self::assemble(builtin_themes(), vscode_theme::load_dir(dir))
    }

    fn assemble(mut themes: Vec<LoadedTheme>, user: Vec<LoadedTheme>) -> Self {
        let mut extras = Vec::new();
        for theme in user {
            if let Some(slot) = themes.iter_mut().find(|item| item.name == theme.name) {
                *slot = theme;
            } else {
                extras.push(theme);
            }
        }
        extras.sort_by(|left, right| left.name.cmp(&right.name));
        themes.extend(extras);
        Self { themes }
    }

    /// Theme names in Settings order.
    pub(crate) fn names(&self) -> Vec<String> {
        self.themes.iter().map(|theme| theme.name.clone()).collect()
    }

    /// The theme for `saved`. `dark` and `light` select the built-in pair.
    /// An unknown name uses Mancer Dark.
    pub(crate) fn resolve(&self, saved: &str) -> &LoadedTheme {
        let name = match saved {
            "dark" => DARK_NAME,
            "light" => LIGHT_NAME,
            other => other,
        };
        self.themes
            .iter()
            .find(|theme| theme.name == name)
            .or_else(|| self.themes.iter().find(|theme| theme.name == DARK_NAME))
            .unwrap_or(&self.themes[0])
    }
}

/// Themes loaded for this process.
pub(crate) fn catalog() -> &'static Catalog {
    static CATALOG: OnceLock<Catalog> = OnceLock::new();
    CATALOG.get_or_init(|| Catalog::load(&crate::prefs::themes_dir()))
}

fn builtin_themes() -> Vec<LoadedTheme> {
    let mut themes = vec![
        vscode_theme::parse_named("mancer-dark.json", DARK_RAW, None)
            .unwrap_or_else(|error| panic!("themes/mancer-dark.json is a color theme: {error:?}")),
        vscode_theme::parse_named("mancer-light.json", LIGHT_RAW, None)
            .unwrap_or_else(|error| panic!("themes/mancer-light.json is a color theme: {error:?}")),
        vscode_theme::parse_named("runebook-dark.json", RUNEBOOK_DARK_RAW, None).unwrap_or_else(
            |error| panic!("themes/runebook-dark.json is a color theme: {error:?}"),
        ),
        vscode_theme::parse_named("runebook-light.json", RUNEBOOK_LIGHT_RAW, None).unwrap_or_else(
            |error| panic!("themes/runebook-light.json is a color theme: {error:?}"),
        ),
        vscode_theme::parse_named("obsidian-dark.json", OBSIDIAN_DARK_RAW, None).unwrap_or_else(
            |error| panic!("themes/obsidian-dark.json is a color theme: {error:?}"),
        ),
        vscode_theme::parse_named("obsidian-light.json", OBSIDIAN_LIGHT_RAW, None).unwrap_or_else(
            |error| panic!("themes/obsidian-light.json is a color theme: {error:?}"),
        ),
        vscode_theme::parse_named("blue-topaz-dark.json", BLUE_TOPAZ_DARK_RAW, None)
            .unwrap_or_else(|error| {
                panic!("themes/blue-topaz-dark.json is a color theme: {error:?}")
            }),
        vscode_theme::parse_named("blue-topaz-light.json", BLUE_TOPAZ_LIGHT_RAW, None)
            .unwrap_or_else(|error| {
                panic!("themes/blue-topaz-light.json is a color theme: {error:?}")
            }),
    ];
    for (file_name, raw) in VENDORED {
        themes.push(
            vscode_theme::parse_named(file_name, raw, None).unwrap_or_else(|err| panic!("{err}")),
        );
    }
    themes
}

/// Body and mono sizes for `size`, in pixels.
///
/// Medium is the active theme. Small is 2 px smaller. Large is 4 px and 3 px larger.
pub(crate) fn text_size_px(size: TextSize) -> (f32, f32) {
    let (body, mono) = theme_font_px();
    match size {
        TextSize::Small => ((body - 2.).max(10.), (mono - 2.).max(10.)),
        TextSize::Medium => (body, mono),
        TextSize::Large => (body + 4., mono + 3.),
    }
}

/// Apply `size` to the window theme.
pub(crate) fn apply_text_size(size: TextSize, cx: &mut App) {
    let (body, mono) = text_size_px(size);
    Theme::update(cx, |theme| {
        theme.font_size = px(body);
        theme.mono_font_size = px(mono);
    });
}

fn theme_font_px() -> (f32, f32) {
    let look = ACTIVE.lock().unwrap_or_else(|err| err.into_inner());
    (look.body, look.mono)
}

/// Mono family in use. Empty means the caller keeps its own fallback.
pub(crate) fn mono_family() -> String {
    ACTIVE
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .mono_family
        .clone()
}

/// Apply a saved UI font and mono font when the machine has them.
pub(crate) fn apply_font_choice(
    config: &mut ThemeConfig,
    ui: &str,
    mono: &str,
    installed: &[String],
) {
    if !ui.is_empty() && installed.iter().any(|name| name == ui) {
        config.font_family = Some(ui.to_string().into());
    }
    if !mono.is_empty() && installed.iter().any(|name| name == mono) {
        config.mono_font_family = Some(mono.to_string().into());
    }
}

/// Clear a font family the machine does not have.
pub(crate) fn drop_missing_fonts(config: &mut ThemeConfig, installed: &[String]) {
    if config
        .font_family
        .as_ref()
        .is_some_and(|family| !installed.iter().any(|name| name == family.as_ref()))
    {
        config.font_family = None;
    }
    if config
        .mono_font_family
        .as_ref()
        .is_some_and(|family| !installed.iter().any(|name| name == family.as_ref()))
    {
        config.mono_font_family = None;
    }
}

/// Install the saved theme and the saved text size.
pub(crate) fn apply_mancer_theme(cx: &mut App) {
    let prefs = crate::prefs::current();
    let theme = catalog().resolve(&prefs.theme).clone();
    apply_loaded(&theme, prefs.text_size, cx);
}

/// Install `theme` and then scale text to `size`.
pub(crate) fn apply_loaded(theme: &LoadedTheme, size: TextSize, cx: &mut App) {
    {
        let mut look = ACTIVE.lock().unwrap_or_else(|err| err.into_inner());
        *look = ActiveLook {
            body: theme.config.font_size.unwrap_or(DEFAULT_BODY),
            mono: theme.config.mono_font_size.unwrap_or(DEFAULT_MONO),
            mono_family: String::new(),
        };
    }
    let palette = theme.ansi.or_else(|| {
        if theme.config.mode.is_dark() {
            None
        } else {
            Some(LIGHT_ANSI)
        }
    });
    *ANSI.lock().unwrap_or_else(|err| err.into_inner()) = palette;
    let installed = cx.text_system().all_font_names();
    let mut config = theme.config.clone();
    drop_missing_fonts(&mut config, &installed);
    let prefs = crate::prefs::current();
    apply_font_choice(
        &mut config,
        &prefs.font_family,
        &prefs.mono_font_family,
        &installed,
    );
    Theme::update(cx, |current| {
        current.apply_config(&Rc::new(config));
    });
    apply_text_size(size, cx);
    {
        let theme = cx.theme();
        let mut look = ACTIVE.lock().unwrap_or_else(|err| err.into_inner());
        look.mono_family = theme.mono_font_family.to_string();
    }
}

/// One of the 16 ANSI colors for the active theme.
pub(crate) fn ansi16(index: u8) -> Rgba {
    let index = usize::from(index.min(15));
    let palette = ANSI.lock().unwrap_or_else(|err| err.into_inner());
    let value = palette
        .map(|colors| colors[index])
        .unwrap_or(DARK_ANSI[index]);
    rgb(value)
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
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::{
        Catalog, DARK_NAME, LIGHT_NAME, apply_font_choice, builtin_themes, drop_missing_fonts,
        text_size_px,
    };
    use crate::prefs::TextSize;

    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new() -> Self {
            static N: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "mancer-catalog-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&path).unwrap_or_else(|error| panic!("{error:?}"));
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn dark_and_light_resolve_and_an_unknown_name_uses_mancer_dark() {
        let themes = builtin_themes();
        assert_eq!(themes[0].name, DARK_NAME);
        assert_eq!(themes[1].name, LIGHT_NAME);
        assert!(themes[0].config.mode.is_dark());
        assert!(!themes[1].config.mode.is_dark());
        assert_eq!(themes[0].config.colors.sidebar.as_deref(), Some("#101012"));
        assert_eq!(
            themes[0].config.colors.background.as_deref(),
            Some("#101012")
        );
        assert!(themes[0].config.highlight.is_some());
        assert!(themes[0].ansi.is_some());
        assert!(themes.iter().all(|theme| theme.config.highlight.is_some()));

        let dir = TempDir::new();
        std::fs::write(
            dir.0.join("z.json"),
            r##"{"name":"Zulu","type":"dark","colors":{"sideBar.background":"#111111"}}"##,
        )
        .unwrap_or_else(|error| panic!("{error:?}"));
        std::fs::write(
            dir.0.join("a.json"),
            r##"{"name":"Alpha","type":"light","colors":{"sideBar.background":"#222222"}}"##,
        )
        .unwrap_or_else(|error| panic!("{error:?}"));
        std::fs::write(
            dir.0.join("replace.json"),
            r##"{"name":"Mancer Dark","type":"dark","colors":{"sideBar.background":"#333333"}}"##,
        )
        .unwrap_or_else(|error| panic!("{error:?}"));
        let catalog = Catalog::load(&dir.0);
        let names = catalog.names();
        assert_eq!(names[0], DARK_NAME);
        assert_eq!(names[1], LIGHT_NAME);
        assert_eq!(names[names.len() - 2], "Alpha");
        assert_eq!(names[names.len() - 1], "Zulu");
        assert_eq!(names.len(), builtin_themes().len() + 2);
        assert_eq!(
            catalog.resolve("dark").config.colors.sidebar.as_deref(),
            Some("#333333")
        );
        assert_eq!(catalog.resolve("light").name, LIGHT_NAME);
        assert_eq!(catalog.resolve("missing").name, DARK_NAME);
        assert_eq!(catalog.resolve("Alpha").name, "Alpha");
    }

    #[test]
    fn text_size_scales_around_the_theme_file() {
        let (body, mono) = text_size_px(TextSize::Medium);
        assert_eq!((body, mono), (14., 13.));
        assert_eq!(text_size_px(TextSize::Small), (12., 11.));
        assert_eq!(text_size_px(TextSize::Large), (18., 16.));
    }

    #[test]
    fn a_missing_family_is_left_unset() {
        let mut config = builtin_themes()[0].config.clone();
        drop_missing_fonts(&mut config, &["Other".to_string()]);
        assert!(config.font_family.is_none());
        assert!(config.mono_font_family.is_none());
    }

    #[test]
    fn a_saved_family_replaces_the_theme_family_when_it_is_installed() {
        let mut config = builtin_themes()[0].config.clone();
        apply_font_choice(
            &mut config,
            "Noto Sans",
            "Missing Mono",
            &["Noto Sans".to_string()],
        );
        assert_eq!(config.font_family.as_deref(), Some("Noto Sans"));
        assert_ne!(config.mono_font_family.as_deref(), Some("Missing Mono"));
        apply_font_choice(&mut config, "", "", &["Noto Sans".to_string()]);
        assert_eq!(config.font_family.as_deref(), Some("Noto Sans"));
    }
}
