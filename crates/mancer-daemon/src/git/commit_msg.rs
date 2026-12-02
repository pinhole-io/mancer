//! A short commit message from the current diff.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use coven::DEFAULT_MODEL;
use mancer_protocol::MAX_COMMIT_MESSAGE;
use superglue::chat::{ChatOptions, complete_with_tools};
use superglue::guardrails::GuardrailRegistry;
use superglue::hooks::HookRegistry;
use superglue::http::{ClientConfig, HttpClient};
use superglue::openai::ChatMessage;
use superglue::providers::ProviderCredentials;
use superglue::tools::ToolRegistry;

use super::{git_text, local_wait};

const DIFF_CAP: usize = 16 * 1024;
const MODEL_WAIT: Duration = Duration::from_secs(15);

const COMMIT_SYSTEM: &str = "Write a git commit message for the diff. The first line is a short subject. Add a blank line and a body only when the change needs one. Do not use quotes or markdown.";

pub(super) fn diff_text(repo: &Path) -> Result<String, String> {
    let staged = git_text(
        repo,
        &["diff", "--cached", "--no-ext-diff", "--no-color"],
        local_wait(),
    )?;
    let text = if staged.trim().is_empty() {
        git_text(repo, &["diff", "--no-ext-diff", "--no-color"], local_wait())?
    } else {
        staged
    };
    if text.trim().is_empty() {
        return Err("nothing to summarize".to_string());
    }
    Ok(clip(&text, DIFF_CAP))
}

pub(crate) async fn ask(diff: &str) -> Result<String, String> {
    ask_with(
        diff,
        &crate::models::gateway_or_openai_base_url_env(),
        crate::models::provider_credentials_env(),
    )
    .await
}

pub(crate) async fn ask_with(
    diff: &str,
    base_url: &str,
    credentials: ProviderCredentials,
) -> Result<String, String> {
    let http = HttpClient::new(ClientConfig::default()).map_err(|error| error.to_string())?;
    let mut options = ChatOptions::new(base_url, "", DEFAULT_MODEL);
    options.provider_credentials = Some(Arc::new(credentials));
    options.max_tool_rounds = 1;
    options.max_completion_tokens = Some(180);
    options.system_prompt = Some(COMMIT_SYSTEM.to_string());
    let tools = ToolRegistry::new();
    let hooks = HookRegistry::new();
    let guardrails = GuardrailRegistry::new();
    let asked = complete_with_tools(
        &http,
        &tools,
        &hooks,
        &guardrails,
        vec![ChatMessage::text("user", diff)],
        &options,
    );
    let outcome = tokio::time::timeout(MODEL_WAIT, asked)
        .await
        .map_err(|_| "the model timed out".to_string())?
        .map_err(|error| error.to_string())?;
    accept_message(outcome.content.as_deref().unwrap_or(""))
        .ok_or_else(|| "the model returned an empty message".to_string())
}

fn accept_message(raw: &str) -> Option<String> {
    let text = raw
        .trim()
        .trim_matches(|ch: char| matches!(ch, '"' | '\'' | '`'));
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let clipped = clip(text, MAX_COMMIT_MESSAGE);
    if clipped.is_empty() {
        None
    } else {
        Some(clipped)
    }
}

fn clip(text: &str, max: usize) -> String {
    let mut out = String::new();
    for ch in text.chars().take(max) {
        out.push(ch);
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::ask_with;
    use crate::Settings;
    use crate::models::provider_credentials;
    use serde_json::json;
    use std::path::PathBuf;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn an_empty_model_reply_is_rejected() {
        assert!(super::accept_message("   ").is_none());
        assert_eq!(
            super::accept_message("\"Add the panel\"").as_deref(),
            Some("Add the panel")
        );
    }

    #[tokio::test]
    async fn a_mocked_model_writes_the_commit_message() -> Result<(), String> {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "chatcmpl-test",
                "object": "chat.completion",
                "model": "mock",
                "choices": [{
                    "index": 0,
                    "message": { "role": "assistant", "content": "Add the git panel" },
                    "finish_reason": "stop"
                }]
            })))
            .mount(&server)
            .await;
        let settings = Settings::new(PathBuf::from("."), PathBuf::from("/tmp/mancer-git.sock"))
            .with_model_base_url(server.uri())
            .with_model_api_key("test-key");
        let message = ask_with(
            "diff --git a/src/lib.rs b/src/lib.rs\n+panel\n",
            &server.uri(),
            provider_credentials(&settings),
        )
        .await?;
        if message != "Add the git panel" {
            return Err(message);
        }
        Ok(())
    }
}
