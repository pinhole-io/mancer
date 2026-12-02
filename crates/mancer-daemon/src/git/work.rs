//! Status, index, and remote operations for one resolved git root.

use std::fs;
use std::path::Path;

use mancer_protocol::{
    GitBranch, GitBranchList, GitChangeKind, GitDiff, GitFileChange, GitStatus, MAX_GIT_DIFF,
    valid_git_sha, valid_workspace_path,
};

use super::{git_ok, git_run, git_text, local_wait, network_wait};

pub(super) fn status(repo: &Path, key: &str) -> Result<GitStatus, String> {
    let output = git_run(
        repo,
        &[
            "status".to_string(),
            "--porcelain=v2".to_string(),
            "--branch".to_string(),
            "-z".to_string(),
            "--untracked-files=normal".to_string(),
        ],
        local_wait(),
    )?;
    if !output.status.success() {
        return Err(super::git_error(&output));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut parsed = parse_porcelain(&text)?;
    parsed.repo = key.to_string();
    parsed.path = repo.display().to_string();
    Ok(parsed)
}

pub(super) fn stage(repo: &Path, paths: &[String]) -> Result<(), String> {
    check_paths(paths)?;
    let mut args = vec!["add".to_string()];
    if paths.is_empty() {
        args.extend(["-A".to_string(), "--".to_string(), ".".to_string()]);
    } else {
        args.push("--".to_string());
        args.extend(paths.iter().cloned());
    }
    git_ok(repo, &args, local_wait())
}

pub(super) fn unstage(repo: &Path, paths: &[String]) -> Result<(), String> {
    check_paths(paths)?;
    if has_head(repo)? {
        let mut args = vec!["restore".to_string(), "--staged".to_string()];
        if paths.is_empty() {
            args.push(".".to_string());
        } else {
            args.push("--".to_string());
            args.extend(paths.iter().cloned());
        }
        git_ok(repo, &args, local_wait())
    } else if paths.is_empty() {
        git_ok(
            repo,
            &[
                "rm".to_string(),
                "-r".to_string(),
                "-q".to_string(),
                "--cached".to_string(),
                ".".to_string(),
            ],
            local_wait(),
        )
    } else {
        let mut args = vec![
            "rm".to_string(),
            "-q".to_string(),
            "--cached".to_string(),
            "--".to_string(),
        ];
        args.extend(paths.iter().cloned());
        git_ok(repo, &args, local_wait())
    }
}

pub(super) fn discard(repo: &Path, paths: &[String]) -> Result<(), String> {
    let paths = if paths.is_empty() {
        status(repo, "")?
            .files
            .into_iter()
            .map(|file| file.path)
            .collect::<Vec<_>>()
    } else {
        check_paths(paths)?;
        paths.to_vec()
    };
    for path in paths {
        discard_one(repo, &path)?;
    }
    Ok(())
}

pub(super) fn diff(
    repo: &Path,
    key: &str,
    path: &str,
    staged: bool,
    sha: &str,
) -> Result<GitDiff, String> {
    if !path.is_empty() && !valid_workspace_path(path) {
        return Err("invalid workspace path".to_string());
    }
    let text = if !sha.is_empty() {
        if !valid_git_sha(sha) {
            return Err("invalid commit".to_string());
        }
        let full = resolve_sha(repo, sha)?;
        git_text(
            repo,
            &[
                "show",
                "--format=",
                "--no-ext-diff",
                "--no-color",
                "--find-renames",
                &full,
            ],
            local_wait(),
        )?
    } else if path.is_empty() {
        worktree_diff(repo, staged, None)?
    } else {
        let mut text = worktree_diff(repo, staged, Some(path))?;
        if text.trim().is_empty() && !staged && !tracked(repo, path)? {
            text = synthetic_untracked(repo, path)?;
        }
        text
    };
    Ok(GitDiff {
        repo: key.to_string(),
        path: path.to_string(),
        staged,
        sha: sha.to_string(),
        diff: clip_diff(&text),
    })
}

pub(super) fn commit(
    repo: &Path,
    message: &str,
    amend: bool,
    stage_all: bool,
) -> Result<(), String> {
    if stage_all {
        stage(repo, &[])?;
    }
    let mut args = vec!["commit".to_string()];
    if amend {
        args.push("--amend".to_string());
    }
    args.push("-m".to_string());
    args.push(message.to_string());
    git_ok(repo, &args, local_wait())
}

pub(super) fn fetch(repo: &Path) -> Result<(), String> {
    git_ok(
        repo,
        &["fetch".to_string(), "--prune".to_string()],
        network_wait(),
    )
}

pub(super) fn pull(repo: &Path) -> Result<(), String> {
    git_ok(
        repo,
        &["pull".to_string(), "--ff-only".to_string()],
        network_wait(),
    )
}

pub(super) fn push(repo: &Path) -> Result<(), String> {
    git_ok(repo, &["push".to_string()], network_wait())
}

pub(super) fn sync(repo: &Path, key: &str) -> Result<(), String> {
    fetch(repo)?;
    let current = status(repo, key)?;
    if current.behind > 0 {
        pull(repo)?;
    }
    let current = status(repo, key)?;
    if current.ahead > 0 {
        push(repo)?;
    }
    Ok(())
}

pub(super) fn branches(repo: &Path, key: &str) -> Result<GitBranchList, String> {
    let text = git_text(
        repo,
        &[
            "for-each-ref",
            "--format=%(refname)%00%(HEAD)",
            "refs/heads",
            "refs/remotes",
        ],
        local_wait(),
    )?;
    let mut branches = Vec::new();
    for line in text.lines() {
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split('\0');
        let Some(name) = parts.next() else {
            continue;
        };
        let current = parts.next().unwrap_or("").contains('*');
        let (name, remote) = if let Some(local) = name.strip_prefix("refs/heads/") {
            (local, false)
        } else if let Some(remote_name) = name.strip_prefix("refs/remotes/") {
            if remote_name.ends_with("/HEAD") {
                continue;
            }
            (remote_name, true)
        } else {
            continue;
        };
        if !mancer_protocol::valid_git_ref(name) {
            continue;
        }
        branches.push(GitBranch {
            name: name.to_string(),
            current: current && !remote,
            remote,
        });
    }
    branches.sort_by(|left, right| {
        right
            .current
            .cmp(&left.current)
            .then_with(|| left.remote.cmp(&right.remote))
            .then_with(|| left.name.cmp(&right.name))
    });
    Ok(GitBranchList {
        repo: key.to_string(),
        branches,
    })
}

pub(super) fn checkout(repo: &Path, name: &str, create: bool) -> Result<(), String> {
    let args = if create {
        vec!["checkout".to_string(), "-b".to_string(), name.to_string()]
    } else {
        vec!["checkout".to_string(), name.to_string()]
    };
    git_ok(repo, &args, local_wait())
}

fn discard_one(repo: &Path, path: &str) -> Result<(), String> {
    if !valid_workspace_path(path) || path.is_empty() {
        return Err("invalid path".to_string());
    }
    if !tracked(repo, path)? {
        return delete_inside(repo, path);
    }
    if has_head(repo)? && head_has(repo, path)? {
        git_ok(
            repo,
            &[
                "restore".to_string(),
                "--source=HEAD".to_string(),
                "--staged".to_string(),
                "--worktree".to_string(),
                "--".to_string(),
                path.to_string(),
            ],
            local_wait(),
        )
    } else {
        let _ = git_ok(
            repo,
            &[
                "rm".to_string(),
                "-q".to_string(),
                "--cached".to_string(),
                "--".to_string(),
                path.to_string(),
            ],
            local_wait(),
        );
        delete_inside(repo, path)
    }
}

fn delete_inside(repo: &Path, rel: &str) -> Result<(), String> {
    let path = repo.join(rel);
    let Ok(meta) = fs::symlink_metadata(&path) else {
        return Ok(());
    };
    if meta.file_type().is_symlink() {
        let parent = path
            .parent()
            .ok_or_else(|| "the path leaves the repo".to_string())?;
        let parent =
            fs::canonicalize(parent).map_err(|_| "the path leaves the repo".to_string())?;
        let repo = fs::canonicalize(repo).map_err(|_| "the repo is missing".to_string())?;
        if !parent.starts_with(&repo) {
            return Err("the path leaves the repo".to_string());
        }
        fs::remove_file(&path).map_err(|_| "the file cannot be removed".to_string())?;
        return Ok(());
    }
    let canon = fs::canonicalize(&path).map_err(|_| "the path leaves the repo".to_string())?;
    let repo = fs::canonicalize(repo).map_err(|_| "the repo is missing".to_string())?;
    if !canon.starts_with(&repo) {
        return Err("the path leaves the repo".to_string());
    }
    if canon.is_dir() {
        fs::remove_dir_all(&canon).map_err(|_| "the file cannot be removed".to_string())
    } else {
        fs::remove_file(&canon).map_err(|_| "the file cannot be removed".to_string())
    }
}

fn worktree_diff(repo: &Path, staged: bool, path: Option<&str>) -> Result<String, String> {
    let mut args = vec![
        "diff".to_string(),
        "--no-ext-diff".to_string(),
        "--no-color".to_string(),
    ];
    if staged {
        args.push("--cached".to_string());
    }
    if let Some(path) = path {
        args.push("--".to_string());
        args.push(path.to_string());
    }
    let output = git_run(repo, &args, local_wait())?;
    if !output.status.success() {
        return Err(super::git_error(&output));
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

fn synthetic_untracked(repo: &Path, rel: &str) -> Result<String, String> {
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

fn resolve_sha(repo: &Path, sha: &str) -> Result<String, String> {
    let spec = format!("{sha}^{{commit}}");
    let text = git_text(repo, &["rev-parse", "--verify", &spec], local_wait())?;
    let full = text.trim().to_string();
    if full.len() != 40 || !full.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return Err("invalid commit".to_string());
    }
    Ok(full)
}

fn tracked(repo: &Path, path: &str) -> Result<bool, String> {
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

fn has_head(repo: &Path) -> Result<bool, String> {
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

fn head_has(repo: &Path, path: &str) -> Result<bool, String> {
    let spec = format!("HEAD:{path}");
    let output = git_run(
        repo,
        &["cat-file".to_string(), "-e".to_string(), spec],
        local_wait(),
    )?;
    Ok(output.status.success())
}

fn check_paths(paths: &[String]) -> Result<(), String> {
    for path in paths {
        if path.is_empty() || !valid_workspace_path(path) {
            return Err("invalid path".to_string());
        }
    }
    Ok(())
}

fn clip_diff(text: &str) -> String {
    if text.len() <= MAX_GIT_DIFF {
        return text.to_string();
    }
    let mut clipped: String = text.chars().take(MAX_GIT_DIFF).collect();
    clipped.push_str("\n[truncated]");
    clipped
}

pub(super) fn parse_porcelain(text: &str) -> Result<GitStatus, String> {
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

fn push_file(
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

fn kinds_from_xy(xy: &str) -> (Option<GitChangeKind>, Option<GitChangeKind>) {
    let mut chars = xy.chars();
    let staged = chars.next().map(kind_from_code).unwrap_or(None);
    let unstaged = chars.next().map(kind_from_code).unwrap_or(None);
    (staged, unstaged)
}

fn kind_from_code(code: char) -> Option<GitChangeKind> {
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

#[cfg(test)]
mod tests {
    use super::parse_porcelain;
    use mancer_protocol::GitChangeKind;

    #[test]
    fn porcelain_v2_keeps_spaces_renames_and_conflicts() -> Result<(), String> {
        let text = "\
# branch.oid abc\0\
# branch.head main\0\
# branch.upstream origin/main\0\
# branch.ab +1 -2\0\
1 M. N... 100644 100644 100644 abc src/lib.rs\0\
1 .M N... 100644 100644 100644 abc README.md\0\
2 R. N... 100644 100644 100644 abc def R100 new file.txt\0old file.txt\0\
? brand new.txt\0\
u UU N... 100644 100644 100644 100644 abc def ghi conflict.txt\0";
        let status = parse_porcelain(text)?;
        if status.branch != "main" || status.upstream != "origin/main" {
            return Err(format!(
                "branch headers: {} {}",
                status.branch, status.upstream
            ));
        }
        if status.ahead != 1 || status.behind != 2 {
            return Err("ahead/behind was not parsed".to_string());
        }
        let staged = status
            .files
            .iter()
            .find(|file| file.path == "src/lib.rs")
            .ok_or_else(|| "staged file is missing".to_string())?;
        if !staged.staged || staged.kind != GitChangeKind::Modified {
            return Err("src/lib.rs was not staged".to_string());
        }
        let unstaged = status
            .files
            .iter()
            .any(|file| file.path == "README.md" && !file.staged);
        if !unstaged {
            return Err("README.md was not unstaged".to_string());
        }
        let renamed = status
            .files
            .iter()
            .find(|file| file.path == "new file.txt")
            .ok_or_else(|| "rename is missing".to_string())?;
        if renamed.old_path.as_deref() != Some("old file.txt")
            || renamed.kind != GitChangeKind::Renamed
        {
            return Err("rename paths were lost".to_string());
        }
        if !status
            .files
            .iter()
            .any(|file| file.path == "brand new.txt" && file.kind == GitChangeKind::Untracked)
        {
            return Err("untracked file is missing".to_string());
        }
        if !status
            .files
            .iter()
            .any(|file| file.path == "conflict.txt" && file.kind == GitChangeKind::Conflict)
        {
            return Err("conflict is missing".to_string());
        }
        Ok(())
    }
}
