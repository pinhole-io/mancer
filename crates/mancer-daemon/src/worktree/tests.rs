use std::os::unix::fs::PermissionsExt;
use std::process::Command;

use super::*;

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

fn repo(branch: &str) -> Result<PathBuf, String> {
    isolate();
    static N: AtomicU64 = AtomicU64::new(1);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
        "mancer-wt-repo-{}-{branch}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).map_err(|error| error.to_string())?;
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
            "-q",
            "-m",
            "base",
        ],
    )?;
    fs::canonicalize(&root).map_err(|error| error.to_string())
}

#[test]
fn a_branch_prompt_creates_an_external_tree() -> Result<(), String> {
    let root = repo("main")?;
    let row = create_prompt(&root, "Add search", "", false, &[])?;
    if !row.branch.starts_with("mancer/add-search") {
        return Err(row.branch);
    }
    if row.path.contains("/.mancer/worktrees/") {
        return Err(row.path);
    }
    if !Path::new(&row.path).join(".git").exists() {
        return Err("missing worktree".to_string());
    }
    let _ = fs::remove_dir_all(&root);
    Ok(())
}

#[test]
fn folder_mode_keeps_the_project_folder() -> Result<(), String> {
    let root = repo("main")?;
    let plan = WorkspacePlan {
        mode: "folder".to_string(),
        base: String::new(),
        start_from_origin: false,
        branch: String::new(),
        repos: Vec::new(),
        prompt: String::new(),
    };
    let fresh = prepare(None, &root, Some(&plan))?;
    if fresh.folder != root || fresh.created {
        return Err(fresh.folder.display().to_string());
    }
    let _ = fs::remove_dir_all(&root);
    Ok(())
}

#[test]
fn checkout_refuses_the_checked_out_branch() -> Result<(), String> {
    let root = repo("main")?;
    match checkout_branch(&root, "main") {
        Err(error) if error == "the branch is checked out in the project folder" => {}
        Err(error) => return Err(error),
        Ok(_) => return Err("checked out branch was accepted".to_string()),
    }
    let _ = fs::remove_dir_all(&root);
    Ok(())
}

#[test]
fn attach_reuses_the_tree() -> Result<(), String> {
    let root = repo("main")?;
    let row = create_prompt(&root, "Add search", "", false, &[])?;
    let again = attach_branch(&root, &row.branch)?;
    if again.path != row.path || again.id != row.id {
        return Err("attach created another tree".to_string());
    }
    let _ = fs::remove_dir_all(&root);
    Ok(())
}

#[test]
fn start_from_origin_uses_the_fetched_tip() -> Result<(), String> {
    let root = repo("main")?;
    let bare = fs::canonicalize(root.parent().unwrap_or_else(|| panic!("missing value")))
        .map_err(|error| error.to_string())?
        .join(format!("origin-{}-{}.git", std::process::id(), unique_id()));
    let status = Command::new("git")
        .args(["init", "--bare", "-q"])
        .arg(&bare)
        .status()
        .map_err(|error| error.to_string())?;
    if !status.success() {
        return Err("bare origin failed".to_string());
    }
    git(
        &root,
        &["remote", "add", "origin", bare.to_str().unwrap_or(".")],
    )?;
    git(&root, &["push", "-q", "origin", "HEAD"])?;
    fs::write(root.join("next.txt"), "next").map_err(|error| error.to_string())?;
    git(&root, &["add", "next.txt"])?;
    git(
        &root,
        &["-c", "commit.gpgsign=false", "commit", "-q", "-m", "next"],
    )?;
    git(&root, &["push", "-q", "origin", "HEAD"])?;
    git(&root, &["reset", "--hard", "HEAD~1"])?;
    let row = create_prompt(&root, "From remote", "main", true, &[])?;
    let tip = git::git_text(
        Path::new(&row.path),
        &["rev-parse", "HEAD"],
        git::local_wait(),
    )?;
    let origin = git::git_text(&root, &["rev-parse", "origin/main"], git::local_wait())?;
    if tip.trim() != origin.trim() {
        return Err(format!("{tip} != {origin}"));
    }
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&bare);
    Ok(())
}

