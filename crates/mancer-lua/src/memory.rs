use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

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

    /// The next `recall` for `session` returns `context` once.
    ///
    /// Porque chooses this text. A later recall stays empty.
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
}
