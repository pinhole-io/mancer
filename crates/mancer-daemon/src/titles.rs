//! A short title for a thread, from one small model call on the first message.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use mancer_acp::{MEMORY_OPEN, strip_memory};
use serde_json::Value;
use superglue::chat::{ChatOptions, complete_with_tools};
use superglue::guardrails::GuardrailRegistry;
use superglue::hooks::HookRegistry;
use superglue::http::{ClientConfig, HttpClient};
use superglue::openai::ChatMessage;
use superglue::tools::ToolRegistry;

const TITLE_CHARS: usize = 80;
const SOURCE_CHARS: usize = 500;
const TITLE_WAIT: Duration = Duration::from_secs(8);

const TITLE_SYSTEM: &str =
    "Reply with a short conversation title. Use six words or fewer. No quotes.";

pub(crate) struct Titles {
    path: Option<PathBuf>,
    names: Mutex<BTreeMap<String, String>>,
}

impl Titles {
    /// Empty title store for tests. The daemon uses [`Titles::open_home`].
    #[cfg(test)]
    pub(crate) fn open(dir: Option<&Path>) -> Self {
        let path = dir.map(|dir| dir.join("titles.json"));
        let names = path
            .as_ref()
            .and_then(|path| read_titles(path))
            .unwrap_or_default();
        Self {
            path,
            names: Mutex::new(names),
        }
    }

    /// Titles live in `~/.mancer`, not beside the config files.
    /// A file left in the config directory moves on the first open.
    pub(crate) fn open_home(config_dir: Option<&Path>) -> Self {
        Self::open_at(&home_dir(), config_dir)
    }

    fn open_at(dir: &Path, config_dir: Option<&Path>) -> Self {
        let path = dir.join("titles.json");
        let stored = read_titles(&path).unwrap_or_default();
        if !stored.is_empty() {
            return Self {
                path: Some(path),
                names: Mutex::new(stored),
            };
        }
        let legacy = config_dir.map(|dir| dir.join("titles.json"));
        let names = legacy.as_deref().and_then(read_titles).unwrap_or_default();
        if !names.is_empty()
            && write_titles(&path, &names).is_ok()
            && let Some(old) = legacy
        {
            let _ = fs::remove_file(old);
        }
        Self {
            path: Some(path),
            names: Mutex::new(names),
        }
    }

    pub(crate) fn get(&self, agent: &str, id: &str) -> Option<String> {
        let names = self
            .names
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        names.get(&key(agent, id)).cloned()
    }

    pub(crate) fn remember(&self, agent: &str, id: &str, title: &str) {
        let title = title.trim();
        if title.is_empty() || id.is_empty() {
            return;
        }
        let mut names = self
            .names
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        names.insert(key(agent, id), title.to_string());
        if let Some(path) = &self.path {
            let _ = write_titles(path, &names);
        }
    }
}

/// Use a saved title. This does not call the model.
pub(crate) fn use_saved(titles: &Titles, agent: &str, id: &str, value: &mut Value) {
    let Some(title) = titles.get(agent, id) else {
        return;
    };
    if let Some(object) = value.as_object_mut() {
        object.insert("title".to_string(), Value::String(title));
    }
}

pub(crate) async fn apply_async(titles: &Titles, agent: &str, id: &str, value: &mut Value) {
    if id.is_empty() {
        return;
    }
    if let Some(title) = titles.get(agent, id) {
        if let Some(object) = value.as_object_mut() {
            object.insert("title".to_string(), Value::String(title));
        }
        return;
    }
    let model = value
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let Some(source) = value
        .get("lines")
        .and_then(first_user)
        .filter(|text| !text.trim().is_empty())
    else {
        return;
    };
    let Some(title) = name_message(&model, &source).await else {
        return;
    };
    titles.remember(agent, id, &title);
    if let Some(object) = value.as_object_mut() {
        object.insert("title".to_string(), Value::String(title));
    }
}

/// One small completion. A failed call keeps the first line of the message.
pub(crate) async fn name_message(model: &str, message: &str) -> Option<String> {
    let message = source_text(message)?;
    let fallback = first_line(&message);
    let model = model.trim();
    if model.is_empty() {
        return fallback;
    }
    match tokio::time::timeout(TITLE_WAIT, ask(model, &message)).await {
        Ok(Ok(Some(title))) => Some(title),
        _ => fallback,
    }
}

/// The typed first message. A leading memory block is removed.
pub(crate) fn source_text(text: &str) -> Option<String> {
    let stripped = strip_memory(text);
    let trimmed = stripped.trim();
    if trimmed.is_empty() || trimmed.starts_with(MEMORY_OPEN) {
        return None;
    }
    Some(clip_chars(trimmed, SOURCE_CHARS))
}

/// The model reply, as one short line.
pub(crate) fn accept_title(raw: &str) -> Option<String> {
    let line = raw.lines().next()?.trim();
    let line = line.trim_matches(|ch: char| matches!(ch, '"' | '\'' | '`' | '“' | '”'));
    let line = line.trim();
    if line.is_empty() || line.starts_with(MEMORY_OPEN) || line.starts_with("<!--") {
        return None;
    }
    let title = clip_chars(line, TITLE_CHARS);
    if title.is_empty() { None } else { Some(title) }
}

