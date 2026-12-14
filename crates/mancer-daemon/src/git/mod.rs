//! Host git for the source-control panel.
//!
//! Every repository is the git root that contains the host folder, or a git
//! root under that folder. The caller cannot name a path outside that set.

mod commit_msg;
mod graph;
mod work;

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use mancer_protocol::{
    GitRepoInfo, GitRepoKind, GitRepoList, MAX_GIT_REPOS, valid_git_ref, valid_workspace_path,
};
use serde_json::Value;

pub(crate) use commit_msg::ask as ask_commit_message;

const LOCAL_WAIT: Duration = Duration::from_secs(20);
const NETWORK_WAIT: Duration = Duration::from_secs(60);
const SCAN_DEPTH: usize = 4;

pub(crate) enum GitOp {
    Repos,
    Status {
        repo: String,
    },
    Stage {
        repo: String,
        paths: Vec<String>,
    },
    Unstage {
        repo: String,
        paths: Vec<String>,
    },
    Discard {
        repo: String,
        paths: Vec<String>,
    },
    Diff {
        repo: String,
        path: String,
        staged: bool,
        sha: String,
    },
    Commit {
        repo: String,
        message: String,
        amend: bool,
        stage_all: bool,
    },
    Sync {
        repo: String,
    },
    Fetch {
        repo: String,
    },
    Pull {
        repo: String,
    },
    Push {
        repo: String,
    },
    Branches {
        repo: String,
    },
    Checkout {
        repo: String,
        name: String,
        create: bool,
    },
    Graph {
        repo: String,
        filter: String,
    },
}

pub(crate) fn run(folder: &Path, op: GitOp) -> Result<Value, String> {
    let value = match op {
        GitOp::Repos => serde_json::to_value(discover(folder)?),
        GitOp::Status { repo } => {
            let (path, key) = resolve_repo(folder, &repo)?;
            serde_json::to_value(work::status(&path, &key)?)
        }
        GitOp::Stage { repo, paths } => {
            let (path, key) = resolve_repo(folder, &repo)?;
            work::stage(&path, &paths)?;
            serde_json::to_value(work::status(&path, &key)?)
        }
        GitOp::Unstage { repo, paths } => {
            let (path, key) = resolve_repo(folder, &repo)?;
            work::unstage(&path, &paths)?;
            serde_json::to_value(work::status(&path, &key)?)
        }
        GitOp::Discard { repo, paths } => {
            let (path, key) = resolve_repo(folder, &repo)?;
            work::discard(&path, &paths)?;
            serde_json::to_value(work::status(&path, &key)?)
        }
        GitOp::Diff {
            repo,
            path,
            staged,
            sha,
        } => {
            let (root, key) = resolve_repo(folder, &repo)?;
            serde_json::to_value(work::diff(&root, &key, &path, staged, &sha)?)
        }
        GitOp::Commit {
            repo,
            message,
            amend,
            stage_all,
        } => {
            let (path, key) = resolve_repo(folder, &repo)?;
            work::commit(&path, &message, amend, stage_all)?;
            serde_json::to_value(work::status(&path, &key)?)
        }
        GitOp::Fetch { repo } => {
            let (path, key) = resolve_repo(folder, &repo)?;
            work::fetch(&path)?;
            serde_json::to_value(work::status(&path, &key)?)
        }
        GitOp::Pull { repo } => {
            let (path, key) = resolve_repo(folder, &repo)?;
            work::pull(&path)?;
            serde_json::to_value(work::status(&path, &key)?)
        }
        GitOp::Push { repo } => {
            let (path, key) = resolve_repo(folder, &repo)?;
            work::push(&path)?;
            serde_json::to_value(work::status(&path, &key)?)
        }
        GitOp::Sync { repo } => {
            let (path, key) = resolve_repo(folder, &repo)?;
            work::sync(&path, &key)?;
            serde_json::to_value(work::status(&path, &key)?)
        }
        GitOp::Branches { repo } => {
            let (path, key) = resolve_repo(folder, &repo)?;
            serde_json::to_value(work::branches(&path, &key)?)
        }
        GitOp::Checkout { repo, name, create } => {
            let (path, key) = resolve_repo(folder, &repo)?;
            if !valid_git_ref(&name) {
                return Err("invalid branch".to_string());
            }
            work::checkout(&path, &name, create)?;
            serde_json::to_value(work::status(&path, &key)?)
        }
        GitOp::Graph { repo, filter } => {
            let (path, key) = resolve_repo(folder, &repo)?;
            serde_json::to_value(graph::graph(&path, &key, &filter)?)
        }
    };
    value.map_err(|error| error.to_string())
}

