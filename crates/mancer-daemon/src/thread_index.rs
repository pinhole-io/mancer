//! Saved agent threads. The roster is memory. This file survives a restart.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use mancer_protocol::TranscriptLine;
use serde_json::{Value, json};

use crate::titles::state_dir;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StoredThread {
    pub(crate) agent: String,
    pub(crate) id: String,
    pub(crate) preview: String,
    pub(crate) updated_at: String,
    pub(crate) folder: String,
    pub(crate) review_id: String,
    pub(crate) lines: Vec<TranscriptLine>,
}

pub(crate) struct ThreadIndex {
    path: Option<PathBuf>,
    rows: Mutex<BTreeMap<(String, String), StoredThread>>,
}

impl ThreadIndex {
    /// Load `threads.json` from the config directory. A missing file is empty.
    pub(crate) fn open(config_dir: Option<&Path>) -> Self {
        let path = Some(state_dir(config_dir).join("threads.json"));
        let rows = path
            .as_ref()
            .map(|path| read_threads(path))
            .unwrap_or_default();
        Self {
            path,
            rows: Mutex::new(rows),
        }
    }

    pub(crate) fn get(&self, agent: &str, id: &str) -> Option<StoredThread> {
        let rows = self
            .rows
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        rows.get(&(agent.to_string(), id.to_string())).cloned()
    }

    pub(crate) fn list(&self) -> Vec<StoredThread> {
        let rows = self
            .rows
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        rows.values().cloned().collect()
    }

    pub(crate) fn upsert(&self, row: StoredThread) {
        if row.agent.is_empty() || row.id.is_empty() {
            return;
        }
        let mut rows = self
            .rows
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        rows.insert((row.agent.clone(), row.id.clone()), row);
        self.write(&rows);
    }

    pub(crate) fn remove(&self, agent: &str, id: &str) {
        let mut rows = self
            .rows
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if rows.remove(&(agent.to_string(), id.to_string())).is_none() {
            return;
        }
        self.write(&rows);
    }

    fn write(&self, rows: &BTreeMap<(String, String), StoredThread>) {
        let Some(path) = &self.path else {
            return;
        };
        let items: Vec<Value> = rows
            .values()
            .map(|row| {
                json!({
                    "agent": row.agent,
                    "id": row.id,
                    "preview": row.preview,
                    "updated_at": row.updated_at,
                    "folder": row.folder,
                    "review_id": row.review_id,
                    "lines": row.lines,
                })
            })
            .collect();
        let Ok(serialized) = serde_json::to_string_pretty(&items) else {
            return;
        };
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            let _ = fs::create_dir_all(parent);
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }
        let tmp = path.with_extension("json.tmp");
        if fs::write(&tmp, serialized).is_ok() {
            let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
            let _ = fs::rename(&tmp, path);
        }
    }
}

fn read_threads(path: &Path) -> BTreeMap<(String, String), StoredThread> {
    let Ok(raw) = fs::read_to_string(path) else {
        return BTreeMap::new();
    };
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(&raw) else {
        return BTreeMap::new();
    };
    let mut rows = BTreeMap::new();
    for item in items {
        let Some(agent) = item.get("agent").and_then(Value::as_str) else {
            continue;
        };
        let Some(id) = item.get("id").and_then(Value::as_str) else {
            continue;
        };
        if agent.is_empty() || id.is_empty() {
            continue;
        }
        let preview = item
            .get("preview")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let updated_at = item
            .get("updated_at")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let folder = item
            .get("folder")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let review_id = item
            .get("review_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let lines = item
            .get("lines")
            .cloned()
            .and_then(|value| serde_json::from_value::<Vec<TranscriptLine>>(value).ok())
            .unwrap_or_default();
        rows.insert(
            (agent.to_string(), id.to_string()),
            StoredThread {
                agent: agent.to_string(),
                id: id.to_string(),
                preview,
                updated_at,
                folder,
                review_id,
                lines,
            },
        );
    }
    rows
}

#[cfg(test)]
mod tests {
    use mancer_protocol::LineRole;

    use super::*;

    #[test]
    fn thread_index_keeps_lines_across_reopen() {
        let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("temp dir: {error:?}"));
        let index = ThreadIndex::open(Some(dir.path()));
        index.upsert(StoredThread {
            agent: "harn".to_string(),
            id: "t1".to_string(),
            preview: "hi".to_string(),
            updated_at: "2026-12-02T18:00:00Z".to_string(),
            folder: "/work".to_string(),
            review_id: String::new(),
            lines: vec![TranscriptLine {
                role: LineRole::User,
                text: "hi".to_string(),
            }],
        });
        let again = ThreadIndex::open(Some(dir.path()));
        let row = again
            .get("harn", "t1")
            .unwrap_or_else(|| panic!("saved thread"));
        assert_eq!(row.preview, "hi");
        assert_eq!(row.lines.len(), 1);
        assert_eq!(row.lines[0].text, "hi");
        again.remove("harn", "t1");
        assert!(again.get("harn", "t1").is_none());
        let third = ThreadIndex::open(Some(dir.path()));
        assert!(third.list().is_empty());
    }
}