#[test]
fn two_repos_link_a_shared_file() -> Result<(), String> {
    isolate();
    static N: AtomicU64 = AtomicU64::new(1);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let project = std::env::temp_dir().join(format!("mancer-multi-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&project);
    fs::create_dir_all(project.join("api")).map_err(|error| error.to_string())?;
    fs::create_dir_all(project.join("web")).map_err(|error| error.to_string())?;
    fs::write(project.join("README"), "shared").map_err(|error| error.to_string())?;
    for name in ["api", "web"] {
        let dir = project.join(name);
        git(&dir, &["init", "-q", "-b", "main"])?;
        git(&dir, &["config", "user.email", "test@example.com"])?;
        git(&dir, &["config", "user.name", "test"])?;
        git(
            &dir,
            &[
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--allow-empty",
                "-q",
                "-m",
                "base",
            ],
        )?;
    }
    let row = create_prompt(
        &project,
        "Split",
        "",
        false,
        &["api".to_string(), "web".to_string()],
    )?;
    let layout = PathBuf::from(&row.path);
    if !layout.join("api").join(".git").exists() || !layout.join("web").join(".git").exists() {
        return Err(layout.display().to_string());
    }
    let linked = fs::read_to_string(layout.join("README")).map_err(|error| error.to_string())?;
    if linked != "shared" {
        return Err(linked);
    }
    let _ = fs::remove_dir_all(&project);
    Ok(())
}

#[test]
fn a_project_script_stays_off_without_permission() -> Result<(), String> {
    let root = repo("main")?;
    let dot = root.join(".mancer");
    fs::create_dir_all(&dot).map_err(|error| error.to_string())?;
    let marker = root.join("ran.txt");
    fs::write(
        dot.join("worktree.lua"),
        format!(
            "mancer.worktrees({{ on_create = {{ \"touch\", \"{}\" }} }})\n",
            marker.display()
        ),
    )
    .map_err(|error| error.to_string())?;
    set_settings(WorktreeConfig {
        allow_project_scripts: false,
        ..WorktreeConfig::default()
    });
    let _ = create_prompt(&root, "Script", "", false, &[])?;
    if marker.exists() {
        return Err("project script ran".to_string());
    }
    let _ = fs::remove_dir_all(&root);
    Ok(())
}

#[test]
fn accept_pushes_and_does_not_merge() -> Result<(), String> {
    let root = repo("main")?;
    let bare = root
        .parent()
        .unwrap_or_else(|| panic!("missing value"))
        .join(format!(
            "pr-origin-{}-{}.git",
            std::process::id(),
            unique_id()
        ));
    let status = Command::new("git")
        .args(["init", "--bare", "-q"])
        .arg(&bare)
        .status()
        .map_err(|error| error.to_string())?;
    if !status.success() {
        return Err("bare origin failed".to_string());
    }
    git(
        &root,
        &["remote", "add", "origin", bare.to_str().unwrap_or(".")],
    )?;
    git(&root, &["push", "-q", "-u", "origin", "HEAD"])?;
    let row = create_prompt(&root, "Open pr", "", false, &[])?;
    fs::write(Path::new(&row.path).join("note.txt"), "hello").map_err(|error| error.to_string())?;
    git(Path::new(&row.path), &["add", "note.txt"])?;
    git(
        Path::new(&row.path),
        &["-c", "commit.gpgsign=false", "commit", "-q", "-m", "note"],
    )?;
    let bin =
        std::env::temp_dir().join(format!("mancer-gh-{}-{}", std::process::id(), unique_id()));
    fs::create_dir_all(&bin).map_err(|error| error.to_string())?;
    let gh = bin.join("gh");
    let args = bin.join("args.txt");
    fs::write(
        &gh,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" > '{}'\necho https://example.test/pr/1\n",
            args.display()
        ),
    )
    .map_err(|error| error.to_string())?;
    fs::set_permissions(&gh, fs::Permissions::from_mode(0o755))
        .map_err(|error| error.to_string())?;
    set_gh_for_test(gh);
    let url = open_pr(&root, &row.id)?;
    if url != "https://example.test/pr/1" {
        return Err(url);
    }
    if root.join("note.txt").exists() {
        return Err("accept merged into main".to_string());
    }
    let recorded = fs::read_to_string(&args).map_err(|error| error.to_string())?;
    if !recorded.contains("pr create") {
        return Err(recorded);
    }
    let pushed = git::git_text(&root, &["rev-parse", &row.branch], git::local_wait())?;
    if pushed.trim().is_empty() {
        return Err("push did not publish the branch".to_string());
    }
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&bare);
    Ok(())
}

#[test]
fn cleanup_removes_an_idle_tree_and_keeps_a_busy_one() -> Result<(), String> {
    let root = repo("main")?;
    let idle = create_prompt(&root, "Idle task", "", false, &[])?;
    let busy = create_prompt(&root, "Busy task", "", false, &[])?;
    {
        let mut file = load();
        for row in &mut file.records {
            if row.id == idle.id {
                row.last_active = 1;
                row.threads.clear();
            }
            if row.id == busy.id {
                row.last_active = 1;
                row.threads = vec!["harn/t-busy".to_string()];
            }
        }
        save(&file)?;
    }
    set_settings(WorktreeConfig {
        idle_days: 1,
        keep_dirty: true,
        ..WorktreeConfig::default()
    });
    let removed = cleanup(|key| key == "harn/t-busy")?;
    if removed != 1 || Path::new(&idle.path).exists() || !Path::new(&busy.path).exists() {
        return Err(format!("removed {removed}"));
    }
    fs::write(Path::new(&busy.path).join("dirty.txt"), "x").map_err(|error| error.to_string())?;
    let kept = cleanup(|_| false)?;
    if kept != 0 || !Path::new(&busy.path).exists() {
        return Err("dirty tree was removed".to_string());
    }
    let _ = fs::remove_dir_all(&root);
    Ok(())
}

#[test]
fn the_ceiling_rejects_another_tree() -> Result<(), String> {
    let root = repo("main")?;
    let mut file = load();
    for n in 0..SAFETY_CEILING {
        let path = root.join(format!("fake-{n}"));
        fs::create_dir_all(path.join(".git")).map_err(|error| error.to_string())?;
        file.records.push(Record {
            id: format!("id{n}"),
            repo: root.display().to_string(),
            path: path.display().to_string(),
            branch: format!("mancer/id{n}"),
            base_ref: "abc".to_string(),
            repos: Vec::new(),
            threads: Vec::new(),
            last_active: 1,
            pr_url: String::new(),
            settled_at: 0,
        });
    }
    save(&file)?;
    match create_prompt(&root, "One more", "", false, &[]) {
        Err(error) if error == "too many open reviews" => {}
        Err(error) => return Err(error),
        Ok(_) => return Err("the ceiling allowed another tree".to_string()),
    }
    let _ = fs::remove_dir_all(&root);
    Ok(())
}
