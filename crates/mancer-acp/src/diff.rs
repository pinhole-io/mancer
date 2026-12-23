//! Unified diffs from ACP tool-call content.
//!
//! A `Diff` block is the display contract. A structured old/new object is the
//! fallback when the agent put the edit in raw JSON instead.

use agent_client_protocol::v1::schema::ToolCallContent;
use mancer_protocol::FileChange;

const LINE_CAP: usize = 400;
const DIFF_LINES: usize = 200;
const DIFF_CHARS: usize = 8_000;
const OMITTED: &str = "diff omitted";
const UNCHANGED: &str = "no line changes";

/// File edits reported on one tool call.
///
/// Diff blocks win. Raw JSON is used only when the call has no diff block.
pub(crate) fn file_changes(
    content: &[ToolCallContent],
    raw_input: Option<&serde_json::Value>,
    raw_output: Option<&serde_json::Value>,
) -> Vec<FileChange> {
    let saw_diff = content
        .iter()
        .any(|item| matches!(item, ToolCallContent::Diff(_)));
    if saw_diff {
        return content
            .iter()
            .filter_map(|item| {
                let ToolCallContent::Diff(diff) = item else {
                    return None;
                };
                let path = diff.path.display().to_string();
                if path.is_empty() {
                    return None;
                }
                let old = diff.old_text.as_deref().unwrap_or("");
                Some(change_from_texts(&path, old, &diff.new_text))
            })
            .collect();
    }
    structured_change(raw_output)
        .or_else(|| structured_change(raw_input))
        .into_iter()
        .collect()
}

fn structured_change(value: Option<&serde_json::Value>) -> Option<FileChange> {
    let value = value?;
    let object = value.as_object()?;
    let path = ["path", "file_path", "filePath"]
        .iter()
        .find_map(|key| object.get(*key).and_then(serde_json::Value::as_str))
        .filter(|path| !path.is_empty())?;
    let (old, new) = [("oldText", "newText"), ("old_string", "new_string")]
        .iter()
        .find_map(|(old_key, new_key)| {
            let old = object.get(*old_key)?.as_str()?;
            let new = object.get(*new_key)?.as_str()?;
            Some((old, new))
        })?;
    Some(change_from_texts(path, old, new))
}

fn change_from_texts(path: &str, old: &str, new: &str) -> FileChange {
    FileChange {
        path: path.to_string(),
        diff: unified_diff(old, new),
    }
}

fn unified_diff(old: &str, new: &str) -> String {
    let old_lines = lines_of(old);
    let new_lines = lines_of(new);
    let (prefix, suffix) = common_ends(&old_lines, &new_lines);
    let old_mid = &old_lines[prefix..old_lines.len() - suffix];
    let new_mid = &new_lines[prefix..new_lines.len() - suffix];
    if old_mid.is_empty() && new_mid.is_empty() {
        return UNCHANGED.to_string();
    }
    if old_mid.len() > LINE_CAP || new_mid.len() > LINE_CAP {
        return OMITTED.to_string();
    }
    let mut rows = Vec::with_capacity(old_lines.len() + new_mid.len());
    for line in &old_lines[..prefix] {
        rows.push(Row::keep(line));
    }
    rows.extend(edit_script(old_mid, new_mid));
    for line in &new_lines[new_lines.len() - suffix..] {
        rows.push(Row::keep(line));
    }
    let text = format_hunks(&rows);
    if text.lines().count() > DIFF_LINES || text.chars().count() > DIFF_CHARS {
        return OMITTED.to_string();
    }
    text
}

fn lines_of(text: &str) -> Vec<&str> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut lines: Vec<&str> = text.split('\n').collect();
    if text.ends_with('\n') {
        lines.pop();
    }
    lines
}

/// Shared leading lines and shared trailing lines.
fn common_ends(old: &[&str], new: &[&str]) -> (usize, usize) {
    let mut prefix = 0;
    while prefix < old.len() && prefix < new.len() && old[prefix] == new[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < old.len() - prefix
        && suffix < new.len() - prefix
        && old[old.len() - 1 - suffix] == new[new.len() - 1 - suffix]
    {
        suffix += 1;
    }
    (prefix, suffix)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Keep,
    Delete,
    Insert,
}

struct Row {
    kind: Kind,
    text: String,
}

impl Row {
    fn keep(text: &str) -> Self {
        Self {
            kind: Kind::Keep,
            text: text.to_string(),
        }
    }

    fn delete(text: &str) -> Self {
        Self {
            kind: Kind::Delete,
            text: text.to_string(),
        }
    }

    fn insert(text: &str) -> Self {
        Self {
            kind: Kind::Insert,
            text: text.to_string(),
        }
    }
}

/// Shortest line edit from `old` to `new`. Both slices stay under `LINE_CAP`.
fn edit_script(old: &[&str], new: &[&str]) -> Vec<Row> {
    let n = old.len();
    let m = new.len();
    let mut score = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            score[i][j] = if old[i] == new[j] {
                score[i + 1][j + 1] + 1
            } else {
                score[i + 1][j].max(score[i][j + 1])
            };
        }
    }
    let mut rows = Vec::new();
    let mut i = 0;
    let mut j = 0;
    while i < n && j < m {
        if old[i] == new[j] {
            rows.push(Row::keep(old[i]));
            i += 1;
            j += 1;
        } else if score[i + 1][j] >= score[i][j + 1] {
            rows.push(Row::delete(old[i]));
            i += 1;
        } else {
            rows.push(Row::insert(new[j]));
            j += 1;
        }
    }
    while i < n {
        rows.push(Row::delete(old[i]));
        i += 1;
    }
    while j < m {
        rows.push(Row::insert(new[j]));
        j += 1;
    }
    rows
}

