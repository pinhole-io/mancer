//! Harn-backed SuperGlue gateway credentials and live model catalog resolution
//! for every in-process model caller inside `mancerd` (Chief, Coven bots, and titles).

use std::collections::BTreeMap;

use coven::{DEFAULT_MODEL, DEFAULT_THINKING};
use jig::{ApiMode, SuperGlueCompleter};
use mancer_protocol::{ContextUsage, ModelList};
use superglue::http::HttpClient;
use superglue::providers::{ProviderCredentials, ProviderId};

use crate::Settings;

const DEFAULT_OPENAI_BASE_URL: &str = "https://api.openai.com";
const GATEWAY_KEY_ENV: &str = "SUPERGLUE_GATEWAY_KEY";

/// Returns the context window capacity in tokens for `model`.
pub(crate) fn context_window(model: &str) -> u64 {
    harn::runtime::context_window(model)
}

/// Builds a [`ContextUsage`] snapshot for `model` and `used` tokens when the model window is known.
pub(crate) fn context_usage(model: &str, used: u64) -> Option<ContextUsage> {
    let size = context_window(model);
    (size > 0).then_some(ContextUsage {
        used,
        size,
        prompt: None,
        cached: None,
    })
}

/// Attach last-call cache counts to a context snapshot.
pub(crate) fn with_last_call_cache(
    mut usage: ContextUsage,
    prompt: Option<u64>,
    cached: Option<u64>,
) -> ContextUsage {
    usage.prompt = prompt;
    usage.cached = cached;
    usage
}

/// Returns provider credentials matching `harn`'s SuperGlue gateway configuration,
/// honoring explicit test/override settings when supplied on [`Settings`].
pub(crate) fn provider_credentials(settings: &Settings) -> ProviderCredentials {
    let explicit_key = trimmed(settings.model_api_key.as_deref());
    let explicit_url = trimmed(settings.model_base_url.as_deref());
    if explicit_key.is_some() || explicit_url.is_some() {
        let mut creds = ProviderCredentials::from_env();
        let base_url = explicit_url
            .map(str::to_owned)
            .unwrap_or_else(|| gateway_or_openai_base_url(settings));
        if let Some(api_key) = explicit_key {
            creds.insert_key(ProviderId::OpenAi, api_key);
        }
        creds.insert_base_url(ProviderId::OpenAi, base_url);
        return creds;
    }
    let mut creds = provider_credentials_env();
    crate::credentials::apply_file(&mut creds);
    creds
}

/// Returns provider credentials directly from `harn::runtime::provider_credentials`.
pub(crate) fn provider_credentials_env() -> ProviderCredentials {
    harn::runtime::provider_credentials()
}

/// Returns the effective OpenAI-compatible base URL for callers that require a base URL string.
pub(crate) fn gateway_or_openai_base_url(settings: &Settings) -> String {
    if let Some(url) = trimmed(settings.model_base_url.as_deref()) {
        return url.to_owned();
    }
    gateway_or_openai_base_url_env()
}

/// Returns the effective gateway or OpenAI base URL from the environment.
pub(crate) fn gateway_or_openai_base_url_env() -> String {
    if let Some(url) = harn::runtime::gateway_base_url() {
        return url;
    }
    if let Some(url) = env_non_empty("OPENAI_BASE_URL")
        && coven::allowed_gateway_url(&url)
    {
        return url;
    }
    DEFAULT_OPENAI_BASE_URL.to_owned()
}

/// Builds a `SuperGlueCompleter` configured identically to `harn` (gateway via
/// `ProviderCredentials`, explicit base URL override only when set).
pub(crate) fn build_completer(http: HttpClient, settings: &Settings) -> SuperGlueCompleter {
    let mut completer = SuperGlueCompleter::from_client(http).with_mode(ApiMode::ChatCompletions);
    if let Some(url) = trimmed(settings.model_base_url.as_deref()) {
        completer = completer.with_base_url(url);
    } else if harn::runtime::gateway_base_url().is_none()
        && let Some(url) = env_non_empty("OPENAI_BASE_URL")
        && coven::allowed_gateway_url(&url)
    {
        completer = completer.with_base_url(url);
    }
    completer.set_credentials(provider_credentials(settings));
    completer
}

