//! Task worktrees owned by the daemon.
//!
//! A tree is `<repo>/.mancer/worktrees/<id>` on branch `mancer/<id>`.
//! The base commit is `<repo>/.mancer/worktrees/<id>.base`.
//! A caller cannot pass a path or a branch.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use mancer_protocol::ReviewRow;
use serde_json::{Value, json};

const DIFF_CAP: usize = 4_096;
pub(crate) const MAX_REVIEWS: usize = 16;

pub enum ReviewOp {
    List,
    Diff(String),
    Accept(String),
    Toss(String),
    Open,
}

pub fn run(project: &Path, op: ReviewOp) -> Result<Value, String> {
    match op {
        ReviewOp::List => Ok(json!({ "reviews": list(project)? })),
        ReviewOp::Diff(id) => Ok(json!({ "diff": diff(project, &id)? })),
        ReviewOp::Accept(id) => {
            accept(project, &id)?;
            Ok(json!({}))
        }
        ReviewOp::Toss(id) => {
            toss(project, &id)?;
            Ok(json!({}))
        }
        ReviewOp::Open => serde_json::to_value(open(project)?).map_err(|error| error.to_string()),
    }
}

/// Create a task worktree in the project git root.
///
/// The caller does not choose the path or the branch.
/// At most [`MAX_REVIEWS`] trees stay open.
pub(crate) fn open(repo: &Path) -> Result<ReviewRow, String> {
    let repo = require_git_root(repo)?;
    if list(&repo)?.len() >= MAX_REVIEWS {
        return Err("too many open reviews".to_string());
    }
    let id = unique_id();
    let branch = branch_of(&id)?;
    let dir = repo.join(".mancer").join("worktrees");
    fs::create_dir_all(&dir).map_err(|_| "worktree directory cannot be created".to_string())?;
    let path = dir.join(&id);
    let status = host_git(&repo)
        .args(["worktree", "add", "-b", &branch])
        .arg(&path)
        .arg("HEAD")
        .status()
        .map_err(|_| "git worktree add failed".to_string())?;
    if !status.success() {
        return Err("git worktree add failed".to_string());
    }
    let head = head_sha(&repo)?;
    if let Err(error) = write_base(&repo, &id, &head) {
        let _ = remove_tree(&repo, &id);
        return Err(error);
    }
    Ok(ReviewRow {
        id,
        branch,
        path: path.display().to_string(),
        base_ref: head,
    })
}

pub fn list(repo: &Path) -> Result<Vec<ReviewRow>, String> {
    let repo = require_git_root(repo)?;
    let dir = repo.join(".mancer").join("worktrees");
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err("worktrees cannot be read".to_string()),
    };
    let mut rows = Vec::new();
    for entry in entries {
        let Ok(entry) = entry else {
            continue;
        };
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() {
            continue;
        }
        let Some(id) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if !safe_id(&id) || !entry.path().join(".git").exists() {
            continue;
        }
        rows.push(ReviewRow {
            branch: format!("mancer/{id}"),
            path: entry.path().display().to_string(),
            base_ref: read_base(&repo, &id),
            id,
        });
    }
    rows.sort_by(|left, right| left.id.cmp(&right.id));
    Ok(rows)
}

pub fn diff(repo: &Path, id: &str) -> Result<String, String> {
    let repo = require_git_root(repo)?;
    let branch = branch_of(id)?;
    let path = tree_path(&repo, id)?;
    if !path.join(".git").exists() {
        return Err("worktree is missing".to_string());
    }
    let recorded = read_base(&repo, id);
    let base = if recorded.is_empty() {
        "HEAD".to_string()
    } else {
        recorded
    };
    if !safe_rev(&base) {
        return Err("diff base is not a commit".to_string());
    }
    let range = format!("{base}..{branch}");
    let stat = git_text(&repo, &["diff", "--stat", &range])?;
    let patch = git_text(&repo, &["diff", &range])?;
    let mut text = if stat.is_empty() {
        patch
    } else {
        format!("{stat}\n{patch}")
    };
    if text.chars().count() > DIFF_CAP {
        text = text.chars().take(DIFF_CAP).collect();
        text.push_str("\n[truncated]");
    }
    Ok(text)
}

