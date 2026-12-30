//! Chief `research` tool. It runs Charlotte's topic research orchestrator.

use std::sync::{Arc, Mutex as StdMutex};

use charlotte::{
    ResearchEvent, ResearchGraphWatch, ResearchPage, TopicResearchConfig,
    research_chat_options_from, run_topic_research_with,
};
use mancer_protocol::{Decision, RequestSource, ServerNotice, ToolKind, TurnSource};
use secrecy::{ExposeSecret, SecretString};
use serde_json::{Value, json};
use superglue::providers::{ProviderCredentials, ProviderId};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::Settings;
use crate::models::provider_credentials;
use crate::server::Hub;
use crate::server::approvals::{ApprovalSpec, evaluate_approval_async};

use super::tools::ChiefToolContext;

const QUERY_CAP: usize = 8_000;
const REPORT_CAP: usize = 16_000;
const BRIEF_ROUNDS: u32 = 4;
const STANDARD_ROUNDS: u32 = 20;
const DEEP_ROUNDS: u32 = 40;
const BRIEF_FACETS: usize = 2;
const STANDARD_FACETS: usize = 4;
const DEEP_FACETS: usize = 8;
const MAX_FACETS: usize = 8;
/// No practical cap. The tool loop stops when the model stops, or when the call is cancelled.
const MAX_ROUNDS: u32 = u32::MAX;
const LEVELS: &str = "brief, standard, deep, or max";
const PUBLIC_WEB: &str = "search://public-web";
const FEED_CAP: usize = 120;
const FEED_DETAIL_CHARS: usize = 160;

/// How far one research call may go.
#[derive(Debug)]
struct ResearchDepth {
    rounds: u32,
    /// Facet width for the topic orchestrator.
    max_facets: usize,
    /// When true, the report is returned whole.
    full_report: bool,
}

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