/// Returns the default model and thinking level from `harn::Config`, falling back to `coven` defaults.
pub(crate) fn default_model_and_thinking() -> (String, String) {
    if let Ok(cfg) = harn::Config::load(harn::CliOverrides::default()) {
        let model = if cfg.model.trim().is_empty() {
            DEFAULT_MODEL.to_string()
        } else {
            cfg.model
        };
        let thinking = if cfg.thinking.trim().is_empty() {
            DEFAULT_THINKING.to_string()
        } else {
            cfg.thinking
        };
        return (model, thinking);
    }
    (DEFAULT_MODEL.to_string(), DEFAULT_THINKING.to_string())
}

/// Delegates reasoning levels to `harn::runtime::thinking_levels`.
pub(crate) fn thinking_levels(model: &str) -> Vec<String> {
    harn::runtime::thinking_levels(model)
}

/// Fetches the live model catalog using `harn::runtime::model_catalog` (SuperGlue gateway),
/// falling back to direct OpenAI/OpenRouter discovery only when no SuperGlue gateway key is set.
pub(crate) async fn fetch_catalog(
    http: &HttpClient,
    settings: &Settings,
) -> Result<Vec<String>, String> {
    if trimmed(settings.model_base_url.as_deref()).is_some() {
        let key = settings.model_api_key.as_deref().unwrap_or("");
        return coven::fetch_model_catalog(
            http,
            settings.model_base_url.as_deref(),
            settings.model_api_key.as_deref(),
        )
        .await
        .map_err(|error| crate::credentials::redact(&error, key));
    }

    if let Some((url, key)) = crate::credentials::gateway_from_file() {
        return coven::fetch_model_catalog(http, Some(&url), Some(&key))
            .await
            .map_err(|error| crate::credentials::redact(&error, &key));
    }

    match harn::runtime::model_catalog().await {
        Ok(models) => Ok(models),
        Err(harn_err) => {
            if env_non_empty(GATEWAY_KEY_ENV).is_some() {
                return Err(format!("model catalog failed: {harn_err}"));
            }
            let file_key = crate::credentials::openai_from_file();
            let key = settings.model_api_key.as_deref().or(file_key.as_deref());
            coven::fetch_model_catalog(http, None, key)
                .await
                .map_err(|fallback_err| {
                    crate::credentials::redact(
                        &format!("model catalog failed: {fallback_err}"),
                        key.unwrap_or(""),
                    )
                })
        }
    }
}

/// Resolves the live model list strictly, propagating catalog errors to the caller.
pub(crate) async fn resolve_model_list_strict(
    http: &HttpClient,
    settings: &Settings,
    configured_model: Option<&str>,
    configured_thinking: Option<&str>,
) -> Result<ModelList, String> {
    let models = fetch_catalog(http, settings).await.inspect_err(|err| {
        eprintln!("mancerd: {err}");
    })?;
    Ok(assemble_model_list(
        models,
        configured_model,
        configured_thinking,
    ))
}

/// Resolves the live model list without failing thread opening or prompts if the catalog endpoint is unreachable.
pub(crate) async fn resolve_model_list_best_effort(
    http: &HttpClient,
    settings: &Settings,
    configured_model: Option<&str>,
    configured_thinking: Option<&str>,
) -> ModelList {
    let models = match fetch_catalog(http, settings).await {
        Ok(models) => models,
        Err(err) => {
            eprintln!("mancerd: {err}");
            Vec::new()
        }
    };
    assemble_model_list(models, configured_model, configured_thinking)
}

pub(crate) fn assemble_model_list(
    mut models: Vec<String>,
    configured_model: Option<&str>,
    configured_thinking: Option<&str>,
) -> ModelList {
    let (default_model, default_thinking) = default_model_and_thinking();
    let explicit_model = trimmed(configured_model).map(|model| qualify_saved_model(model, &models));
    let current = match explicit_model {
        Some(model) => model,
        None => {
            if models.is_empty() || models.iter().any(|m| m == &default_model) {
                default_model
            } else {
                models[0].clone()
            }
        }
    };
    if !current.is_empty() && !models.iter().any(|m| m == &current) {
        models.insert(0, current.clone());
    }
    let thinking = trimmed(configured_thinking)
        .map(str::to_string)
        .unwrap_or(default_thinking);
    let thinking = harn::runtime::accepted_thinking(&current, &thinking);
    let levels = thinking_levels(&current);
    let mut catalog_levels = BTreeMap::new();
    for model in &models {
        catalog_levels.insert(model.clone(), thinking_levels(model));
    }
    ModelList {
        current,
        thinking,
        models,
        levels,
        catalog_levels,
    }
}