fn first_user(lines: &Value) -> Option<String> {
    let lines = lines.as_array()?;
    for line in lines {
        if line.get("role").and_then(Value::as_str) != Some("user") {
            continue;
        }
        let text = line.get("text").and_then(Value::as_str).unwrap_or("");
        if let Some(source) = source_text(text) {
            return Some(source);
        }
    }
    None
}

fn first_line(text: &str) -> Option<String> {
    let line = text.lines().find(|line| !line.trim().is_empty())?.trim();
    let title = clip_chars(line, TITLE_CHARS);
    if title.is_empty() { None } else { Some(title) }
}

fn clip_chars(text: &str, max: usize) -> String {
    let mut out = String::new();
    for ch in text.chars().take(max) {
        out.push(ch);
    }
    out.trim().to_string()
}

async fn ask(model: &str, message: &str) -> Result<Option<String>, String> {
    let http = HttpClient::new(ClientConfig::default()).map_err(|error| error.to_string())?;
    let base_url = crate::models::gateway_or_openai_base_url_env();
    let mut options = ChatOptions::new(&base_url, "", model);
    options.provider_credentials = Some(std::sync::Arc::new(
        crate::models::provider_credentials_env(),
    ));
    options.max_tool_rounds = 1;
    options.max_completion_tokens = Some(32);
    options.system_prompt = Some(TITLE_SYSTEM.to_string());
    let outcome = complete_with_tools(
        &http,
        &ToolRegistry::new(),
        &HookRegistry::new(),
        &GuardrailRegistry::new(),
        vec![ChatMessage::text("user", message)],
        &options,
    )
    .await
    .map_err(|error| error.to_string())?;
    Ok(outcome.content.as_deref().and_then(accept_title))
}

fn key(agent: &str, id: &str) -> String {
    format!("{agent}/{id}")
}

pub(crate) fn state_dir(config_dir: Option<&Path>) -> PathBuf {
    match config_dir {
        Some(dir) => dir.to_path_buf(),
        None => std::env::var_os("MANCER_CONFIG")
            .filter(|val| !val.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(home_dir),
    }
}

fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".mancer")
}

fn read_titles(path: &Path) -> Option<BTreeMap<String, String>> {
    let text = fs::read_to_string(path).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    let object = value.as_object()?;
    let mut names = BTreeMap::new();
    for (key, title) in object {
        let Some(title) = title.as_str() else {
            continue;
        };
        let title = title.trim();
        if key.is_empty() || title.is_empty() {
            continue;
        }
        names.insert(key.clone(), title.to_string());
    }
    Some(names)
}

fn write_titles(path: &Path, names: &BTreeMap<String, String>) -> Result<(), String> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        set_private(parent)?;
    }
    let mut object = serde_json::Map::new();
    for (key, title) in names {
        object.insert(key.clone(), Value::String(title.clone()));
    }
    let value = Value::Object(object);
    let bytes = serde_json::to_vec_pretty(&value).map_err(|error| error.to_string())?;
    let temp = path.with_extension("json.tmp");
    fs::write(&temp, bytes).map_err(|error| error.to_string())?;
    fs::rename(&temp, path).map_err(|error| error.to_string())
}

fn set_private(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::{Titles, accept_title, source_text};
    use mancer_acp::{MEMORY_CLOSE, MEMORY_OPEN};

    #[test]
    fn a_title_is_one_short_line() {
        assert_eq!(
            accept_title("  \"Nick says hello\"\nmore").as_deref(),
            Some("Nick says hello")
        );
        assert!(accept_title("   ").is_none());
        assert!(accept_title("<!-- mancer-memory -->").is_none());
    }

    #[test]
    fn the_first_message_drops_a_leading_memory_block() {
        let text = format!("{MEMORY_OPEN}\nNick\n{MEMORY_CLOSE}\n\nHi Harn. My name is Nick.");
        assert_eq!(
            source_text(&text).as_deref(),
            Some("Hi Harn. My name is Nick.")
        );
        assert!(source_text("<!-- mancer-memory --> ## Mode").is_none());
    }

    #[test]
    fn a_saved_title_is_reused() -> Result<(), String> {
        let dir = std::env::temp_dir().join(format!("mancer-titles-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
        let titles = Titles::open(Some(&dir));
        titles.remember("harn", "t1", "Nick says hello");
        assert_eq!(titles.get("harn", "t1").as_deref(), Some("Nick says hello"));
        let again = Titles::open(Some(&dir));
        assert_eq!(again.get("harn", "t1").as_deref(), Some("Nick says hello"));
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn a_config_copy_moves_into_the_state_directory() -> Result<(), String> {
        let root = std::env::temp_dir().join(format!("mancer-title-move-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let config = root.join("config");
        let state = root.join("state");
        std::fs::create_dir_all(&config).map_err(|error| error.to_string())?;
        std::fs::write(config.join("titles.json"), r#"{"harn/t1":"Hello"}"#)
            .map_err(|error| error.to_string())?;
        let titles = Titles::open_at(&state, Some(&config));
        assert_eq!(titles.get("harn", "t1").as_deref(), Some("Hello"));
        assert!(state.join("titles.json").is_file());
        assert!(!config.join("titles.json").exists());
        let again = Titles::open_at(&state, None);
        assert_eq!(again.get("harn", "t1").as_deref(), Some("Hello"));
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }
}
