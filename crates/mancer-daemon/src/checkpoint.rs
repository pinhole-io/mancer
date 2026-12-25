//! File checkpoints for a daemon worktree.
//!
//! Commits land on `refs/mancer/log/<review_id>`. The branch `mancer/<id>` stays put.

use std::path::Path;
use std::process::Command;

use mancer_protocol::valid_git_sha;

use crate::review::{self, worktree_id};

const MAX_PATHS: usize = 64;

pub(crate) struct Capture {
    pub commit: String,
    pub paths: Vec<String>,
}

pub(crate) fn capture(
    worktree: &Path,
    review_id: &str,
    actor: &str,
) -> Result<Option<Capture>, String> {
    let Some(found) = worktree_id(worktree) else {
        return Ok(None);
    };
    if found != review_id || !review::safe_review_id(review_id) {
        return Err("the folder is not the thread worktree".to_string());
    }
    if !worktree.join(".git").exists() {
        return Err("worktree is missing".to_string());
    }
    git(worktree, &["add", "-A"])?;
    let staged = cached_paths(worktree)?;
    for path in &staged {
        if path_outside(path) {
            return Err("the path is outside the worktree".to_string());
        }
        if check_ignore(worktree, path)? {
            git(worktree, &["restore", "--staged", "--", path])?;
        }
    }
    if cached_paths(worktree)?.is_empty() {
        return Ok(None);
    }
    let paths = cached_paths(worktree)?;
    let tree = git_text(worktree, &["write-tree"])?;
    if !valid_git_sha(&tree) {
        return Err("git could not write the tree".to_string());
    }
    let parent = log_ref(worktree, review_id).or_else(|| head_sha(worktree));
    let mut args = vec!["commit-tree".to_string(), tree];
    if let Some(parent) = parent {
        if !valid_git_sha(&parent) {
            return Err("the checkpoint parent is not a commit".to_string());
        }
        args.push("-p".to_string());
        args.push(parent);
    }
    let message = format!("mancer checkpoint\n\nAgent: {actor}");
    args.push("-m".to_string());
    args.push(message);
    let sha = git_commit_tree(worktree, &args)?;
    if !valid_git_sha(&sha) {
        return Err("git could not write the checkpoint".to_string());
    }
    let reference = format!("refs/mancer/log/{review_id}");
    git(worktree, &["update-ref", &reference, &sha])?;
    Ok(Some(Capture {
        commit: sha,
        paths: paths.into_iter().take(MAX_PATHS).collect(),
    }))
}

pub(crate) fn restore(worktree: &Path, review_id: &str, sha: &str) -> Result<(), String> {
    let Some(found) = worktree_id(worktree) else {
        return Err("the folder is not the thread worktree".to_string());
    };
    if found != review_id || !valid_git_sha(sha) {
        return Err("the folder is not the thread worktree".to_string());
    }
    git(
        worktree,
        &["restore", "--source", sha, "--worktree", "--staged", ":/"],
    )?;
    let _ = git(worktree, &["clean", "-fd"]);
    Ok(())
}

fn log_ref(worktree: &Path, review_id: &str) -> Option<String> {
    let reference = format!("refs/mancer/log/{review_id}");
    let text = git_text(worktree, &["rev-parse", "--verify", &reference]).ok()?;
    valid_git_sha(&text).then_some(text)
}

fn head_sha(worktree: &Path) -> Option<String> {
    let text = git_text(worktree, &["rev-parse", "HEAD"]).ok()?;
    valid_git_sha(&text).then_some(text)
}

fn cached_paths(worktree: &Path) -> Result<Vec<String>, String> {
    let text = git_text(worktree, &["diff", "--cached", "--name-only", "-z"])?;
    Ok(text
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_string)
        .collect())
}

fn path_outside(path: &str) -> bool {
    path.starts_with('/') || path.contains("..")
}

fn check_ignore(worktree: &Path, path: &str) -> Result<bool, String> {
    let output = host(worktree)
        .args(["check-ignore", "-q", "--", path])
        .output()
        .map_err(|_| "git failed".to_string())?;
    Ok(output.status.success())
}