fn format_hunks(rows: &[Row]) -> String {
    const CONTEXT: usize = 3;
    let mut out = String::new();
    let mut index = 0;
    while index < rows.len() {
        if rows[index].kind == Kind::Keep {
            index += 1;
            continue;
        }
        let start = index.saturating_sub(CONTEXT);
        let mut end = index + 1;
        loop {
            while end < rows.len() && rows[end].kind != Kind::Keep {
                end += 1;
            }
            let look = (end + CONTEXT * 2).min(rows.len());
            if let Some(next) = (end..look).find(|at| rows[*at].kind != Kind::Keep) {
                end = next + 1;
                continue;
            }
            end = (end + CONTEXT).min(rows.len());
            break;
        }
        push_hunk(&mut out, rows, start, end);
        index = end;
    }
    out
}

fn push_hunk(out: &mut String, rows: &[Row], start: usize, end: usize) {
    let mut old_line = 1usize;
    let mut new_line = 1usize;
    for row in &rows[..start] {
        match row.kind {
            Kind::Keep => {
                old_line += 1;
                new_line += 1;
            }
            Kind::Delete => old_line += 1,
            Kind::Insert => new_line += 1,
        }
    }
    let mut old_count = 0usize;
    let mut new_count = 0usize;
    for row in &rows[start..end] {
        match row.kind {
            Kind::Keep => {
                old_count += 1;
                new_count += 1;
            }
            Kind::Delete => old_count += 1,
            Kind::Insert => new_count += 1,
        }
    }
    let old_start = if old_count == 0 { 0 } else { old_line };
    let new_start = if new_count == 0 { 0 } else { new_line };
    out.push_str(&format!(
        "@@ -{old_start},{old_count} +{new_start},{new_count} @@\n"
    ));
    for row in &rows[start..end] {
        let prefix = match row.kind {
            Kind::Keep => ' ',
            Kind::Delete => '-',
            Kind::Insert => '+',
        };
        out.push(prefix);
        out.push_str(&row.text);
        out.push('\n');
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_small_edit_keeps_the_changed_line() {
        let change = change_from_texts(
            "src/main.rs",
            "fn main() { panic!(\"x\") }\n",
            "fn main() {}\n",
        );
        assert_eq!(change.path, "src/main.rs");
        assert!(
            change.diff.contains("-fn main() { panic!(\"x\") }"),
            "{}",
            change.diff
        );
        assert!(change.diff.contains("+fn main() {}"), "{}", change.diff);
    }

    #[test]
    fn a_large_middle_is_omitted() {
        let old: String = (0..LINE_CAP + 1)
            .map(|index| format!("old {index}\n"))
            .collect();
        let new: String = (0..LINE_CAP + 1)
            .map(|index| format!("new {index}\n"))
            .collect();
        assert_eq!(unified_diff(&old, &new), OMITTED);
    }

    #[test]
    fn structured_json_uses_old_and_new_string_fields() {
        let value = json!({
            "file_path": "src/lib.rs",
            "old_string": "alpha\n",
            "new_string": "beta\n"
        });
        let change = structured_change(Some(&value)).unwrap_or_else(|| panic!("change"));
        assert_eq!(change.path, "src/lib.rs");
        assert!(change.diff.contains("-alpha"), "{}", change.diff);
        assert!(change.diff.contains("+beta"), "{}", change.diff);
        assert!(structured_change(Some(&json!("just text"))).is_none());
    }

    #[test]
    fn a_diff_block_wins_over_raw_json() {
        let diff =
            agent_client_protocol::v1::schema::Diff::new("/work/a.rs", "next\n").old_text("prev\n");
        let content = vec![ToolCallContent::from(diff)];
        let raw = json!({
            "path": "other.rs",
            "oldText": "no",
            "newText": "nope"
        });
        let changes = file_changes(&content, Some(&raw), None);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].path, "/work/a.rs");
        assert!(changes[0].diff.contains("-prev"));
    }
}
