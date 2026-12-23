//! Private model keys. The file is `~/.mancer/credentials`.
//!
//! The environment wins. The file fills a missing key. Errors do not include the key.

use std::fs;
use std::path::{Path, PathBuf};

use mancer_protocol::{SetupKey, SetupProvider};
use superglue::providers::{ProviderCredentials, ProviderId};

const OPENAI: &str = "OPENAI_API_KEY";
const GATEWAY_URL: &str = "SUPERGLUE_GATEWAY_URL";
const GATEWAY_KEY: &str = "SUPERGLUE_GATEWAY_KEY";

const ENV_KEYS: &[&str] = &[
    OPENAI,
    "ANTHROPIC_API_KEY",
    "XAI_API_KEY",
    "GROQ_API_KEY",
    "OPENROUTER_API_KEY",
    "OPENROUTER_GATEWAY_KEY",
    "RUNINFRA_GATEWAY_KEY",
    "VERCEL_GATEWAY_KEY",
    "AWS_BEARER_TOKEN_BEDROCK",
    "TYPESAFE_API_KEY",
    GATEWAY_KEY,
];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Stored {
    openai: Option<String>,
    gateway_url: Option<String>,
    gateway_key: Option<String>,
}

impl Stored {
    fn has_key(&self) -> bool {
        self.openai.is_some() || self.gateway_key.is_some()
    }
}

pub(crate) fn credentials_path() -> PathBuf {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join(".mancer").join("credentials")
}

/// True when the environment or the private file has a model key.
pub(crate) fn key_present() -> bool {
    env_has_key() || load(&credentials_path()).has_key()
}

/// Fill missing provider credentials from the private file.
pub(crate) fn apply_file(creds: &mut ProviderCredentials) {
    apply_file_at(creds, &credentials_path());
}

pub(crate) fn apply_file_at(creds: &mut ProviderCredentials, path: &Path) {
    let stored = load(path);
    if !creds.has_key(ProviderId::OpenAi)
        && let Some(key) = stored.openai
    {
        creds.insert_key(ProviderId::OpenAi, key);
    }
    if !creds.uses_gateway()
        && let (Some(url), Some(key)) = (stored.gateway_url, stored.gateway_key)
        && coven::allowed_gateway_url(&url)
    {
        creds.set_gateway(url, key);
    }
}

/// Gateway URL and key from the file when the environment has no gateway key.
pub(crate) fn gateway_from_file() -> Option<(String, String)> {
    if env_non_empty(GATEWAY_KEY).is_some() {
        return None;
    }
    let stored = load(&credentials_path());
    let url = stored.gateway_url?;
    let key = stored.gateway_key?;
    coven::allowed_gateway_url(&url).then_some((url, key))
}

/// OpenAI key from the file when `OPENAI_API_KEY` is empty.
pub(crate) fn openai_from_file() -> Option<String> {
    if env_non_empty(OPENAI).is_some() {
        return None;
    }
    load(&credentials_path()).openai
}

/// Store one key. The error does not include the key.
pub(crate) fn save(key: &SetupKey) -> Result<(), &'static str> {
    save_at(&credentials_path(), key)
}

pub(crate) fn save_at(path: &Path, key: &SetupKey) -> Result<(), &'static str> {
    if key.provider == SetupProvider::Gateway {
        let url = key.base_url.as_deref().unwrap_or("");
        if !coven::allowed_gateway_url(url) {
            return Err("the gateway URL is not allowed");
        }
    }
    let mut stored = load(path);
    match key.provider {
        SetupProvider::OpenAi => {
            stored.openai = Some(key.api_key.clone());
            stored.gateway_url = None;
            stored.gateway_key = None;
        }
        SetupProvider::Gateway => {
            stored.openai = None;
            stored.gateway_url = key.base_url.clone();
            stored.gateway_key = Some(key.api_key.clone());
        }
    }
    write_private(path, &render(&stored)).map_err(|_| "the credentials file could not be saved")
}

/// Replace a secret in an error. An empty secret leaves the text unchanged.
pub(crate) fn redact(message: &str, secret: &str) -> String {
    if secret.is_empty() {
        return message.to_string();
    }
    message.replace(secret, "the key")
}

fn env_has_key() -> bool {
    ENV_KEYS.iter().any(|name| env_non_empty(name).is_some())
}