pub fn accept(repo: &Path, id: &str) -> Result<(), String> {
    let repo = require_git_root(repo)?;
    let branch = branch_of(id)?;
    commit_worktree_tree(&repo, id)?;
    let _ = tree_path(&repo, id)?;
    let status = host_git(&repo)
        .args([
            "-c",
            "commit.gpgsign=false",
            "merge",
            "--no-ff",
            "--no-edit",
            &branch,
        ])
        .status()
        .map_err(|_| "git merge failed".to_string())?;
    if !status.success() {
        return Err("git merge failed".to_string());
    }
    remove_tree(&repo, id)
}

pub fn toss(repo: &Path, id: &str) -> Result<(), String> {
    let repo = require_git_root(repo)?;
    let _ = branch_of(id)?;
    let _ = tree_path(&repo, id)?;
    archive_refs(&repo, id)?;
    remove_tree(&repo, id)
}

/// Put a tossed worktree back on disk at its archive ref.
pub(crate) fn mount(repo: &Path, id: &str) -> Result<PathBuf, String> {
    let repo = require_git_root(repo)?;
    if !safe_id(id) {
        return Err("unknown review".to_string());
    }
    let path = repo.join(".mancer").join("worktrees").join(id);
    if path.join(".git").exists() {
        return Err("the worktree is already mounted".to_string());
    }
    let branch_archive = format!("refs/mancer/archive/{id}-branch");
    let archive = format!("refs/mancer/archive/{id}");
    let source = if ref_sha(&repo, &branch_archive).is_some() {
        branch_archive
    } else if ref_sha(&repo, &archive).is_some() {
        archive
    } else {
        return Err("the thread has no archive".to_string());
    };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|_| "worktree directory cannot be created".to_string())?;
    }
    let branch = format!("mancer/{id}");
    let mut command = host_git(&repo);
    if ref_sha(&repo, &branch).is_some() {
        command.args(["worktree", "add"]).arg(&path).arg(&branch);
    } else {
        command
            .args(["worktree", "add", "-b", &branch])
            .arg(&path)
            .arg(&source);
    }
    let status = command
        .status()
        .map_err(|_| "git worktree add failed".to_string())?;
    if !status.success() {
        return Err("git worktree add failed".to_string());
    }
    Ok(path)
}

pub(crate) struct FreshCheckout {
    pub folder: PathBuf,
    pub review_id: String,
    pub repo: Option<PathBuf>,
    pub created: bool,
}

/// A new thread on a git root gets a worktree. A resume keeps the folder it was given.
pub(crate) fn folder_for_thread(
    thread_id: Option<&str>,
    folder: &Path,
) -> Result<FreshCheckout, String> {
    if thread_id.is_some_and(|id| !id.is_empty()) {
        return Ok(FreshCheckout {
            folder: folder.to_path_buf(),
            review_id: String::new(),
            repo: None,
            created: false,
        });
    }
    if let Some(id) = worktree_id(folder) {
        return Ok(FreshCheckout {
            folder: folder.to_path_buf(),
            review_id: id,
            repo: repo_of_worktree(folder),
            created: false,
        });
    }
    match open(folder) {
        Ok(row) => Ok(FreshCheckout {
            folder: PathBuf::from(row.path),
            review_id: row.id,
            repo: Some(folder.to_path_buf()),
            created: true,
        }),
        Err(error) if error == "workspace is not a git root" => Ok(FreshCheckout {
            folder: folder.to_path_buf(),
            review_id: String::new(),
            repo: None,
            created: false,
        }),
        Err(error) => Err(error),
    }
}

pub(crate) fn worktree_id(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    let parent = path.parent()?;
    if parent.file_name()? != "worktrees" {
        return None;
    }
    let dot = parent.parent()?;
    if dot.file_name()? != ".mancer" {
        return None;
    }
    safe_id(name).then(|| name.to_string())
}

