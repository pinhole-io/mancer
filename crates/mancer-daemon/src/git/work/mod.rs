//! Status, index, and remote operations for one resolved git root.

use std::fs;
use std::path::Path;

use mancer_protocol::{
    GitBranch, GitBranchList, GitChangeKind, GitDiff, GitFileChange, GitStatus, MAX_GIT_DIFF,
    valid_git_sha, valid_workspace_path,
};

use super::{git_ok, git_run, git_text, local_wait, network_wait};

mod head;

pub(super) use head::parse_porcelain;
use head::{check_paths, clip_diff, has_head, head_has, resolve_sha, synthetic_untracked, tracked};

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

#[cfg(test)]
mod tests;