/// Staged diff, or the unstaged diff when the index is clean.
pub(crate) fn message_diff(folder: &Path, repo: &str) -> Result<String, String> {
    let (path, _) = resolve_repo(folder, repo)?;
    commit_msg::diff_text(&path)
}

fn discover(folder: &Path) -> Result<GitRepoList, String> {
    let folder = canonicalize_dir(folder)?;
    let mut repos = Vec::new();
    let mut seen = HashSet::new();
    if let Some(top) = toplevel(&folder) {
        seen.insert(top.clone());
        repos.push(GitRepoInfo {
            repo: String::new(),
            path: top.display().to_string(),
            name: dir_name(&top),
            kind: GitRepoKind::Root,
        });
        for sub in submodule_paths(&top) {
            if repos.len() >= MAX_GIT_REPOS {
                break;
            }
            let Some(abs) = canonicalize_dir(&top.join(&sub)).ok() else {
                continue;
            };
            if !abs.starts_with(&folder) || !seen.insert(abs.clone()) {
                continue;
            }
            let Some(rel) = relative(&folder, &abs) else {
                continue;
            };
            repos.push(GitRepoInfo {
                repo: rel,
                path: abs.display().to_string(),
                name: dir_name(&abs),
                kind: GitRepoKind::Submodule,
            });
        }
    }
    scan_nested(&folder, &folder, 0, &mut seen, &mut repos);
    Ok(GitRepoList { repos })
}

fn scan_nested(
    folder: &Path,
    dir: &Path,
    depth: usize,
    seen: &mut HashSet<PathBuf>,
    repos: &mut Vec<GitRepoInfo>,
) {
    if depth > SCAN_DEPTH || repos.len() >= MAX_GIT_REPOS {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if repos.len() >= MAX_GIT_REPOS {
            return;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if matches!(
            name.as_str(),
            ".git" | "target" | "node_modules" | "dist" | ".mancer" | "vendor"
        ) {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.file_type().is_dir() && !meta.file_type().is_symlink() {
            continue;
        }
        let Ok(canon) = fs::canonicalize(&path) else {
            continue;
        };
        if !canon.starts_with(folder) || !canon.is_dir() {
            continue;
        }
        if canon.join(".git").exists()
            && let Some(top) = toplevel(&canon)
            && top == canon
            && seen.insert(canon.clone())
            && let Some(rel) = relative(folder, &canon)
        {
            repos.push(GitRepoInfo {
                repo: rel,
                path: canon.display().to_string(),
                name: dir_name(&canon),
                kind: GitRepoKind::Nested,
            });
        }
        scan_nested(folder, &canon, depth + 1, seen, repos);
    }
}

fn submodule_paths(repo: &Path) -> Vec<String> {
    let file = repo.join(".gitmodules");
    let Ok(text) = fs::read_to_string(&file) else {
        return Vec::new();
    };
    let mut paths = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        let Some(value) = line.strip_prefix("path") else {
            continue;
        };
        let value = value.trim().trim_start_matches('=').trim();
        if valid_workspace_path(value) && !value.is_empty() {
            paths.push(value.to_string());
        }
    }
    paths
}

pub(crate) fn resolve_repo(folder: &Path, repo: &str) -> Result<(PathBuf, String), String> {
    if !valid_workspace_path(repo) {
        return Err("invalid repo".to_string());
    }
    let folder = canonicalize_dir(folder)?;
    if repo.is_empty() {
        let top = toplevel(&folder).ok_or_else(|| "workspace is not a git repo".to_string())?;
        return Ok((top, String::new()));
    }
    let path = canonicalize_dir(&folder.join(repo))?;
    if !path.starts_with(&folder) {
        return Err("repo leaves the folder".to_string());
    }
    let top = toplevel(&path).ok_or_else(|| "repo is not a git root".to_string())?;
    if top != path {
        return Err("repo is not a git root".to_string());
    }
    Ok((path, repo.to_string()))
}

fn canonicalize_dir(path: &Path) -> Result<PathBuf, String> {
    let path = fs::canonicalize(path).map_err(|_| "the folder is missing".to_string())?;
    if !path.is_dir() {
        return Err("the folder is not a directory".to_string());
    }
    Ok(path)
}

fn toplevel(path: &Path) -> Option<PathBuf> {
    let text = git_text(path, &["rev-parse", "--show-toplevel"], LOCAL_WAIT).ok()?;
    let reported = PathBuf::from(text.trim());
    let reported = fs::canonicalize(&reported).unwrap_or(reported);
    reported.is_dir().then_some(reported)
}

fn relative(folder: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(folder).ok()?;
    let text = rel.to_string_lossy().replace('\\', "/");
    if text.is_empty() || !valid_workspace_path(&text) {
        return None;
    }
    Some(text)
}

fn dir_name(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("repo")
        .to_string()
}

pub(crate) fn listed_repos(folder: &Path) -> Result<GitRepoList, String> {
    discover(folder)
}

pub(crate) fn git_text(repo: &Path, args: &[&str], timeout: Duration) -> Result<String, String> {
    let owned: Vec<String> = args.iter().map(|arg| (*arg).to_string()).collect();
    let output = git_run(repo, &owned, timeout)?;
    if !output.status.success() {
        return Err(git_error(&output));
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

pub(crate) fn git_ok(repo: &Path, args: &[String], timeout: Duration) -> Result<(), String> {
    let output = git_run(repo, args, timeout)?;
    if output.status.success() {
        Ok(())
    } else {
        Err(git_error(&output))
    }
}

pub(crate) fn git_run(repo: &Path, args: &[String], timeout: Duration) -> Result<Output, String> {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(repo)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "Never")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|_| "git failed to start".to_string())?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => {
                return child
                    .wait_with_output()
                    .map_err(|_| "git failed".to_string());
            }
            Ok(None) if started.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("git timed out".to_string());
            }
            Ok(None) => thread::sleep(Duration::from_millis(30)),
            Err(_) => return Err("git failed".to_string()),
        }
    }
}

