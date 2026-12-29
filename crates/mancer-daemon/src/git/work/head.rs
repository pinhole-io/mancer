use super::*;

pub(super) fn synthetic_untracked(repo: &Path, rel: &str) -> Result<String, String> {
    let path = repo.join(rel);
    let bytes = fs::read(&path).map_err(|_| "the file cannot be read".to_string())?;
    if bytes.contains(&0) || bytes.len() > MAX_GIT_DIFF {
        return Ok(format!("diff --git a/{rel} b/{rel}\nBinary file\n"));
    }
    let text = String::from_utf8(bytes).map_err(|_| "the file is not text".to_string())?;
    let mut out =
        format!("diff --git a/{rel} b/{rel}\nnew file mode 100644\n--- /dev/null\n+++ b/{rel}\n");
    for line in text.lines() {
        out.push('+');
        out.push_str(line);
        out.push('\n');
    }
    Ok(out)
}

pub(super) fn resolve_sha(repo: &Path, sha: &str) -> Result<String, String> {
    let spec = format!("{sha}^{{commit}}");
    let text = git_text(repo, &["rev-parse", "--verify", &spec], local_wait())?;
    let full = text.trim().to_string();
    if full.len() != 40 || !full.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return Err("invalid commit".to_string());
    }
    Ok(full)
}

pub(super) fn tracked(repo: &Path, path: &str) -> Result<bool, String> {
    let output = git_run(
        repo,
        &[
            "ls-files".to_string(),
            "--error-unmatch".to_string(),
            "--".to_string(),
            path.to_string(),
        ],
        local_wait(),
    )?;
    Ok(output.status.success())
}

pub(super) fn has_head(repo: &Path) -> Result<bool, String> {
    let output = git_run(
        repo,
        &[
            "rev-parse".to_string(),
            "--verify".to_string(),
            "HEAD".to_string(),
        ],
        local_wait(),
    )?;
    Ok(output.status.success())
}

pub(super) fn head_has(repo: &Path, path: &str) -> Result<bool, String> {
    let spec = format!("HEAD:{path}");
    let output = git_run(
        repo,
        &["cat-file".to_string(), "-e".to_string(), spec],
        local_wait(),
    )?;
    Ok(output.status.success())
}

pub(super) fn check_paths(paths: &[String]) -> Result<(), String> {
    for path in paths {
        if path.is_empty() || !valid_workspace_path(path) {
            return Err("invalid path".to_string());
        }
    }
    Ok(())
}

pub(super) fn clip_diff(text: &str) -> String {
    if text.len() <= MAX_GIT_DIFF {
        return text.to_string();
    }
    let mut clipped: String = text.chars().take(MAX_GIT_DIFF).collect();
    clipped.push_str("\n[truncated]");
    clipped
}

pub(in super::super) fn parse_porcelain(text: &str) -> Result<GitStatus, String> {
    let mut status = GitStatus {
        repo: String::new(),
        path: String::new(),
        branch: String::new(),
        upstream: String::new(),
        ahead: 0,
        behind: 0,
        detached: false,
        files: Vec::new(),
        truncated: false,
    };
    let records: Vec<&str> = text.split('\0').collect();
    let mut index = 0;
    while index < records.len() {
        let record = records[index];
        if record.is_empty() {
            index += 1;
            continue;
        }
        if let Some(head) = record.strip_prefix("# branch.head ") {
            status.detached = head.starts_with('(');
            status.branch = head.to_string();
            index += 1;
            continue;
        }
        if let Some(upstream) = record.strip_prefix("# branch.upstream ") {
            status.upstream = upstream.to_string();
            index += 1;
            continue;
        }
        if let Some(ab) = record.strip_prefix("# branch.ab ") {
            for part in ab.split_whitespace() {
                if let Some(value) = part.strip_prefix('+') {
                    status.ahead = value.parse().unwrap_or(0);
                } else if let Some(value) = part.strip_prefix('-') {
                    status.behind = value.parse().unwrap_or(0);
                }
            }
            index += 1;
            continue;
        }
        if record.starts_with("# ") {
            index += 1;
            continue;
        }
        if let Some(path) = record.strip_prefix("? ") {
            push_file(&mut status, path, None, GitChangeKind::Untracked, false);
            index += 1;
            continue;
        }
        if record.starts_with("1 ") || record.starts_with("2 ") || record.starts_with("u ") {
            let renamed = record.starts_with("2 ");
            let conflict = record.starts_with("u ");
            let fields: Vec<&str> = if renamed {
                record.splitn(10, ' ').collect()
            } else if conflict {
                record.splitn(11, ' ').collect()
            } else {
                record.splitn(9, ' ').collect()
            };
            let xy = fields.get(1).copied().unwrap_or("");
            let path = fields.last().copied().unwrap_or("");
            let old = if renamed {
                index += 1;
                records.get(index).map(|item| (*item).to_string())
            } else {
                None
            };
            if conflict {
                push_file(&mut status, path, old, GitChangeKind::Conflict, false);
            } else {
                let (staged_kind, unstaged_kind) = kinds_from_xy(xy);
                if let Some(kind) = staged_kind {
                    push_file(&mut status, path, old.clone(), kind, true);
                }
                if let Some(kind) = unstaged_kind {
                    push_file(&mut status, path, old, kind, false);
                }
            }
            index += 1;
            continue;
        }
        index += 1;
    }
    Ok(status)
}

pub(super) fn push_file(
    status: &mut GitStatus,
    path: &str,
    old_path: Option<String>,
    kind: GitChangeKind,
    staged: bool,
) {
    if path.is_empty() || !valid_workspace_path(path) {
        return;
    }
    if status.files.len() >= 2_000 {
        status.truncated = true;
        return;
    }
    status.files.push(GitFileChange {
        path: path.to_string(),
        old_path,
        kind,
        staged,
    });
}

pub(super) fn kinds_from_xy(xy: &str) -> (Option<GitChangeKind>, Option<GitChangeKind>) {
    let mut chars = xy.chars();
    let staged = chars.next().map(kind_from_code).unwrap_or(None);
    let unstaged = chars.next().map(kind_from_code).unwrap_or(None);
    (staged, unstaged)
}

pub(super) fn kind_from_code(code: char) -> Option<GitChangeKind> {
    match code {
        'A' => Some(GitChangeKind::Added),
        'M' => Some(GitChangeKind::Modified),
        'D' => Some(GitChangeKind::Deleted),
        'R' => Some(GitChangeKind::Renamed),
        'C' => Some(GitChangeKind::Copied),
        'T' => Some(GitChangeKind::TypeChange),
        'U' => Some(GitChangeKind::Conflict),
        _ => None,
    }
}
