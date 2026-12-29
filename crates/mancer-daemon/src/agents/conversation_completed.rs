use super::thread_store::stored_from;
use super::*;

impl Roster {
    /// Saved conversation for one agent thread.
    ///
    /// Live lines win when the thread is open. An empty live transcript falls
    /// back to the saved lines. The newest lines stay inside the read budget.
    pub(crate) fn conversation(
        &self,
        agent: Option<&str>,
        thread_id: &str,
    ) -> Result<Value, String> {
        if thread_id.is_empty() || thread_id.contains('\0') {
            return Err("invalid `thread_id`".to_string());
        }
        let saved = self.index.list();
        let mut rows = Vec::new();
        for entry in &self.entries {
            if agent.is_some_and(|name| name != entry.spec.name) {
                continue;
            }
            let Some(live) = entry.threads.iter().find(|live| live.id == thread_id) else {
                continue;
            };
            let stored = saved
                .iter()
                .find(|row| row.agent == entry.spec.name && row.id == thread_id);
            rows.push(StoredThread {
                agent: entry.spec.name.clone(),
                id: live.id.clone(),
                preview: if live.preview.is_empty() {
                    stored.map(|row| row.preview.clone()).unwrap_or_default()
                } else {
                    live.preview.clone()
                },
                updated_at: if live.updated_at.is_empty() {
                    stored.map(|row| row.updated_at.clone()).unwrap_or_default()
                } else {
                    live.updated_at.clone()
                },
                folder: if live.folder.is_empty() {
                    stored.map(|row| row.folder.clone()).unwrap_or_default()
                } else {
                    live.folder.clone()
                },
                review_id: if live.review_id.is_empty() {
                    stored.map(|row| row.review_id.clone()).unwrap_or_default()
                } else {
                    live.review_id.clone()
                },
                lines: if live.lines.is_empty() {
                    stored.map(|row| row.lines.clone()).unwrap_or_default()
                } else {
                    live.lines.clone()
                },
            });
        }
        for row in saved {
            if row.id != thread_id || agent.is_some_and(|name| name != row.agent) {
                continue;
            }
            if rows.iter().any(|found| found.agent == row.agent) {
                continue;
            }
            rows.push(row);
        }
        let row = match rows.len() {
            0 => return Err("unknown thread".to_string()),
            1 => rows.remove(0),
            _ => {
                let mut names: Vec<&str> = rows.iter().map(|row| row.agent.as_str()).collect();
                names.sort_unstable();
                return Err(format!(
                    "thread id is used by more than one agent: {}",
                    names.join(", ")
                ));
            }
        };
        Ok(conversation_json(row))
    }

    /// Threads saved on disk that are not running in this process.
    pub(crate) fn saved_rows(&self) -> Vec<ListedThread> {
        self.index
            .list()
            .into_iter()
            .map(|row| ListedThread {
                name: row.agent,
                id: row.id,
                preview: row.preview,
                updated_at: row.updated_at,
                folder: row.folder,
            })
            .collect()
    }

    pub(crate) fn pick(&self, requested: Option<&str>) -> Result<String, String> {
        if self.applying {
            return Err("agents are updating".to_string());
        }
        if let Some(name) = requested.filter(|name| !name.is_empty()) {
            let entry = self
                .entries
                .iter()
                .find(|entry| entry.spec.name == name)
                .ok_or_else(|| format!("unknown agent {name}"))?;
            if !entry.error.is_empty() {
                return Err(entry.error.clone());
            }
            return Ok(name.to_string());
        }
        self.entries
            .iter()
            .find(|entry| entry.error.is_empty())
            .map(|entry| entry.spec.name.clone())
            .ok_or_else(|| "no agent is running".to_string())
    }
}

/// Stores one finished ACP turn on the live thread.
///
/// The next resume reads these lines. Harn threads load their own transcript.
pub(crate) fn note_completed_turn(
    roster: &Mutex<Roster>,
    name: &str,
    id: &str,
    user: &str,
    assistant: &str,
) {
    let mut roster = lock(roster);
    let snap = {
        let Some(entry) = roster
            .entries
            .iter_mut()
            .find(|entry| entry.spec.name == name)
        else {
            return;
        };
        let Some(live) = entry.threads.iter_mut().find(|live| live.id == id) else {
            return;
        };
        push_completed_turn(
            &mut live.lines,
            &mut live.preview,
            &mut live.updated_at,
            user,
            assistant,
        );
        stored_from(name, live)
    };
    roster.index.upsert(snap);
}

pub(super) fn push_completed_turn(
    lines: &mut Vec<TranscriptLine>,
    preview: &mut String,
    updated_at: &mut String,
    user: &str,
    assistant: &str,
) {
    let user = clip_chars(user.trim(), MAX_STORED_LINE_CHARS);
    let assistant = clip_chars(assistant.trim(), MAX_STORED_LINE_CHARS);
    if !user.is_empty() {
        lines.push(TranscriptLine {
            role: LineRole::User,
            text: user.clone(),
        });
    }
    if !assistant.is_empty() {
        lines.push(TranscriptLine {
            role: LineRole::Assistant,
            text: assistant,
        });
    }
    trim_stored_lines(lines);
    if preview.is_empty() && !user.is_empty() {
        *preview = clip_chars(&user, 200);
    }
    *updated_at = utc_stamp();
}

pub(super) fn trim_stored_lines(lines: &mut Vec<TranscriptLine>) {
    while lines.len() > MAX_STORED_LINES {
        lines.remove(0);
    }
    let mut bytes: usize = lines.iter().map(|line| line.text.len()).sum();
    while bytes > MAX_STORED_BYTES && lines.len() > 1 {
        let removed = lines.remove(0);
        bytes = bytes.saturating_sub(removed.text.len());
    }
}

pub(super) fn clip_chars(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

pub(super) fn conversation_json(row: StoredThread) -> Value {
    let (lines, omitted) = bounded_lines(&row.lines);
    let mut value = json!({
        "agent": row.agent,
        "thread_id": row.id,
        "title": row.preview,
        "updated_at": row.updated_at,
        "omitted": omitted,
        "lines": lines,
    });
    if !row.folder.is_empty() {
        value["folder"] = json!(row.folder);
    }
    value
}

pub(super) fn bounded_lines(lines: &[TranscriptLine]) -> (Vec<Value>, usize) {
    let mut chosen: Vec<(LineRole, String)> = Vec::new();
    let mut used = 0usize;
    for line in lines.iter().rev() {
        let text = clip_chars(&line.text, MAX_STORED_LINE_CHARS);
        let len = text.chars().count();
        if used > 0 && used.saturating_add(len) > READ_CHAR_BUDGET {
            break;
        }
        let text = if used == 0 && len > READ_CHAR_BUDGET {
            clip_chars(&text, READ_CHAR_BUDGET)
        } else {
            text
        };
        used = used.saturating_add(text.chars().count());
        chosen.push((line.role, text));
        if used >= READ_CHAR_BUDGET {
            break;
        }
    }
    let omitted = lines.len().saturating_sub(chosen.len());
    chosen.reverse();
    let values = chosen
        .into_iter()
        .map(|(role, text)| json!({"role": role_name(role), "text": text}))
        .collect();
    (values, omitted)
}

pub(super) fn role_name(role: LineRole) -> &'static str {
    match role {
        LineRole::User => "user",
        LineRole::Assistant => "assistant",
        LineRole::Thinking => "thinking",
        LineRole::Tool => "tool",
    }
}

pub(crate) fn remember_saved(roster: &Mutex<Roster>, row: StoredThread) {
    lock(roster).index.upsert(row);
}