pub(crate) fn safe_review_id(id: &str) -> bool {
    safe_id(id)
}

pub(crate) fn repo_of_worktree(path: &Path) -> Option<PathBuf> {
    let worktrees = path.parent()?;
    let dot = worktrees.parent()?;
    let repo = dot.parent()?;
    if worktrees.file_name()? == "worktrees" && dot.file_name()? == ".mancer" {
        Some(repo.to_path_buf())
    } else {
        None
    }
}

pub(crate) fn abandon(repo: &Path, id: &str) -> Result<(), String> {
    let repo = require_git_root(repo)?;
    remove_tree(&repo, id)
}

fn commit_worktree_tree(repo: &Path, id: &str) -> Result<(), String> {
    let path = tree_path(repo, id)?;
    let status = git_text(&path, &["status", "--porcelain"])?;
    if status.is_empty() {
        return Ok(());
    }
    let added = host_git(&path)
        .args(["add", "-A"])
        .status()
        .map_err(|_| "git add failed".to_string())?;
    if !added.success() {
        return Err("git add failed".to_string());
    }
    let cached = git_text(&path, &["diff", "--cached", "--name-only"])?;
    if cached.is_empty() {
        return Ok(());
    }
    let committed = host_git(&path)
        .args([
            "-c",
            "user.name=mancer",
            "-c",
            "user.email=mancer@localhost",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            "mancer: review",
        ])
        .status()
        .map_err(|_| "git commit failed".to_string())?;
    if committed.success() {
        Ok(())
    } else {
        Err("git commit failed".to_string())
    }
}

fn archive_refs(repo: &Path, id: &str) -> Result<(), String> {
    let log_ref = format!("refs/mancer/log/{id}");
    let archive = format!("refs/mancer/archive/{id}");
    let branch = format!("mancer/{id}");
    if let Some(sha) = ref_sha(repo, &log_ref) {
        update_ref(repo, &archive, &sha)?;
    } else if let Some(sha) = ref_sha(repo, &branch) {
        update_ref(repo, &archive, &sha)?;
    }
    if let Some(sha) = ref_sha(repo, &branch) {
        let base = read_base(repo, id);
        if !base.is_empty() && sha != base {
            update_ref(repo, &format!("refs/mancer/archive/{id}-branch"), &sha)?;
        }
    }
    Ok(())
}

fn ref_sha(repo: &Path, reference: &str) -> Option<String> {
    let text = git_text(repo, &["rev-parse", "--verify", reference]).ok()?;
    let text = text.trim().to_string();
    (!text.is_empty()).then_some(text)
}

fn update_ref(repo: &Path, reference: &str, sha: &str) -> Result<(), String> {
    let status = host_git(repo)
        .args(["update-ref", reference, sha])
        .status()
        .map_err(|_| "git update-ref failed".to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err("git update-ref failed".to_string())
    }
}

fn remove_tree(repo: &Path, id: &str) -> Result<(), String> {
    let branch = branch_of(id)?;
    let path = tree_path(repo, id)?;
    let status = host_git(repo)
        .args(["worktree", "remove", "--force"])
        .arg(&path)
        .status()
        .map_err(|_| "git worktree remove failed".to_string())?;
    if !status.success() {
        return Err("git worktree remove failed".to_string());
    }
    let deleted = host_git(repo)
        .args(["branch", "-D", &branch])
        .status()
        .map_err(|_| "git branch delete failed".to_string())?;
    if !deleted.success() {
        return Err("git branch delete failed".to_string());
    }
    let _ = fs::remove_file(
        repo.join(".mancer")
            .join("worktrees")
            .join(format!("{id}.base")),
    );
    Ok(())
}

fn require_git_root(repo: &Path) -> Result<PathBuf, String> {
    let output = host_git(repo)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .map_err(|_| "workspace is not a git root".to_string())?;
    if !output.status.success() {
        return Err("workspace is not a git root".to_string());
    }
    let reported = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
    let reported = fs::canonicalize(&reported).unwrap_or(reported);
    let wanted = fs::canonicalize(repo).map_err(|_| "workspace is not a git root".to_string())?;
    if reported != wanted {
        return Err("workspace is not a git root".to_string());
    }
    Ok(wanted)
}