fn env_non_empty(name: &str) -> Option<String> {
    let value = std::env::var(name).ok()?;
    let value = value.trim();
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

fn load(path: &Path) -> Stored {
    let Ok(text) = fs::read_to_string(path) else {
        return Stored::default();
    };
    let mut stored = Stored::default();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((name, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        match name.trim() {
            OPENAI => stored.openai = Some(value.to_string()),
            GATEWAY_URL => stored.gateway_url = Some(value.to_string()),
            GATEWAY_KEY => stored.gateway_key = Some(value.to_string()),
            _ => {}
        }
    }
    stored
}

fn render(stored: &Stored) -> String {
    let mut lines = Vec::new();
    if let Some(key) = &stored.openai {
        lines.push(format!("{OPENAI}={key}"));
    }
    if let Some(url) = &stored.gateway_url {
        lines.push(format!("{GATEWAY_URL}={url}"));
    }
    if let Some(key) = &stored.gateway_key {
        lines.push(format!("{GATEWAY_KEY}={key}"));
    }
    if lines.is_empty() {
        String::new()
    } else {
        format!("{}\n", lines.join("\n"))
    }
}

fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
        set_mode(dir, 0o700)?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, text)?;
    set_mode(&tmp, 0o600)?;
    fs::rename(&tmp, path)?;
    set_mode(path, 0o600)?;
    Ok(())
}

fn set_mode(path: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn key_id(creds: &ProviderCredentials) -> superglue::providers::ApiKeyId {
        superglue::providers::api_key_id(
            &creds
                .direct_key(ProviderId::OpenAi)
                .unwrap_or_else(|| panic!("key")),
        )
    }

    fn expected_id(value: &str) -> superglue::providers::ApiKeyId {
        let mut creds = ProviderCredentials::new();
        creds.insert_key(ProviderId::OpenAi, value);
        key_id(&creds)
    }

    fn temp_file(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "mancer-credentials-{}-{}",
            std::process::id(),
            name
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap_or_else(|error| panic!("{error:?}"));
        dir.join("credentials")
    }

    #[test]
    fn a_saved_openai_key_is_private_and_fills_an_empty_credential() {
        let path = temp_file("openai");
        let key = SetupKey {
            provider: SetupProvider::OpenAi,
            api_key: "sk-test-value".to_string(),
            base_url: None,
        };
        save_at(&path, &key).unwrap_or_else(|error| panic!("{error:?}"));
        let mode = fs::metadata(&path)
            .unwrap_or_else(|error| panic!("{error:?}"))
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        let mut creds = ProviderCredentials::new();
        apply_file_at(&mut creds, &path);
        assert_eq!(key_id(&creds), expected_id("sk-test-value"));
        let _ = fs::remove_dir_all(path.parent().unwrap_or_else(|| panic!("missing value")));
    }

    #[test]
    fn an_existing_key_wins_over_the_file() {
        let path = temp_file("env");
        let key = SetupKey {
            provider: SetupProvider::OpenAi,
            api_key: "from-file".to_string(),
            base_url: None,
        };
        save_at(&path, &key).unwrap_or_else(|error| panic!("{error:?}"));
        let mut creds = ProviderCredentials::new();
        creds.insert_key(ProviderId::OpenAi, "from-env");
        apply_file_at(&mut creds, &path);
        assert_eq!(key_id(&creds), expected_id("from-env"));
        let _ = fs::remove_dir_all(path.parent().unwrap_or_else(|| panic!("missing value")));
    }

    #[test]
    fn a_rejected_url_error_does_not_include_the_key() {
        let path = temp_file("bad-url");
        let key = SetupKey {
            provider: SetupProvider::Gateway,
            api_key: "gw-secret".to_string(),
            base_url: Some("http://evil.example".to_string()),
        };
        let error = save_at(&path, &key).map_or_else(|error| error, |_| panic!("url"));
        assert_eq!(error, "the gateway URL is not allowed");
        assert!(!error.contains("gw-secret"));
        assert!(!path.exists());
        let _ = fs::remove_dir_all(path.parent().unwrap_or_else(|| panic!("missing value")));
    }

    #[test]
    fn redact_removes_the_secret() {
        assert_eq!(redact("failed gw-secret", "gw-secret"), "failed the key");
        assert!(!redact("failed gw-secret", "gw-secret").contains("gw-secret"));
    }
}
