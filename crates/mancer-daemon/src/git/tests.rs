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