fn tree_path(repo: &Path, id: &str) -> Result<PathBuf, String> {
    if !safe_id(id) {
        return Err("unknown review".to_string());
    }
    let path = repo.join(".mancer").join("worktrees").join(id);
    let path = path
        .canonicalize()
        .map_err(|_| "worktree is missing".to_string())?;
    let parent = path
        .parent()
        .ok_or_else(|| "worktree is missing".to_string())?;
    let expected = repo.join(".mancer").join("worktrees");
    let expected = expected.canonicalize().unwrap_or(expected);
    if parent != expected {
        return Err("worktree is missing".to_string());
    }
    Ok(path)
}

fn branch_of(id: &str) -> Result<String, String> {
    if !safe_id(id) {
        return Err("unknown review".to_string());
    }
    Ok(format!("mancer/{id}"))
}

fn safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
}

fn safe_rev(rev: &str) -> bool {
    !rev.is_empty()
        && !rev.starts_with('-')
        && !rev.contains("..")
        && rev
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.' | '/'))
}

fn read_base(repo: &Path, id: &str) -> String {
    fs::read_to_string(
        repo.join(".mancer")
            .join("worktrees")
            .join(format!("{id}.base")),
    )
    .unwrap_or_default()
    .trim()
    .to_string()
}

fn write_base(repo: &Path, id: &str, sha: &str) -> Result<(), String> {
    fs::write(
        repo.join(".mancer")
            .join("worktrees")
            .join(format!("{id}.base")),
        sha,
    )
    .map_err(|_| "worktree base cannot be saved".to_string())
}

fn head_sha(repo: &Path) -> Result<String, String> {
    let text = git_text(repo, &["rev-parse", "HEAD"])?;
    if text.is_empty() {
        return Err("git could not read HEAD".to_string());
    }
    Ok(text)
}