/// Run Charlotte's topic research for one Chief tool call.
pub(super) async fn exec_research(ctx: &ChiefToolContext, args: &Value) -> Result<Value, String> {
    let query = research_query(args)?;
    let depth = research_depth(args)?;
    approve_research(ctx, &query).await?;
    let _permit = ctx.research.gate.lock().await;
    let mut options = research_chat_options_from(
        ctx.research.api_key.expose_secret(),
        &ctx.research.base_url,
        &ctx.research.model,
        depth.rounds,
        Some(ctx.research.cancel.clone()),
    )
    .map_err(|err| err.to_string())?;
    options.reasoning_effort = Some("none".to_string());
    let feed = Arc::clone(&ctx.research_feed);
    let report = run_topic_research_with(
        &query,
        &[],
        ctx.research.cancel.clone(),
        options,
        TopicResearchConfig {
            tool_rounds: depth.rounds,
            max_facets: depth.max_facets,
            ..TopicResearchConfig::default()
        },
        ResearchGraphWatch {
            on_node: |_| {},
            on_plan: |_| {},
            on_event: move |event| feed.note(&event),
        },
    )
    .await
    .map_err(|err| err.to_string())?;
    Ok(finish_report(&report, depth.full_report))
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

/// Search and read depth for one call. An omitted level is `standard`.
///
/// `max` does not cap those rounds, and it does not cut the report.
fn research_depth(args: &Value) -> Result<ResearchDepth, String> {
    let Some(value) = args.get("level") else {
        return Ok(capped(STANDARD_ROUNDS, STANDARD_FACETS));
    };
    if value.is_null() {
        return Ok(capped(STANDARD_ROUNDS, STANDARD_FACETS));
    }
    let Some(level) = value.as_str() else {
        return Err(format!("invalid `level` (expected {LEVELS})"));
    };
    match level {
        "brief" => Ok(capped(BRIEF_ROUNDS, BRIEF_FACETS)),
        "standard" => Ok(capped(STANDARD_ROUNDS, STANDARD_FACETS)),
        "deep" => Ok(capped(DEEP_ROUNDS, DEEP_FACETS)),
        "max" => Ok(ResearchDepth {
            rounds: MAX_ROUNDS,
            max_facets: MAX_FACETS,
            full_report: true,
        }),
        other => Err(format!("invalid `level` '{other}' (expected {LEVELS})")),
    }
}

fn capped(rounds: u32, max_facets: usize) -> ResearchDepth {
    ResearchDepth {
        rounds,
        max_facets,
        full_report: false,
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

/// Lines the desk shows on the running research card.
///
/// Notes that arrive before the call id is known stay here. The next bind publishes them.
pub(super) struct ResearchFeed {
    log: ResearchLog,
    hub: Arc<Hub>,
    source: TurnSource,
}

impl ResearchFeed {
    pub(super) fn open(hub: Arc<Hub>, source: TurnSource) -> Arc<Self> {
        Arc::new(Self {
            log: ResearchLog::new(),
            hub,
            source,
        })
    }

    /// Attach this log to the research tool card.
    ///
    /// A later call drops the previous lines. The first bind publishes any notes already stored.
    pub(super) fn bind(&self, id: &str) {
        if let Some(text) = self.log.bind(id) {
            self.publish(id, &text);
        }
    }

    fn note(&self, event: &ResearchEvent) {
        let Some(text) = self.log.note(event) else {
            return;
        };
        let Some(id) = self.log.call_id() else {
            return;
        };
        self.publish(&id, &text);
    }

    fn publish(&self, id: &str, text: &str) {
        self.hub.send_event(ServerNotice::Tool {
            source: self.source.clone(),
            id: id.to_string(),
            text: String::new(),
            input: text.to_string(),
            output: String::new(),
            changes: Vec::new(),
        });
    }
}

struct ResearchLog {
    call_id: StdMutex<Option<String>>,
    lines: StdMutex<Vec<String>>,
}

impl ResearchLog {
    fn new() -> Self {
        Self {
            call_id: StdMutex::new(None),
            lines: StdMutex::new(Vec::new()),
        }
    }

    fn call_id(&self) -> Option<String> {
        self.call_id
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clone()
    }

    fn bind(&self, id: &str) -> Option<String> {
        if id.is_empty() {
            return None;
        }
        let mut slot = self.call_id.lock().unwrap_or_else(|err| err.into_inner());
        match slot.as_deref() {
            Some(current) if current == id => None,
            Some(_) => {
                *slot = Some(id.to_string());
                drop(slot);
                self.lines
                    .lock()
                    .unwrap_or_else(|err| err.into_inner())
                    .clear();
                None
            }
            None => {
                *slot = Some(id.to_string());
                drop(slot);
                self.text()
            }
        }
    }

    fn note(&self, event: &ResearchEvent) -> Option<String> {
        let extra = feed_lines(event);
        if extra.is_empty() {
            return None;
        }
        {
            let mut lines = self.lines.lock().unwrap_or_else(|err| err.into_inner());
            lines.extend(extra);
            let overflow = lines.len().saturating_sub(FEED_CAP);
            if overflow > 0 {
                lines.drain(0..overflow);
            }
        }
        if self.call_id().is_none() {
            None
        } else {
            self.text()
        }
    }

    fn text(&self) -> Option<String> {
        let lines = self.lines.lock().unwrap_or_else(|err| err.into_inner());
        if lines.is_empty() {
            None
        } else {
            Some(lines.join("\n"))
        }
    }
}

fn feed_lines(event: &ResearchEvent) -> Vec<String> {
    match event {
        ResearchEvent::Phase { node, preview } => phase_feed_line(node, preview),
        ResearchEvent::Query(query) => one_line("search", query),
        ResearchEvent::Sources { pages, .. } => {
            if pages.is_empty() {
                vec!["no sources".to_string()]
            } else {
                pages.iter().filter_map(source_line).collect()
            }
        }
        ResearchEvent::Reading(url) => one_line("read", &show_url(url)),
    }
}

/// Keeps a phase body on one feed record. A line break becomes U+2028.
const PHASE_BREAK: char = '\u{2028}';

fn phase_feed_line(node: &charlotte::ResearchNode, preview: &str) -> Vec<String> {
    let body = encode_phase_body(preview);
    if body.is_empty() {
        vec![node.phase().to_string()]
    } else {
        vec![format!("{}  {body}", node.phase())]
    }
}

/// Keep Markdown line breaks. Collapse spaces on one line.
fn encode_phase_body(text: &str) -> String {
    let mut out = String::new();
    let mut pending_space = false;
    let mut pending_breaks = 0u8;
    for ch in text.chars() {
        if ch == '\r' || (ch.is_control() && ch != '\n') {
            continue;
        }
        if ch == '\n' {
            pending_space = false;
            if !out.is_empty() {
                pending_breaks = pending_breaks.saturating_add(1).min(2);
            }
            continue;
        }
        if ch.is_whitespace() {
            if !out.is_empty() {
                pending_space = true;
            }
            continue;
        }
        if pending_breaks > 0 {
            for _ in 0..pending_breaks {
                out.push(PHASE_BREAK);
            }
            pending_breaks = 0;
            pending_space = false;
        } else if pending_space {
            out.push(' ');
            pending_space = false;
        }
        out.push(ch);
    }
    out
}

fn one_line(label: &str, text: &str) -> Vec<String> {
    let text = plain_line(text, FEED_DETAIL_CHARS);
    if text.is_empty() {
        Vec::new()
    } else {
        vec![format!("{label}  {text}")]
    }
}

fn source_line(page: &ResearchPage) -> Option<String> {
    let url = show_url(&page.url);
    let title = plain_line(&page.title, FEED_DETAIL_CHARS);
    let line = if url.is_empty() {
        title
    } else if title.is_empty() {
        url
    } else {
        format!("{url}  {title}")
    };
    if line.is_empty() { None } else { Some(line) }
}

fn show_url(url: &str) -> String {
    let trimmed = url.trim();
    let no_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .unwrap_or(trimmed);
    let no_query = no_scheme.split('?').next().unwrap_or(no_scheme);
    let no_hash = no_query.split('#').next().unwrap_or(no_query);
    plain_line(no_hash.trim_end_matches('/'), FEED_DETAIL_CHARS)
}

fn plain_line(text: &str, max: usize) -> String {
    let mut out = String::new();
    let mut spaced = false;
    for ch in text.chars() {
        if ch.is_control() || matches!(ch, '{' | '}' | '[' | ']') {
            spaced = !out.is_empty();
            continue;
        }
        if ch.is_whitespace() {
            spaced = !out.is_empty();
            continue;
        }
        if spaced {
            out.push(' ');
            spaced = false;
        }
        out.push(ch);
        if out.chars().count() >= max {
            break;
        }
    }
    out
}

fn finish_report(report: &str, full: bool) -> Value {
    if full || report.chars().count() <= REPORT_CAP {
        return json!({ "report": report });
    }
    let clipped: String = report.chars().take(REPORT_CAP).collect();
    json!({ "report": clipped, "truncated": true })
}

#[cfg(test)]
mod tests;
