//! Window preferences.
//!
//! The file is `$XDG_CONFIG_HOME/mancer/config.toml`.
//! When `XDG_CONFIG_HOME` is unset, the directory is `~/.config/mancer`.
//! A missing file is the default. The file does not store feature flags or secrets.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};

fn default_theme() -> String {
    "dark".to_string()
}

fn default_true() -> bool {
    true
}

fn default_tab_size() -> u8 {
    2
}

/// Body and editor text size. Medium matches the theme file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TextSize {
    /// Two pixels below the theme file.
    Small,
    /// The size in the theme file.
    #[default]
    Medium,
    /// Four pixels above the theme file. Mono grows by 3 px.
    Large,
}

impl TextSize {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Small => "small",
            Self::Medium => "medium",
            Self::Large => "large",
        }
    }

    pub(crate) fn parse(value: &str) -> Self {
        match value {
            "small" => Self::Small,
            "large" => Self::Large,
            _ => Self::Medium,
        }
    }
}

/// Saved window preferences.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct WindowPrefs {
    /// Theme name. `dark` and `light` select the built-in pair.
    #[serde(default = "default_theme")]
    pub theme: String,
    /// Body and editor text size.
    #[serde(default)]
    pub text_size: TextSize,
    /// UI font family. Empty keeps the family from the theme file.
    #[serde(default)]
    pub font_family: String,
    /// Mono font family. Empty keeps the family from the theme file.
    #[serde(default)]
    pub mono_font_family: String,
    /// Show line numbers in the editor.
    #[serde(default = "default_true")]
    pub line_numbers: bool,
    /// Wrap long lines in the editor.
    #[serde(default = "default_true")]
    pub soft_wrap: bool,
    /// Show folding controls in the editor.
    #[serde(default = "default_true")]
    pub folding: bool,
    /// Spaces per tab stop. The range is 1 to 8.
    #[serde(default = "default_tab_size")]
    pub tab_size: u8,
    /// Close brackets and quotes as they are typed.
    #[serde(default = "default_true")]
    pub auto_close: bool,
    /// Indent the next line from the line above.
    #[serde(default = "default_true")]
    pub smart_indent: bool,
    /// Run installed language servers for open files.
    #[serde(default)]
    pub language_servers: bool,
    /// Suggest completions from a language server.
    #[serde(default = "default_true")]
    pub completion: bool,
    /// Offer suggested fixes from a language server.
    #[serde(default = "default_true")]
    pub code_actions: bool,
    /// Show documentation under the pointer.
    #[serde(default = "default_true")]
    pub hover: bool,
    /// Jump to the definition of a symbol.
    #[serde(default = "default_true")]
    pub go_to_definition: bool,
    /// Model ids the Mancer picker offers. Empty keeps the full Mancer catalog.
    /// An ACP agent keeps the list it sends.
    #[serde(default)]
    pub picker_models: Vec<String>,
    /// Voice input device name. Empty uses the system default microphone.
    #[serde(default)]
    pub voice_device: String,
    /// The first-launch setup has been finished or skipped.
    #[serde(default)]
    pub setup_done: bool,
}

impl Default for WindowPrefs {
    fn default() -> Self {
        Self {
            theme: default_theme(),
            text_size: TextSize::Medium,
            font_family: String::new(),
            mono_font_family: String::new(),
            line_numbers: true,
            soft_wrap: true,
            folding: true,
            tab_size: default_tab_size(),
            auto_close: true,
            smart_indent: true,
            language_servers: false,
            completion: true,
            code_actions: true,
            hover: true,
            go_to_definition: true,
            picker_models: Vec::new(),
            voice_device: String::new(),
            setup_done: false,
        }
    }
}

fn normalize_model_ids(ids: Vec<String>) -> Vec<String> {
    let mut kept = Vec::new();
    for id in ids {
        let id = id.trim();
        if id.is_empty() || kept.iter().any(|seen| seen == id) {
            continue;
        }
        kept.push(id.to_string());
    }
    kept
}

impl WindowPrefs {
    fn normalized(mut self) -> Self {
        if self.theme.trim().is_empty() {
            self.theme = default_theme();
        }
        self.font_family = self.font_family.trim().to_string();
        self.mono_font_family = self.mono_font_family.trim().to_string();
        self.tab_size = self.tab_size.clamp(1, 8);
        self.picker_models = normalize_model_ids(std::mem::take(&mut self.picker_models));
        self.voice_device = self.voice_device.trim().to_string();
        self
    }
}

/// Directory of user theme files.
pub(crate) fn themes_dir() -> PathBuf {
    config_home().join("mancer").join("themes")
}

/// Path of the user config file.
pub(crate) fn config_path() -> PathBuf {
    config_home().join("mancer").join("config.toml")
}