fn git_text(repo: &Path, args: &[&str]) -> Result<String, String> {
    let output = host_git(repo)
        .args(args)
        .output()
        .map_err(|_| "git failed".to_string())?;
    if !output.status.success() {
        return Err("git failed".to_string());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn host_git(repo: &Path) -> Command {
    let mut command = Command::new("git");
    command.arg("-C").arg(repo).args([
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "core.fsmonitor=false",
    ]);
    command
}

fn unique_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let tick = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{tick:x}{n:x}")
}

#[cfg(test)]
mod tests {
    use super::{MAX_REVIEWS, accept, diff, list, open, run, toss};

    fn git(dir: &std::path::Path, args: &[&str]) -> Result<(), String> {
        let status = std::process::Command::new("git")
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

    fn repo(branch: &str) -> Result<std::path::PathBuf, String> {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("mancer-review-{}-{branch}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).map_err(|error| error.to_string())?;
        git(&root, &["init", "-q", "-b", branch])?;
        git(&root, &["config", "user.email", "test@example.com"])?;
        git(&root, &["config", "user.name", "test"])?;
        git(
            &root,
            &[
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--allow-empty",
                "-m",
                "base",
            ],
        )?;
        std::fs::canonicalize(&root).map_err(|error| error.to_string())
    }

    fn commit_file(tree: &std::path::Path, name: &str, body: &str) -> Result<(), String> {
        std::fs::write(tree.join(name), body).map_err(|error| error.to_string())?;
        git(tree, &["add", name])?;
        git(
            tree,
            &["-c", "commit.gpgsign=false", "commit", "-m", "note"],
        )
    }

    #[test]
    fn a_tree_is_listed_and_a_long_diff_is_capped() -> Result<(), String> {
        let root = repo("dev")?;
        let row = open(&root)?;
        let listed = list(&root)?;
        if listed.len() != 1
            || listed[0].id != row.id
            || listed[0].branch != format!("mancer/{}", row.id)
        {
            return Err("list did not return the opened tree".to_string());
        }
        if listed[0].base_ref.is_empty() {
            return Err("base is empty".to_string());
        }
        let body = "a".repeat(5_000);
        commit_file(std::path::Path::new(&row.path), "note.txt", &body)?;
        let text = diff(&root, &row.id)?;
        if !text.ends_with("\n[truncated]") {
            return Err("diff was not capped".to_string());
        }
        if text.chars().count() > 4_096 + "\n[truncated]".chars().count() {
            return Err("diff is longer than the cap".to_string());
        }
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn accept_merges_into_main_and_removes_the_tree() -> Result<(), String> {
        let root = repo("main")?;
        let row = open(&root)?;
        commit_file(std::path::Path::new(&row.path), "note.txt", "hello")?;
        accept(&root, &row.id)?;
        let note =
            std::fs::read_to_string(root.join("note.txt")).map_err(|error| error.to_string())?;
        if note != "hello" {
            return Err(note);
        }
        if !list(&root)?.is_empty() || std::path::Path::new(&row.path).exists() {
            return Err("the tree is still present".to_string());
        }
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn toss_discards_an_unmerged_branch() -> Result<(), String> {
        let root = repo("main")?;
        let row = open(&root)?;
        commit_file(std::path::Path::new(&row.path), "note.txt", "discard-me")?;
        std::fs::write(
            std::path::Path::new(&row.path).join("dirty.txt"),
            "untracked",
        )
        .map_err(|error| error.to_string())?;
        toss(&root, &row.id)?;
        if std::path::Path::new(&row.path).exists() || !list(&root)?.is_empty() {
            return Err("the unmerged tree was not removed".to_string());
        }
        if root.join("note.txt").exists() {
            return Err("tossed commit appeared on main".to_string());
        }
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn run_open_returns_the_tree() -> Result<(), String> {
        let root = repo("main")?;
        let value = run(&root, super::ReviewOp::Open)?;
        let id = value.get("id").and_then(|item| item.as_str()).unwrap_or("");
        if id.is_empty() || !list(&root)?.iter().any(|row| row.id == id) {
            return Err("open did not return a listed tree".to_string());
        }
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn open_stops_at_the_review_cap() -> Result<(), String> {
        let root = repo("main")?;
        for _ in 0..MAX_REVIEWS {
            open(&root)?;
        }
        match open(&root) {
            Err(error) if error == "too many open reviews" => {}
            Err(error) => return Err(error),
            Ok(_) => return Err("the cap allowed another tree".to_string()),
        }
        if list(&root)?.len() != MAX_REVIEWS {
            return Err("the cap removed a tree".to_string());
        }
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn a_directory_that_is_not_the_git_root_is_refused() -> Result<(), String> {
        let root = repo("dev")?;
        let child = root.join("nested");
        std::fs::create_dir_all(&child).map_err(|error| error.to_string())?;
        match list(&child) {
            Err(error) if error == "workspace is not a git root" => {}
            Err(error) => return Err(error),
            Ok(_) => return Err("a nested directory was accepted".to_string()),
        }
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn a_fresh_git_thread_gets_a_worktree() -> Result<(), String> {
        let root = repo("main")?;
        let fresh = super::folder_for_thread(None, &root)?;
        let expected = root
            .join(".mancer")
            .join("worktrees")
            .join(&fresh.review_id);
        if fresh.review_id.is_empty() || fresh.folder != expected {
            return Err(fresh.folder.display().to_string());
        }
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn a_resume_keeps_the_saved_folder() -> Result<(), String> {
        let root = repo("main")?;
        let fresh = super::folder_for_thread(Some("t-1"), &root)?;
        if fresh.folder != root || !fresh.review_id.is_empty() || !super::list(&root)?.is_empty() {
            return Err("resume created a worktree".to_string());
        }
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn a_directory_without_git_stays_put() -> Result<(), String> {
        let dir = std::env::temp_dir().join(format!("mancer-nongit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
        let fresh = super::folder_for_thread(None, &dir)?;
        if fresh.folder != dir || !fresh.review_id.is_empty() {
            return Err("a plain directory was turned into a worktree".to_string());
        }
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }
}
