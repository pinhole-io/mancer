use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

const MAX_LINES: usize = 8;
const MAX_BYTES: usize = 2048;

pub trait MemoryStore: Send + Sync {
    fn recall(&self, session: &str, prompt: &str) -> String;
    fn ingest(&self, session: &str, transcript: &str);
}

pub struct InMemoryStore {
    sessions: Mutex<HashMap<String, Vec<String>>>,
    primed: Mutex<HashMap<String, String>>,
    writes: AtomicU64,
}

impl Default for InMemoryStore {
    fn default() -> Self {
        Self {
            sessions: Mutex::new(HashMap::new()),
            primed: Mutex::new(HashMap::new()),
            writes: AtomicU64::new(0),
        }
    }
}

impl InMemoryStore {
    pub fn writes(&self) -> u64 {
        self.writes.load(Ordering::Relaxed)
    }

    /// The next `recall` for `session` returns `context`.
    ///
    /// Porque chooses this text. The line list is the fallback.
    pub fn prime(&self, session: &str, context: &str) {
        let trimmed = context.trim();
        if trimmed.is_empty() {
            return;
        }
        lock(&self.primed).insert(session.to_string(), trimmed.to_string());
    }
}

impl MemoryStore for InMemoryStore {
    fn recall(&self, session: &str, prompt: &str) -> String {
        let _ = prompt;
        if let Some(context) = lock(&self.primed).remove(session) {
            return context;
        }
        let sessions = lock(&self.sessions);
        let Some(lines) = sessions.get(session) else {
            return String::new();
        };
        recent(lines)
    }

    fn ingest(&self, session: &str, transcript: &str) {
        let mut sessions = lock(&self.sessions);
        let lines = sessions.entry(session.to_string()).or_default();
        for line in transcript.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            lines.push(trimmed.to_string());
        }
        if lines.len() > 200 {
            let drop_count = lines.len() - 200;
            lines.drain(0..drop_count);
        }
        self.writes.fetch_add(1, Ordering::Relaxed);
    }
}

fn recent(lines: &[String]) -> String {
    let start = lines.len().saturating_sub(MAX_LINES);
    let mut out = String::new();
    for line in &lines[start..] {
        if out.len() >= MAX_BYTES {
            break;
        }
        push_line(&mut out, line);
    }
    out
}

fn push_line(out: &mut String, line: &str) {
    if !out.is_empty() {
        out.push('\n');
    }
    let room = MAX_BYTES.saturating_sub(out.len());
    out.extend(line.chars().take(room));
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recall_returns_the_latest_lines() {
        let store = InMemoryStore::default();
        store.ingest("s", "the invoice export is broken\nunrelated note");
        assert_eq!(
            store.recall("s", "zz"),
            "the invoice export is broken\nunrelated note"
        );
    }

    #[test]
    fn prime_replaces_the_latest_lines() {
        let store = InMemoryStore::default();
        store.ingest("s", "the invoice export is broken");
        store.prime("s", "### Retrieved memory and goals\nNick");
        assert_eq!(
            store.recall("s", "whats my name"),
            "### Retrieved memory and goals\nNick"
        );
        assert_eq!(store.recall("s", "again"), "the invoice export is broken");
    }
}
