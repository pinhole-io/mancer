use super::{accept, diff, list, open, run, toss};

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
    crate::worktree::isolate();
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
    if listed.len() != 1 || listed[0].id != row.id || !listed[0].branch.starts_with("mancer/") {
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
fn accept_does_not_merge_without_origin() -> Result<(), String> {
    let root = repo("main")?;
    let row = open(&root)?;
    commit_file(std::path::Path::new(&row.path), "note.txt", "hello")?;
    match accept(&root, &row.id) {
        Err(error) if error == "origin is missing" => {}
        Err(error) => return Err(error),
        Ok(()) => return Err("accept merged without origin".to_string()),
    }
    if root.join("note.txt").exists() {
        return Err("accept wrote the note onto main".to_string());
    }
    if !std::path::Path::new(&row.path).exists() {
        return Err("accept removed the tree".to_string());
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
fn the_safety_ceiling_is_128() {
    if crate::worktree::SAFETY_CEILING != 128 {
        panic!("{}", crate::worktree::SAFETY_CEILING);
    }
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
fn a_fresh_git_thread_stays_in_the_project_folder() -> Result<(), String> {
    let root = repo("main")?;
    let fresh = super::folder_for_thread(None, &root)?;
    if fresh.folder != root || !fresh.review_id.is_empty() || fresh.created {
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
