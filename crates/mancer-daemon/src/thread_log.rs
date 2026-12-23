//! Append-only log for one agent thread.
//!
//! The file is `logs/<agent>/<thread_id>.jsonl` next to `threads.json`.
//! A full file refuses the next append. Old lines stay.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use mancer_protocol::{
    FileChange, LineRole, LogKind, LogRecord, MAX_LOG_TEXT, TranscriptLine, valid_agent_name,
    valid_thread_id,
};

use crate::titles::state_dir;

const MAX_LOG_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Clone)]
pub(crate) struct ThreadLog {
    inner: Arc<Inner>,
}

struct Inner {
    root: PathBuf,
    gate: Mutex<()>,
}

pub(crate) struct LogDraft {
    pub actor: String,
    pub kind: LogKind,
    pub text: String,
    pub tool_id: String,
    pub paths: Vec<String>,
    pub commit: String,
    pub parent: u64,
    pub changes: Vec<FileChange>,
}

pub(crate) struct LogView {
    pub records: Vec<LogRecord>,
    pub head: u64,
    pub lines: Vec<TranscriptLine>,
}

impl ThreadLog {
    pub(crate) fn open(config_dir: Option<&Path>) -> Self {
        Self {
            inner: Arc::new(Inner {
                root: state_dir(config_dir),
                gate: Mutex::new(()),
            }),
        }
    }

    /// Copy saved transcript lines once, when the log file is missing.
    pub(crate) fn seed(
        &self,
        agent: &str,
        id: &str,
        lines: &[TranscriptLine],
    ) -> Result<(), String> {
        let _gate = self.lock();
        let path = log_path(&self.inner.root, agent, id)?;
        if path.exists() || lines.is_empty() {
            return Ok(());
        }
        let mut seq = 0_u64;
        let mut records = Vec::new();
        for line in lines {
            let kind = match line.role {
                LineRole::User => LogKind::User,
                LineRole::Assistant => LogKind::Assistant,
                LineRole::Thinking => LogKind::Thinking,
                LineRole::Tool => LogKind::Tool,
            };
            let actor = if kind == LogKind::User {
                "user".to_string()
            } else {
                agent.to_string()
            };
            seq += 1;
            records.push(record_from(
                seq,
                &LogDraft {
                    actor,
                    kind,
                    text: line.text.clone(),
                    tool_id: String::new(),
                    paths: Vec::new(),
                    commit: String::new(),
                    parent: 0,
                    changes: Vec::new(),
                },
            ));
        }
        write_records(&path, &records)
    }

    pub(crate) fn append(
        &self,
        agent: &str,
        id: &str,
        draft: LogDraft,
    ) -> Result<LogRecord, String> {
        let _gate = self.lock();
        let path = log_path(&self.inner.root, agent, id)?;
        let existing = read_records(&path)?;
        let seq = existing
            .last()
            .map(|row| row.seq)
            .unwrap_or(0)
            .saturating_add(1);
        let row = record_from(seq, &draft);
        let line = serde_json::to_string(&row).map_err(|error| error.to_string())?;
        let extra = (line.len() + 1) as u64;
        let len = file_len(&path);
        if len.saturating_add(extra) > MAX_LOG_BYTES {
            return Err("the thread log is full".to_string());
        }
        append_line(&path, &line)?;
        Ok(row)
    }

    pub(crate) fn tail(&self, agent: &str, id: &str, limit: usize) -> Result<LogView, String> {
        let _gate = self.lock();
        let path = log_path(&self.inner.root, agent, id)?;
        let records = read_records(&path)?;
        let head = records.last().map(|row| row.seq).unwrap_or(0);
        let start = records.len().saturating_sub(limit);
        let page = records[start..].to_vec();
        let lines = project_lines(&page);
        Ok(LogView {
            records: page,
            head,
            lines,
        })
    }

    pub(crate) fn page(
        &self,
        agent: &str,
        id: &str,
        after: u64,
        limit: usize,
    ) -> Result<LogView, String> {
        let _gate = self.lock();
        let path = log_path(&self.inner.root, agent, id)?;
        let records = read_records(&path)?;
        let head = records.last().map(|row| row.seq).unwrap_or(0);
        let page: Vec<LogRecord> = records
            .into_iter()
            .filter(|row| row.seq > after)
            .take(limit)
            .collect();
        let lines = project_lines(&page);
        Ok(LogView {
            records: page,
            head,
            lines,
        })
    }

