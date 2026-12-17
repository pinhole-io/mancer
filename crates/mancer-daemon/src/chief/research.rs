//! Chief `research` tool. It runs Charlotte's fixed research graph.

use std::sync::Arc;

use charlotte::{research_chat_options_from, run_research_graph};
use mancer_protocol::{Decision, RequestSource, ToolKind};
use secrecy::{ExposeSecret, SecretString};
use serde_json::{Value, json};
use superglue::providers::{ProviderCredentials, ProviderId};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::Settings;
use crate::models::provider_credentials;
use crate::server::approvals::{ApprovalSpec, evaluate_approval_async};

use super::tools::ChiefToolContext;

const QUERY_CAP: usize = 8_000;
const REPORT_CAP: usize = 16_000;
const BRIEF_ROUNDS: u32 = 4;
const STANDARD_ROUNDS: u32 = 20;
const DEEP_ROUNDS: u32 = 40;
const PUBLIC_WEB: &str = "search://public-web";

/// Model credentials and the one-at-a-time gate for a Chief research call.
#[derive(Clone)]
pub(super) struct ResearchSession {
    model: String,
    api_key: SecretString,
    base_url: String,
    cancel: CancellationToken,
    gate: Arc<Mutex<()>>,
}

impl ResearchSession {
    /// Credentials for one Chief turn. An empty key stays empty until the tool runs.
    pub(super) fn open(
        settings: &Settings,
        model: &str,
        cancel: CancellationToken,
        gate: Arc<Mutex<()>>,
    ) -> Self {
        Self::from_credentials(provider_credentials(settings), model, cancel, gate)
    }

    /// Empty key and a local base URL. A call that passes approval stops before the graph.
    #[cfg(test)]
    pub(super) fn inert() -> Self {
        Self {
            model: "test-model".to_string(),
            api_key: SecretString::from(""),
            base_url: "http://127.0.0.1:9".to_string(),
            cancel: CancellationToken::new(),
            gate: Arc::new(Mutex::new(())),
        }
    }

    fn from_credentials(
        credentials: ProviderCredentials,
        model: &str,
        cancel: CancellationToken,
        gate: Arc<Mutex<()>>,
    ) -> Self {
        let api_key = credentials
            .key_for(ProviderId::OpenAi)
            .unwrap_or_else(|_| SecretString::from(""));
        Self {
            model: model.trim().to_string(),
            api_key,
            base_url: credentials.base_url_for(ProviderId::OpenAi),
            cancel,
            gate,
        }
    }
}

/// Run Charlotte's research graph for one Chief tool call.
pub(super) async fn exec_research(ctx: &ChiefToolContext, args: &Value) -> Result<Value, String> {
    let query = research_query(args)?;
    let rounds = research_rounds(args)?;
    approve_research(ctx, &query).await?;
    let _permit = ctx.research.gate.lock().await;
    let mut options = research_chat_options_from(
        ctx.research.api_key.expose_secret(),
        &ctx.research.base_url,
        &ctx.research.model,
        rounds,
        Some(ctx.research.cancel.clone()),
    )
    .map_err(|err| err.to_string())?;
    options.reasoning_effort = Some("none".to_string());
    let report = run_research_graph(
        &query,
        &[],
        ctx.research.cancel.clone(),
        options,
        rounds,
        |_| {},
        |_| {},
    )
    .await
    .map_err(|err| err.to_string())?;
    Ok(report_value(&report))
}

fn research_query(args: &Value) -> Result<String, String> {
    let Some(val) = args.get("query").and_then(Value::as_str) else {
        return Err(
            "missing required string field `query` (non-empty research question)".to_string(),
        );
    };
    if val.contains('\0') {
        return Err("invalid `query` (non-empty research question)".to_string());
    }
    let query = val.trim();
    if query.is_empty() {
        return Err("invalid `query` (non-empty research question)".to_string());
    }
    if query.chars().count() > QUERY_CAP {
        return Err(format!("query exceeds {QUERY_CAP} characters"));
    }
    Ok(query.to_string())
}

/// Search and read rounds for one call. An omitted level is `standard`.
fn research_rounds(args: &Value) -> Result<u32, String> {
    let Some(value) = args.get("level") else {
        return Ok(STANDARD_ROUNDS);
    };
    if value.is_null() {
        return Ok(STANDARD_ROUNDS);
    }
    let Some(level) = value.as_str() else {
        return Err("invalid `level` (expected brief, standard, or deep)".to_string());
    };
    match level {
        "brief" => Ok(BRIEF_ROUNDS),
        "standard" => Ok(STANDARD_ROUNDS),
        "deep" => Ok(DEEP_ROUNDS),
        other => Err(format!(
            "invalid `level` '{other}' (expected brief, standard, or deep)"
        )),
    }
}

async fn approve_research(ctx: &ChiefToolContext, query: &str) -> Result<(), String> {
    let spec = ApprovalSpec {
        source: RequestSource::Chief {
            thread_id: ctx.thread_id.clone(),
        },
        kind: ToolKind::Fetch,
        title: "research".to_string(),
        command: None,
        path: None,
        project: Some(ctx.folder.display().to_string()),
        resource: Some(PUBLIC_WEB.to_string()),
        input: query.to_string(),
        requires_human: false,
    };
    match evaluate_approval_async(&ctx.lua, &ctx.hub, &ctx.folder, spec).await {
        Decision::Allow | Decision::AllowAlways => Ok(()),
        Decision::Deny => Err("permission required".to_string()),
    }
}

fn report_value(report: &str) -> Value {
    if report.chars().count() <= REPORT_CAP {
        return json!({ "report": report });
    }
    let clipped: String = report.chars().take(REPORT_CAP).collect();
    json!({ "report": clipped, "truncated": true })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{BRIEF_ROUNDS, DEEP_ROUNDS, STANDARD_ROUNDS, research_rounds};

    #[test]
    fn an_omitted_level_is_standard() {
        assert_eq!(research_rounds(&json!({})).unwrap(), STANDARD_ROUNDS);
        assert_eq!(
            research_rounds(&json!({ "level": null })).unwrap(),
            STANDARD_ROUNDS
        );
    }

    #[test]
    fn the_chief_selects_brief_or_deep() {
        assert_eq!(
            research_rounds(&json!({ "level": "brief" })).unwrap(),
            BRIEF_ROUNDS
        );
        assert_eq!(
            research_rounds(&json!({ "level": "deep" })).unwrap(),
            DEEP_ROUNDS
        );
    }

    #[test]
    fn an_unknown_level_is_rejected() {
        let err = research_rounds(&json!({ "level": "ultra" })).unwrap_err();
        assert!(err.contains("invalid `level`"));
    }
}
