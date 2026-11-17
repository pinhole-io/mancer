use std::collections::{HashMap, HashSet};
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
    writes: AtomicU64,
}

impl Default for InMemoryStore {
    fn default() -> Self {
        Self {
            sessions: Mutex::new(HashMap::new()),
            writes: AtomicU64::new(0),
        }
    }
}

impl InMemoryStore {
    pub fn writes(&self) -> u64 {
        self.writes.load(Ordering::Relaxed)
    }
}

impl MemoryStore for InMemoryStore {
    fn recall(&self, session: &str, prompt: &str) -> String {
        let wanted = words(prompt);
        if wanted.is_empty() {
            return String::new();
        }
        let sessions = lock(&self.sessions);
        let Some(lines) = sessions.get(session) else {
            return String::new();
        };
        let mut out = String::new();
        let mut kept = 0;
        for line in lines {
            if kept == MAX_LINES || out.len() >= MAX_BYTES {
                break;
            }
            if words(line).is_disjoint(&wanted) {
                continue;
            }
            if !out.is_empty() {
                out.push('\n');
            }
            let room = MAX_BYTES.saturating_sub(out.len());
            let clipped: String = line.chars().take(room).collect();
            out.push_str(&clipped);
            kept += 1;
        }
        out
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

fn words(text: &str) -> HashSet<String> {
    text.split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| word.len() >= 2)
        .map(|word| word.to_lowercase())
        .collect()
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recall_returns_lines_that_share_a_word() {
        let store = InMemoryStore::default();
        store.ingest("s", "the invoice export is broken\nunrelated note");
        let recalled = store.recall("s", "check the invoice");
        assert_eq!(recalled, "the invoice export is broken");
        assert!(store.recall("s", "zz").is_empty());
    }
}