    pub(crate) fn commit_at(
        &self,
        agent: &str,
        id: &str,
        seq: u64,
    ) -> Result<Option<String>, String> {
        let _gate = self.lock();
        let path = log_path(&self.inner.root, agent, id)?;
        let records = read_records(&path)?;
        Ok(records
            .into_iter()
            .filter(|row| row.seq <= seq && !row.commit.is_empty())
            .max_by_key(|row| row.seq)
            .map(|row| row.commit))
    }

    /// Drop records after `seq`. The record at `seq` stays.
    pub(crate) fn truncate_after(&self, agent: &str, id: &str, seq: u64) -> Result<(), String> {
        let _gate = self.lock();
        let path = log_path(&self.inner.root, agent, id)?;
        let records = read_records(&path)?;
        let kept: Vec<LogRecord> = records.into_iter().filter(|row| row.seq <= seq).collect();
        write_records(&path, &kept)
    }

    pub(crate) fn archive(&self, agent: &str, id: &str) -> Result<(), String> {
        let _gate = self.lock();
        let path = log_path(&self.inner.root, agent, id)?;
        if !path.exists() {
            return Ok(());
        }
        let dest = archive_path(&self.inner.root, agent, id)?;
        if let Some(parent) = dest.parent() {
            prepare_dir(parent)?;
        }
        fs::rename(&path, &dest).map_err(|_| "the thread log cannot be archived".to_string())?;
        let _ = fs::set_permissions(&dest, fs::Permissions::from_mode(0o600));
        Ok(())
    }

    pub(crate) fn restore_archive(&self, agent: &str, id: &str) -> Result<(), String> {
        let _gate = self.lock();
        let dest = log_path(&self.inner.root, agent, id)?;
        let path = archive_path(&self.inner.root, agent, id)?;
        if !path.exists() {
            return Ok(());
        }
        if let Some(parent) = dest.parent() {
            prepare_dir(parent)?;
        }
        fs::rename(&path, &dest).map_err(|_| "the thread log cannot be restored".to_string())?;
        let _ = fs::set_permissions(&dest, fs::Permissions::from_mode(0o600));
        Ok(())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ()> {
        self.inner
            .gate
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }
}

fn record_from(seq: u64, draft: &LogDraft) -> LogRecord {
    LogRecord {
        seq,
        actor: clip(&draft.actor),
        kind: draft.kind,
        text: clip(&draft.text),
        tool_id: clip(&draft.tool_id),
        paths: draft.paths.iter().map(|path| clip(path)).take(64).collect(),
        commit: clip(&draft.commit),
        parent: draft.parent,
        changes: clip_changes(&draft.changes),
    }
}

const MAX_FILE_CHANGES: usize = 32;

fn clip_changes(changes: &[FileChange]) -> Vec<FileChange> {
    changes
        .iter()
        .take(MAX_FILE_CHANGES)
        .filter(|change| !change.path.is_empty())
        .map(|change| FileChange {
            path: clip(&change.path),
            diff: clip(&change.diff),
        })
        .collect()
}

fn clip(text: &str) -> String {
    text.chars().take(MAX_LOG_TEXT).collect()
}

fn project_lines(records: &[LogRecord]) -> Vec<TranscriptLine> {
    records
        .iter()
        .filter_map(|record| {
            let role = match record.kind {
                LogKind::User => LineRole::User,
                LogKind::Assistant => LineRole::Assistant,
                LogKind::Thinking => LineRole::Thinking,
                LogKind::Tool => LineRole::Tool,
                LogKind::Files | LogKind::Comment | LogKind::Checkpoint => return None,
            };
            let text = if record.text.is_empty() {
                record.tool_id.clone()
            } else if record.kind == LogKind::User {
                mancer_protocol::visible_user_text(&record.text)
            } else {
                record.text.clone()
            };
            if text.is_empty() {
                return None;
            }
            Some(TranscriptLine { role, text })
        })
        .collect()
}

fn safe_thread(id: &str) -> bool {
    valid_thread_id(id) && !id.contains(['/', '\\']) && !id.contains("..") && id != "."
}

fn log_path(root: &Path, agent: &str, id: &str) -> Result<PathBuf, String> {
    keyed(root, "logs", agent, id)
}

fn archive_path(root: &Path, agent: &str, id: &str) -> Result<PathBuf, String> {
    keyed(root, "archive", agent, id)
}

fn keyed(root: &Path, kind: &str, agent: &str, id: &str) -> Result<PathBuf, String> {
    if !valid_agent_name(agent) || !safe_thread(id) {
        return Err("invalid thread".to_string());
    }
    Ok(root.join(kind).join(agent).join(format!("{id}.jsonl")))
}

fn file_len(path: &Path) -> u64 {
    fs::metadata(path).map(|meta| meta.len()).unwrap_or(0)
}

fn read_records(path: &Path) -> Result<Vec<LogRecord>, String> {
    let Ok(raw) = fs::read_to_string(path) else {
        return Ok(Vec::new());
    };
    let mut records = Vec::new();
    for line in raw.lines() {
        if line.is_empty() {
            continue;
        }
        let Ok(row) = serde_json::from_str::<LogRecord>(line) else {
            continue;
        };
        records.push(row);
    }
    Ok(records)
}

fn write_records(path: &Path, records: &[LogRecord]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        prepare_dir(parent)?;
    }
    let mut body = String::new();
    for record in records {
        let line = serde_json::to_string(record).map_err(|error| error.to_string())?;
        body.push_str(&line);
        body.push('\n');
    }
    let tmp = path.with_extension("jsonl.tmp");
    fs::write(&tmp, body).map_err(|_| "the thread log cannot be saved".to_string())?;
    let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    fs::rename(&tmp, path).map_err(|_| "the thread log cannot be saved".to_string())?;
    Ok(())
}

