//! Autonomous microVM bot roster host backed by `coven::BotStore` and `coven::BotRoster`.

mod bridge;

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use coven::{
    BotRoster, BotRosterConfig, BotStore, BotTurnRequest, DEFAULT_THREAD_ID, VmLeaseManager,
};
use mancer_lua::Runtime;
use mancer_protocol::{
    BotConfig, BotId, BotList, BotSummary, DeletedThread, LiveViewOpened, ModelList, OpenedThread,
    ServerNotice, ThreadRow, TurnSource,
};
use serde_json::{Value, json};
use superglue::http::{ClientConfig, HttpClient};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::Settings;
use crate::agents::utc_stamp;
use crate::models::{
    context_usage, default_model_and_thinking, gateway_or_openai_base_url, provider_credentials,
    resolve_model_list_best_effort, resolve_model_list_strict, with_last_call_cache,
};
use crate::server::Hub;
use crate::titles::state_dir;

use bridge::{
    BotApprovalBridge, BotCallbacksBridge, from_coven_summary, lua_bot_spec, map_entries_to_lines,
    spawn_event_forwarder, to_coven_id, to_coven_spec,
};

mod bot;
mod model;
mod prompt;
mod thread;

#[derive(Clone, Debug)]
struct StoredBotThread {
    bot_id: String,
    thread_id: String,
    title: String,
    updated_at: String,
    folder: Option<String>,
    used_tokens: u64,
    prompt_tokens: Option<u64>,
    cached_tokens: Option<u64>,
}

pub(crate) struct BotHost {
    store: BotStore,
    roster: Mutex<Option<Arc<BotRoster>>>,
    http: HttpClient,
    threads_path: PathBuf,
    threads: StdMutex<BTreeMap<(String, String), StoredBotThread>>,
    active_threads: Arc<StdMutex<HashMap<String, (BotId, String)>>>,
    settings: Settings,
    lua: Arc<Runtime>,
    hub: Arc<Hub>,
    porque: Option<Arc<porque::AppState>>,
    cancel: CancellationToken,
    wakes: AtomicBool,
    wake_prompts: StdMutex<HashMap<String, String>>,
    lua_fingerprint: StdMutex<String>,
}

fn load_threads(path: &Path) -> BTreeMap<(String, String), StoredBotThread> {
    let Ok(raw) = fs::read_to_string(path) else {
        return BTreeMap::new();
    };
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(&raw) else {
        return BTreeMap::new();
    };
    let mut map = BTreeMap::new();
    for item in items {
        let Some(bot_id) = item.get("bot_id").and_then(Value::as_str) else {
            continue;
        };
        let Some(thread_id) = item.get("thread_id").and_then(Value::as_str) else {
            continue;
        };
        let title = item
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or(bot_id)
            .to_string();
        let updated_at = item
            .get("updated_at")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let folder = item
            .get("folder")
            .and_then(Value::as_str)
            .filter(|f| !f.is_empty())
            .map(str::to_string);
        let used_tokens = item.get("used_tokens").and_then(Value::as_u64).unwrap_or(0);
        let prompt_tokens = item.get("prompt_tokens").and_then(Value::as_u64);
        let cached_tokens = item.get("cached_tokens").and_then(Value::as_u64);
        map.insert(
            (bot_id.to_string(), thread_id.to_string()),
            StoredBotThread {
                bot_id: bot_id.to_string(),
                thread_id: thread_id.to_string(),
                title,
                updated_at,
                folder,
                used_tokens,
                prompt_tokens,
                cached_tokens,
            },
        );
    }
    map
}

fn save_threads(path: &Path, map: &BTreeMap<(String, String), StoredBotThread>) {
    let items: Vec<Value> = map
        .values()
        .map(|item| {
            json!({
                "bot_id": item.bot_id,
                "thread_id": item.thread_id,
                "title": item.title,
                "updated_at": item.updated_at,
                "folder": item.folder,
                "used_tokens": item.used_tokens,
                "prompt_tokens": item.prompt_tokens,
                "cached_tokens": item.cached_tokens,
            })
        })
        .collect();
    let Ok(serialized) = serde_json::to_string_pretty(&items) else {
        return;
    };
    let tmp = path.with_extension("json.tmp");
    if fs::write(&tmp, serialized).is_ok() {
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
        let _ = fs::rename(&tmp, path);
    }
}

fn resolve_bot_thread_id(thread_id: Option<&str>) -> String {
    match thread_id.filter(|id| !id.is_empty()) {
        Some(id) if id.starts_with("job-") => id.to_string(),
        _ => DEFAULT_THREAD_ID.to_string(),
    }
}

#[cfg(test)]
mod tests;