pub(crate) fn git_error(output: &Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let text = if stderr.trim().is_empty() {
        stdout.trim()
    } else {
        stderr.trim()
    };
    let text = redact(text);
    if text.is_empty() {
        return "git failed".to_string();
    }
    let mut clipped: String = text.chars().take(500).collect();
    if text.chars().count() > 500 {
        clipped.push_str("...");
    }
    clipped
}

pub(crate) fn redact(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(pos) = rest.find("://") {
        out.push_str(&rest[..pos + 3]);
        rest = &rest[pos + 3..];
        if let Some(at) = rest.find('@') {
            let head = &rest[..at];
            if head.contains(':') && !head.contains(['/', ' ', '\n', '\t', '?']) {
                rest = &rest[at + 1..];
            }
        }
    }
    out.push_str(rest);
    out
}

pub(crate) fn local_wait() -> Duration {
    LOCAL_WAIT
}

pub(crate) fn network_wait() -> Duration {
    NETWORK_WAIT
}

#[cfg(test)]
mod tests {
    use super::{GitOp, discover, resolve_repo, run};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn git(dir: &Path, args: &[&str]) -> Result<(), String> {
        let status = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .status()
            .map_err(|error| error.to_string())?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("git failed: {args:?}"))
        }
    }

    fn repo() -> Result<PathBuf, String> {
        static N: AtomicU64 = AtomicU64::new(1);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("mancer-git-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).map_err(|error| error.to_string())?;
        git(&root, &["init", "-q", "-b", "main"])?;
        git(&root, &["config", "user.email", "test@example.com"])?;
        git(&root, &["config", "user.name", "test"])?;
        git(&root, &["config", "commit.gpgsign", "false"])?;
        fs::write(root.join("note.txt"), "base").map_err(|error| error.to_string())?;
        git(&root, &["add", "note.txt"])?;
        git(
            &root,
            &["-c", "commit.gpgsign=false", "commit", "-q", "-m", "base"],
        )?;
        fs::canonicalize(&root).map_err(|error| error.to_string())
    }

    #[test]
    fn discovery_includes_a_nested_repository() -> Result<(), String> {
        let root = repo()?;
        let nested = root.join("nested");
        fs::create_dir_all(&nested).map_err(|error| error.to_string())?;
        git(&nested, &["init", "-q", "-b", "main"])?;
        git(&nested, &["config", "user.email", "test@example.com"])?;
        git(&nested, &["config", "user.name", "test"])?;
        fs::write(nested.join("child.txt"), "child").map_err(|error| error.to_string())?;
        git(&nested, &["add", "child.txt"])?;
        git(
            &nested,
            &["-c", "commit.gpgsign=false", "commit", "-q", "-m", "child"],
        )?;
        let list = discover(&root)?;
        if !list.repos.iter().any(|item| item.repo.is_empty()) {
            return Err("the root repository is missing".to_string());
        }
        if !list
            .repos
            .iter()
            .any(|item| item.repo == "nested" && item.kind == mancer_protocol::GitRepoKind::Nested)
        {
            return Err("the nested repository is missing".to_string());
        }
        let _ = fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn a_parent_path_is_not_a_repository_key() -> Result<(), String> {
        let root = repo()?;
        match resolve_repo(&root, "../elsewhere") {
            Err(error) if error == "invalid repo" => {}
            Err(error) => return Err(error),
            Ok(_) => return Err("a parent path was accepted".to_string()),
        }
        let child = root.join("plain");
        fs::create_dir_all(&child).map_err(|error| error.to_string())?;
        match run(
            &root,
            GitOp::Status {
                repo: "plain".to_string(),
            },
        ) {
            Err(error) if error == "repo is not a git root" => {}
            Err(error) => return Err(error),
            Ok(_) => return Err("a plain directory was accepted".to_string()),
        }
        let _ = fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn stage_commit_discard_and_branch_round_trip() -> Result<(), String> {
        let root = repo()?;
        fs::write(root.join("note.txt"), "changed").map_err(|error| error.to_string())?;
        fs::write(root.join("extra.txt"), "new").map_err(|error| error.to_string())?;
        let staged = run(
            &root,
            GitOp::Stage {
                repo: String::new(),
                paths: vec!["note.txt".to_string()],
            },
        )?;
        let files = staged
            .get("files")
            .and_then(|item| item.as_array())
            .ok_or_else(|| "status has no files".to_string())?;
        if !files.iter().any(|file| {
            file.get("path").and_then(|item| item.as_str()) == Some("note.txt")
                && file.get("staged").and_then(|item| item.as_bool()) == Some(true)
        }) {
            return Err("note.txt was not staged".to_string());
        }
        run(
            &root,
            GitOp::Unstage {
                repo: String::new(),
                paths: vec!["note.txt".to_string()],
            },
        )?;
        run(
            &root,
            GitOp::Discard {
                repo: String::new(),
                paths: vec!["note.txt".to_string(), "extra.txt".to_string()],
            },
        )?;
        let note = fs::read_to_string(root.join("note.txt")).map_err(|error| error.to_string())?;
        if note != "base" || root.join("extra.txt").exists() {
            return Err("discard did not restore the worktree".to_string());
        }
        fs::write(root.join("note.txt"), "shipped").map_err(|error| error.to_string())?;
        run(
            &root,
            GitOp::Commit {
                repo: String::new(),
                message: "Ship the note".to_string(),
                amend: false,
                stage_all: true,
            },
        )?;
        let text = fs::read_to_string(root.join("note.txt")).map_err(|error| error.to_string())?;
        if text != "shipped" {
            return Err(text);
        }
        run(
            &root,
            GitOp::Checkout {
                repo: String::new(),
                name: "feature/git".to_string(),
                create: true,
            },
        )?;
        let status = run(
            &root,
            GitOp::Status {
                repo: String::new(),
            },
        )?;
        if status.get("branch").and_then(|item| item.as_str()) != Some("feature/git") {
            return Err("checkout did not switch branches".to_string());
        }
        let graph = run(
            &root,
            GitOp::Graph {
                repo: String::new(),
                filter: "all".to_string(),
            },
        )?;
        let commits = graph
            .get("commits")
            .and_then(|item| item.as_array())
            .ok_or_else(|| "graph has no commits".to_string())?;
        if commits.len() < 2 {
            return Err("the graph is missing a commit".to_string());
        }
        let _ = fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn redact_strips_userinfo_from_a_url() {
        let text = super::redact("failed https://alice:secret@github.com/acme/repo");
        if text.contains("secret") || text.contains("alice") {
            panic!("{text}");
        }
        assert!(text.contains("github.com/acme/repo"));
    }
}
