//! Per-turn memory recall and ingestion store.
//!
//! Callers pass a distinct `turn_key` (for example `"agent:harn:t-1"`,
//! `"bot:qa-1:t-2"`, or `"chief:main"`) as `session` so concurrent turns never
//! collide on primed context or ingested transcripts.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

/// Per-turn memory store keyed by `session` (`turn_key`).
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

    /// Return a snapshot of ingested lines for `session` (`turn_key`).
    pub fn lines(&self, session: &str) -> Vec<String> {
        lock(&self.sessions)
            .get(session)
            .cloned()
            .unwrap_or_default()
    }

    /// The next `recall` for `session` (`turn_key`) returns `context` once.
    ///
    /// Porque chooses this text per turn. Concurrent turns with distinct keys
    /// stay isolated, and a later recall on the same key stays empty.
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
        lock(&self.primed).remove(session).unwrap_or_default()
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

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    #[test]
    fn recall_without_a_prime_is_empty() {
        let store = InMemoryStore::default();
        store.ingest("s", "the invoice export is broken\nunrelated note");
        assert_eq!(store.writes(), 1);
        assert_eq!(store.recall("s", "zz"), "");
    }

    #[test]
    fn prime_is_returned_once() {
        let store = InMemoryStore::default();
        store.ingest("s", "the invoice export is broken");
        store.prime("s", "### Retrieved memory and goals\nNick");
        assert_eq!(
            store.recall("s", "whats my name"),
            "### Retrieved memory and goals\nNick"
        );
        assert_eq!(store.recall("s", "again"), "");
    }

    #[test]
    fn concurrent_turn_keys_stay_isolated() {
        let store = Arc::new(InMemoryStore::default());
        store.prime("agent:harn:t-a", "Context for Turn A");
        store.prime("bot:qa-1:t-b", "Context for Turn B");

        let store_a = Arc::clone(&store);
        let turn_a = std::thread::spawn(move || {
            let recalled = store_a.recall("agent:harn:t-a", "prompt a");
            store_a.ingest("agent:harn:t-a", "reply from turn a");
            recalled
        });

        let store_b = Arc::clone(&store);
        let turn_b = std::thread::spawn(move || {
            let recalled = store_b.recall("bot:qa-1:t-b", "prompt b");
            store_b.ingest("bot:qa-1:t-b", "reply from turn b");
            recalled
        });

        let recalled_a = turn_a.join().unwrap_or_default();
        let recalled_b = turn_b.join().unwrap_or_default();
        assert_eq!(recalled_a, "Context for Turn A");
        assert_eq!(recalled_b, "Context for Turn B");
        assert_eq!(store.recall("agent:harn:t-a", "second"), "");
        assert_eq!(store.recall("bot:qa-1:t-b", "second"), "");
        assert_eq!(
            store.lines("agent:harn:t-a"),
            vec!["reply from turn a".to_string()]
        );
        assert_eq!(
            store.lines("bot:qa-1:t-b"),
            vec!["reply from turn b".to_string()]
        );
    }
}