/// A saved OpenAI id from an older catalog is `gpt-6-luna`. Match `openai:gpt-6-luna`.
fn qualify_saved_model(model: &str, models: &[String]) -> String {
    if models.iter().any(|id| id == model) {
        return model.to_string();
    }
    if !model.contains(':') {
        let prefixed = format!("openai:{model}");
        if models.iter().any(|id| id == &prefixed) {
            return prefixed;
        }
    }
    model.to_string()
}

pub(crate) fn attach_catalog_levels(
    current: String,
    thinking: String,
    mut models: Vec<String>,
    levels: Vec<String>,
) -> ModelList {
    if !current.is_empty() && !models.iter().any(|id| id == &current) {
        models.insert(0, current.clone());
    }
    let mut catalog_levels = BTreeMap::new();
    for model in &models {
        catalog_levels.insert(model.clone(), thinking_levels(model));
    }
    ModelList {
        current,
        thinking,
        models,
        levels,
        catalog_levels,
    }
}

fn trimmed(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|val| !val.is_empty())
}

fn env_non_empty(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|val| val.trim().to_owned())
        .filter(|val| !val.is_empty())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use serde_json::json;
    use superglue::http::{ClientConfig, HttpClient};
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::{
        assemble_model_list, provider_credentials, resolve_model_list_strict, thinking_levels,
    };
    use crate::Settings;

    #[test]
    fn explicit_override_does_not_route_through_gateway() {
        let settings = Settings::new(PathBuf::from("."), PathBuf::from("/tmp/test.sock"))
            .with_model_base_url("http://127.0.0.1:9999")
            .with_model_api_key("test-key");
        let creds = provider_credentials(&settings);
        assert!(!creds.uses_gateway());
        assert_eq!(
            creds.base_url_for(superglue::providers::ProviderId::OpenAi),
            "http://127.0.0.1:9999"
        );
    }

    #[test]
    fn assemble_model_list_preserves_catalog_and_harn_thinking_levels() {
        let list = assemble_model_list(
            vec![
                "openai:gpt-6-luna".to_string(),
                "anthropic:claude-opus-4-6".to_string(),
            ],
            Some("anthropic:claude-opus-4-6"),
            None,
        );
        assert_eq!(list.current, "anthropic:claude-opus-4-6");
        assert_eq!(list.models.len(), 2);
        assert_eq!(list.levels, thinking_levels("anthropic:claude-opus-4-6"));
        assert_eq!(
            list.catalog_levels
                .get("openai:gpt-6-luna")
                .map(Vec::as_slice),
            Some(thinking_levels("openai:gpt-6-luna").as_slice())
        );
    }

    #[test]
    fn luna_keeps_high_thinking() {
        let list = assemble_model_list(
            vec![
                "openai:gpt-6-luna".to_string(),
                "openai:gpt-5.4".to_string(),
            ],
            Some("openai:gpt-6-luna"),
            Some("high"),
        );
        assert_eq!(list.current, "openai:gpt-6-luna");
        assert_eq!(list.thinking, "high");
        assert_eq!(list.levels, thinking_levels("openai:gpt-6-luna"));
        assert_eq!(list.models.len(), 2);
        assert_eq!(
            list.catalog_levels
                .get("openai:gpt-5.4")
                .map(|levels| levels.iter().any(|level| level == "high")),
            Some(true)
        );
    }

    #[test]
    fn bare_openai_saved_model_uses_the_prefixed_catalog_id() {
        let list = assemble_model_list(
            vec!["openai:gpt-6-luna".to_string(), "openai:gpt-4o".to_string()],
            Some("gpt-6-luna"),
            None,
        );
        assert_eq!(list.current, "openai:gpt-6-luna");
        assert_eq!(list.models.len(), 2);
    }

    #[tokio::test]
    async fn strict_catalog_propagates_http_errors() -> Result<(), String> {
        let mock = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .and(header("authorization", "Bearer bad-key"))
            .respond_with(ResponseTemplate::new(401).set_body_json(json!({
                "error": { "message": "invalid API key" }
            })))
            .mount(&mock)
            .await;

        let http = HttpClient::new(ClientConfig::default()).map_err(|err| err.to_string())?;
        let settings = Settings::new(PathBuf::from("."), PathBuf::from("/tmp/test.sock"))
            .with_model_base_url(mock.uri())
            .with_model_api_key("bad-key");

        let Err(err) =
            resolve_model_list_strict(&http, &settings, Some("claude-sonnet-4-6"), None).await
        else {
            return Err("401 should fail strict catalog fetch".to_string());
        };
        assert!(!err.contains("bad-key"));
        Ok(())
    }
}