fn append_line(path: &Path, line: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        prepare_dir(parent)?;
    }
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|_| "the thread log cannot be saved".to_string())?;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    writeln!(file, "{line}").map_err(|_| "the thread log cannot be saved".to_string())?;
    file.sync_all()
        .map_err(|_| "the thread log cannot be saved".to_string())?;
    Ok(())
}

fn prepare_dir(path: &Path) -> Result<(), String> {
    fs::create_dir_all(path)
        .map_err(|_| "the thread log directory cannot be created".to_string())?;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(kind: LogKind, text: &str) -> LogDraft {
        LogDraft {
            actor: "harn".to_string(),
            kind,
            text: text.to_string(),
            tool_id: String::new(),
            paths: Vec::new(),
            commit: String::new(),
            parent: 0,
            changes: Vec::new(),
        }
    }

    #[test]
    fn a_user_record_projects_without_the_memory_block() {
        let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("temp dir: {error:?}"));
        let log = ThreadLog::open(Some(dir.path()));
        let stored = format!(
            "{}\n## Porque reference\n\nNick\n{}\n\nhi",
            mancer_protocol::MEMORY_OPEN,
            mancer_protocol::MEMORY_CLOSE,
        );
        log.append("harn", "t1", sample(LogKind::User, &stored))
            .unwrap_or_else(|error| panic!("append: {error:?}"));
        let view = log
            .tail("harn", "t1", 10)
            .unwrap_or_else(|error| panic!("tail: {error:?}"));
        assert_eq!(view.lines[0].text, "hi");
        assert_eq!(view.records[0].text, stored);
    }

    #[test]
    fn append_then_tail_keeps_order() {
        let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("temp dir: {error:?}"));
        let log = ThreadLog::open(Some(dir.path()));
        log.append("harn", "t1", sample(LogKind::User, "hi"))
            .unwrap_or_else(|error| panic!("append: {error:?}"));
        log.append("harn", "t1", sample(LogKind::Assistant, "yo"))
            .unwrap_or_else(|error| panic!("append: {error:?}"));
        let view = log
            .tail("harn", "t1", 10)
            .unwrap_or_else(|error| panic!("tail: {error:?}"));
        assert_eq!(view.head, 2);
        assert_eq!(view.records.len(), 2);
        assert_eq!(view.lines.len(), 2);
        assert_eq!(view.lines[0].text, "hi");
        assert_eq!(view.lines[1].role, LineRole::Assistant);
    }

    #[test]
    fn seed_runs_once() {
        let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("temp dir: {error:?}"));
        let log = ThreadLog::open(Some(dir.path()));
        let lines = vec![TranscriptLine {
            role: LineRole::User,
            text: "old".to_string(),
        }];
        log.seed("harn", "t1", &lines)
            .unwrap_or_else(|error| panic!("seed: {error:?}"));
        log.seed("harn", "t1", &lines)
            .unwrap_or_else(|error| panic!("seed again: {error:?}"));
        let view = log
            .tail("harn", "t1", 10)
            .unwrap_or_else(|error| panic!("tail: {error:?}"));
        assert_eq!(view.records.len(), 1);
        assert_eq!(view.records[0].actor, "user");
    }

    #[test]
    fn a_torn_line_is_skipped() {
        let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("temp dir: {error:?}"));
        let log = ThreadLog::open(Some(dir.path()));
        log.append("harn", "t1", sample(LogKind::User, "ok"))
            .unwrap_or_else(|error| panic!("append: {error:?}"));
        let path = dir.path().join("logs").join("harn").join("t1.jsonl");
        let mut file = OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap_or_else(|error| panic!("open: {error:?}"));
        writeln!(file, "{{not json").unwrap_or_else(|error| panic!("tear: {error:?}"));
        let view = log
            .tail("harn", "t1", 10)
            .unwrap_or_else(|error| panic!("tail: {error:?}"));
        assert_eq!(view.records.len(), 1);
    }

    #[test]
    fn truncate_drops_later_records() {
        let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("temp dir: {error:?}"));
        let log = ThreadLog::open(Some(dir.path()));
        log.append("harn", "t1", sample(LogKind::User, "one"))
            .unwrap_or_else(|error| panic!("one: {error:?}"));
        log.append("harn", "t1", sample(LogKind::User, "two"))
            .unwrap_or_else(|error| panic!("two: {error:?}"));
        log.truncate_after("harn", "t1", 1)
            .unwrap_or_else(|error| panic!("truncate: {error:?}"));
        let view = log
            .tail("harn", "t1", 10)
            .unwrap_or_else(|error| panic!("tail: {error:?}"));
        assert_eq!(view.head, 1);
        assert_eq!(view.records[0].text, "one");
    }

    #[test]
    fn archive_moves_the_file_and_restore_puts_it_back() {
        let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("temp dir: {error:?}"));
        let log = ThreadLog::open(Some(dir.path()));
        log.append("harn", "t1", sample(LogKind::User, "keep"))
            .unwrap_or_else(|error| panic!("append: {error:?}"));
        log.archive("harn", "t1")
            .unwrap_or_else(|error| panic!("archive: {error:?}"));
        assert!(
            log.tail("harn", "t1", 10)
                .unwrap_or_else(|error| panic!("empty: {error:?}"))
                .records
                .is_empty()
        );
        assert!(
            dir.path()
                .join("archive")
                .join("harn")
                .join("t1.jsonl")
                .is_file()
        );
        log.restore_archive("harn", "t1")
            .unwrap_or_else(|error| panic!("restore: {error:?}"));
        assert_eq!(
            log.tail("harn", "t1", 10)
                .unwrap_or_else(|error| panic!("back: {error:?}"))
                .head,
            1
        );
    }

    #[test]
    fn a_full_log_refuses_the_next_append() {
        let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("temp dir: {error:?}"));
        let log = ThreadLog::open(Some(dir.path()));
        let path = {
            log.append("harn", "t1", sample(LogKind::User, "x"))
                .unwrap_or_else(|error| panic!("first: {error:?}"));
            dir.path().join("logs").join("harn").join("t1.jsonl")
        };
        let fat = vec![b'a'; (MAX_LOG_BYTES as usize) - 8];
        fs::write(&path, fat).unwrap_or_else(|error| panic!("fill: {error:?}"));
        let error = log
            .append("harn", "t1", sample(LogKind::User, "more"))
            .map_or_else(|error| error, |_| panic!("full"));
        assert_eq!(error, "the thread log is full");
    }

    #[test]
    fn a_thread_id_with_a_slash_is_refused() {
        let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("temp dir: {error:?}"));
        let log = ThreadLog::open(Some(dir.path()));
        let error = log
            .append("harn", "../x", sample(LogKind::User, "no"))
            .map_or_else(|error| error, |_| panic!("path"));
        assert_eq!(error, "invalid thread");
    }
}