fn git_commit_tree(worktree: &Path, args: &[String]) -> Result<String, String> {
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let output = host(worktree)
        .args(&refs)
        .env("GIT_AUTHOR_NAME", "mancer")
        .env("GIT_AUTHOR_EMAIL", "mancer@localhost")
        .env("GIT_COMMITTER_NAME", "mancer")
        .env("GIT_COMMITTER_EMAIL", "mancer@localhost")
        .output()
        .map_err(|_| "git failed".to_string())?;
    if !output.status.success() {
        return Err("git could not write the checkpoint".to_string());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn git(worktree: &Path, args: &[&str]) -> Result<(), String> {
    let status = host(worktree)
        .args(args)
        .status()
        .map_err(|_| "git failed".to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err("git failed".to_string())
    }
}

fn git_text(worktree: &Path, args: &[&str]) -> Result<String, String> {
    let output = host(worktree)
        .args(args)
        .output()
        .map_err(|_| "git failed".to_string())?;
    if !output.status.success() {
        return Err("git failed".to_string());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn host(worktree: &Path) -> Command {
    let mut command = Command::new("git");
    command.arg("-C").arg(worktree).args([
        "-c",
        "commit.gpgsign=false",
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "core.fsmonitor=false",
    ]);
    command
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    use mancer_protocol::Decision;

    use super::*;
    use crate::agents::{Decide, Roster, remember_saved};
    use crate::review::{self, accept, toss};
    use crate::thread_index::StoredThread;
    use crate::thread_ops::{self, ThreadOp};

    fn git_ok(dir: &Path, args: &[&str]) -> Result<(), String> {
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
        crate::worktree::isolate();
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("mancer-checkpoint-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).map_err(|error| error.to_string())?;
        git_ok(&root, &["init", "-q", "-b", "main"])?;
        git_ok(&root, &["config", "user.email", "test@example.com"])?;
        git_ok(&root, &["config", "user.name", "test"])?;
        git_ok(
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

    fn names(worktree: &Path, sha: &str) -> Result<String, String> {
        git_text(worktree, &["ls-tree", "-r", "--name-only", sha])
    }

    fn roster(dir: &Path) -> Mutex<Roster> {
        let decide: Decide = Arc::new(|_, _, _, _| Decision::Deny);
        Mutex::new(Roster::pending(
            Vec::new(),
            false,
            Some(dir.to_path_buf()),
            dir.to_path_buf(),
            decide,
            Arc::new(|_, _, _, _| mancer_protocol::QuestionAnswer::Cancel),
            None,
        ))
    }

    fn save_thread(roster: &Mutex<Roster>, folder: &Path, review_id: &str) {
        remember_saved(
            roster,
            StoredThread {
                agent: "harn".to_string(),
                id: "t1".to_string(),
                preview: String::new(),
                updated_at: String::new(),
                folder: folder.display().to_string(),
                review_id: review_id.to_string(),
                lines: Vec::new(),
            },
        );
    }

    #[test]
    fn an_ignored_file_is_absent_from_the_checkpoint() -> Result<(), String> {
        let root = repo()?;
        let row = review::open(&root)?;
        let tree = PathBuf::from(&row.path);
        std::fs::write(tree.join(".gitignore"), "secret.env\n")
            .map_err(|error| error.to_string())?;
        std::fs::write(tree.join("keep.txt"), "yes").map_err(|error| error.to_string())?;
        std::fs::write(tree.join("secret.env"), "no").map_err(|error| error.to_string())?;
        let captured = capture(&tree, &row.id, "harn")?.ok_or("missing checkpoint")?;
        let listed = names(&tree, &captured.commit)?;
        if !listed.contains("keep.txt") || listed.contains("secret.env") {
            return Err(listed);
        }
        let branch = git_text(&tree, &["rev-parse", "HEAD"])?;
        if branch.trim() != row.base_ref.trim() {
            return Err("the branch moved".to_string());
        }
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn rewind_restores_the_earlier_tree() -> Result<(), String> {
        let root = repo()?;
        let row = review::open(&root)?;
        let tree = PathBuf::from(&row.path);
        let state = tempfile::tempdir().map_err(|error| error.to_string())?;
        let threads = roster(state.path());
        save_thread(&threads, &tree, &row.id);
        let log = crate::agents::logs(&threads);
        std::fs::write(tree.join("a.txt"), "a").map_err(|error| error.to_string())?;
        let first = capture(&tree, &row.id, "harn")?.ok_or("first")?;
        thread_ops::record_capture(&log, "harn", "t1", &first)?;
        let first_seq = log
            .tail("harn", "t1", 20)?
            .records
            .iter()
            .map(|record| record.seq)
            .max()
            .ok_or_else(|| "missing seq".to_string())?;
        std::fs::write(tree.join("b.txt"), "b").map_err(|error| error.to_string())?;
        let second = capture(&tree, &row.id, "harn")?.ok_or("second")?;
        thread_ops::record_capture(&log, "harn", "t1", &second)?;
        thread_ops::run(
            &threads,
            false,
            ThreadOp::Rewind {
                agent: "harn".to_string(),
                id: "t1".to_string(),
                seq: first_seq,
            },
        )?;
        if tree.join("b.txt").exists() || !tree.join("a.txt").is_file() {
            return Err("rewind left the later file".to_string());
        }
        let kept = log.tail("harn", "t1", 20)?;
        if kept.records.iter().any(|record| record.seq > first_seq) {
            return Err("rewind kept a later record".to_string());
        }
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn a_comment_does_not_move_head() -> Result<(), String> {
        let root = repo()?;
        let row = review::open(&root)?;
        let tree = PathBuf::from(&row.path);
        let before = git_text(&tree, &["rev-parse", "HEAD"])?;
        let _ = row;
        let state = tempfile::tempdir().map_err(|error| error.to_string())?;
        let threads = roster(state.path());
        let value = thread_ops::run(
            &threads,
            false,
            ThreadOp::Comment {
                agent: "harn".to_string(),
                id: "t1".to_string(),
                parent: 0,
                text: "a note".to_string(),
            },
        )?;
        if value.get("kind").and_then(|kind| kind.as_str()) != Some("comment") {
            return Err(value.to_string());
        }
        let after = git_text(&tree, &["rev-parse", "HEAD"])?;
        if before != after {
            return Err("head moved".to_string());
        }
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn accept_leaves_the_checkpoint_off_the_branch() -> Result<(), String> {
        let root = repo()?;
        let row = review::open(&root)?;
        let tree = PathBuf::from(&row.path);
        std::fs::write(tree.join("note.txt"), "hello").map_err(|error| error.to_string())?;
        let captured = capture(&tree, &row.id, "cursor")?.ok_or("checkpoint")?;
        match accept(&root, &row.id) {
            Err(error) if error == "origin is missing" => {}
            Err(error) => return Err(error),
            Ok(()) => return Err("accept merged without origin".to_string()),
        }
        if root.join("note.txt").exists() {
            return Err("accept wrote the note onto main".to_string());
        }
        let subjects = git_text(&root, &["log", "--format=%s"])?;
        if subjects.contains("mancer checkpoint") || subjects.contains("mancer: review") {
            return Err(subjects);
        }
        let _ = captured;
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn toss_keeps_the_archive_ref() -> Result<(), String> {
        let root = repo()?;
        let row = review::open(&root)?;
        let tree = PathBuf::from(&row.path);
        std::fs::write(tree.join("note.txt"), "later").map_err(|error| error.to_string())?;
        let captured = capture(&tree, &row.id, "harn")?.ok_or("checkpoint")?;
        let state = tempfile::tempdir().map_err(|error| error.to_string())?;
        let threads = roster(state.path());
        save_thread(&threads, &tree, &row.id);
        let log = crate::agents::logs(&threads);
        thread_ops::record_capture(&log, "harn", "t1", &captured)?;
        toss(&root, &row.id)?;
        thread_ops::archive_for_review(&threads, &row.id);
        let reference = format!("refs/mancer/archive/{}", row.id);
        let archived = git_text(&root, &["rev-parse", &reference])?;
        if archived != captured.commit {
            return Err(archived);
        }
        let moved = state.path().join("archive").join("harn").join("t1.jsonl");
        let live = state.path().join("logs").join("harn").join("t1.jsonl");
        if !moved.is_file() || live.exists() {
            return Err("the thread log was not archived".to_string());
        }
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn an_old_worktree_path_still_rewinds() -> Result<(), String> {
        let root = repo()?;
        let tree = root.join(".mancer").join("worktrees").join("legacy01");
        std::fs::create_dir_all(tree.parent().unwrap_or_else(|| panic!("missing value")))
            .map_err(|error| error.to_string())?;
        git_ok(
            &root,
            &[
                "worktree",
                "add",
                "-b",
                "mancer/legacy01",
                tree.to_str().unwrap_or("."),
                "HEAD",
            ],
        )?;
        let state = tempfile::tempdir().map_err(|error| error.to_string())?;
        let threads = roster(state.path());
        save_thread(&threads, &tree, "legacy01");
        let log = crate::agents::logs(&threads);
        std::fs::write(tree.join("a.txt"), "a").map_err(|error| error.to_string())?;
        let first = capture(&tree, "legacy01", "harn")?.ok_or("first")?;
        thread_ops::record_capture(&log, "harn", "t1", &first)?;
        let first_seq = log
            .tail("harn", "t1", 20)?
            .records
            .iter()
            .map(|record| record.seq)
            .max()
            .ok_or_else(|| "missing seq".to_string())?;
        std::fs::write(tree.join("b.txt"), "b").map_err(|error| error.to_string())?;
        let second = capture(&tree, "legacy01", "harn")?.ok_or("second")?;
        thread_ops::record_capture(&log, "harn", "t1", &second)?;
        thread_ops::run(
            &threads,
            false,
            ThreadOp::Rewind {
                agent: "harn".to_string(),
                id: "t1".to_string(),
                seq: first_seq,
            },
        )?;
        if tree.join("b.txt").exists() || !tree.join("a.txt").is_file() {
            return Err("rewind left the later file".to_string());
        }
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }
}