fn config_home() -> PathBuf {
    if let Some(dir) = std::env::var_os("XDG_CONFIG_HOME")
        && !dir.is_empty()
    {
        return PathBuf::from(dir);
    }
    std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(|home| PathBuf::from(home).join(".config"))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// The preferences for this process.
pub(crate) fn current() -> WindowPrefs {
    lock().lock().unwrap_or_else(|err| err.into_inner()).clone()
}

/// Change the preferences and write the file.
pub(crate) fn update(change: impl FnOnce(&mut WindowPrefs)) {
    {
        let mut prefs = lock().lock().unwrap_or_else(|err| err.into_inner());
        change(&mut prefs);
        *prefs = prefs.clone().normalized();
    }
    if let Err(error) = save_to(&config_path(), &current()) {
        eprintln!("mancer: failed to save settings: {error}");
    }
}

fn lock() -> &'static Mutex<WindowPrefs> {
    static PREFS: OnceLock<Mutex<WindowPrefs>> = OnceLock::new();
    PREFS.get_or_init(|| Mutex::new(load_from(&config_path())))
}

/// Load preferences from `path`. A missing file is the default.
pub(crate) fn load_from(path: &Path) -> WindowPrefs {
    let Ok(text) = fs::read_to_string(path) else {
        return WindowPrefs::default();
    };
    match toml::from_str::<WindowPrefs>(&text) {
        Ok(prefs) => prefs.normalized(),
        Err(error) => {
            eprintln!("mancer: ignored settings in {}: {error}", path.display());
            WindowPrefs::default()
        }
    }
}

/// Write preferences to `path` with mode `0600`.
pub(crate) fn save_to(path: &Path, prefs: &WindowPrefs) -> std::io::Result<()> {
    let Some(parent) = path.parent() else {
        return Ok(());
    };
    ensure_private_dir(parent)?;
    let text = toml::to_string_pretty(prefs)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    let tmp = path.with_extension("toml.tmp");
    write_private_file(&tmp, text.as_bytes())?;
    fs::rename(&tmp, path)
}

#[cfg(unix)]
fn ensure_private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
    if !dir.exists() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
    } else {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn ensure_private_dir(dir: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dir)
}

#[cfg(unix)]
fn write_private_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(bytes)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    file.sync_all()
}

#[cfg(not(unix))]
fn write_private_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::{WindowPrefs, load_from, save_to};

    #[test]
    fn config_toml_round_trips_and_a_missing_file_is_the_default() {
        let dir = std::env::temp_dir().join(format!("mancer-prefs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_else(|error| panic!("{error:?}"));
        let path = dir.join("config.toml");
        assert_eq!(load_from(&path), WindowPrefs::default());
        let prefs = WindowPrefs {
            theme: "Dracula Theme".to_string(),
            text_size: super::TextSize::Large,
            font_family: "Noto Sans".to_string(),
            mono_font_family: "Noto Sans Mono".to_string(),
            line_numbers: false,
            soft_wrap: false,
            folding: false,
            tab_size: 4,
            auto_close: false,
            smart_indent: false,
            language_servers: true,
            completion: false,
            code_actions: false,
            hover: false,
            go_to_definition: false,
            setup_done: false,
            picker_models: vec![
                "openai:gpt-5.4".to_string(),
                "openai:gpt-6-luna".to_string(),
            ],
            voice_device: "USB Audio Microphone".to_string(),
        };
        save_to(&path, &prefs).unwrap_or_else(|error| panic!("{error:?}"));
        assert_eq!(load_from(&path), prefs);
        let mode = std::fs::metadata(&path)
            .unwrap_or_else(|error| panic!("{error:?}"))
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        std::fs::write(&path, "theme = \"ink\"\n").unwrap_or_else(|error| panic!("{error:?}"));
        let old = load_from(&path);
        assert_eq!(old.theme, "ink");
        assert!(old.picker_models.is_empty());
        assert!(old.voice_device.is_empty());
        assert!(!old.setup_done);
        assert!(!old.language_servers);
        assert!(old.completion && old.code_actions && old.hover && old.go_to_definition);
        std::fs::write(
            &path,
            "picker_models = [\" openai:gpt-5.4 \", \"openai:gpt-5.4\", \"\", \"openai:gpt-6-luna\"]\nvoice_device = \"  Built-in Mic  \"\n",
        )
        .unwrap_or_else(|error| panic!("{error:?}"));
        let loaded = load_from(&path);
        assert_eq!(
            loaded.picker_models,
            vec![
                "openai:gpt-5.4".to_string(),
                "openai:gpt-6-luna".to_string()
            ]
        );
        assert_eq!(loaded.voice_device, "Built-in Mic");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
