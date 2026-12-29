use super::branch::{fnv, parent_dir};
use super::repo::{RepoPick, now_secs, unique_id};
use super::*;

pub(super) fn layout_trees(
    project: &Path,
    repos: &[RepoPick],
    branch: &str,
    start: &str,
    prefix: &str,
) -> Result<PathBuf, String> {
    let anchor = &repos[0].path;
    let layout = tree_dir(anchor, branch, prefix)?;
    fs::create_dir_all(&layout).map_err(|_| "worktree directory cannot be created".to_string())?;
    for repo in repos {
        let name = if repo.key.is_empty() {
            repo.name.clone()
        } else {
            repo.key.clone()
        };
        let dest = layout.join(&name);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)
                .map_err(|_| "worktree directory cannot be created".to_string())?;
        }
        add_worktree(&repo.path, &dest, Some(branch), start)?;
    }
    link_shared(project, &layout, repos)?;
    Ok(layout)
}

pub(super) fn link_shared(project: &Path, layout: &Path, repos: &[RepoPick]) -> Result<(), String> {
    let project = fs::canonicalize(project).unwrap_or_else(|_| project.to_path_buf());
    let entries = match fs::read_dir(&project) {
        Ok(entries) => entries,
        Err(_) => return Ok(()),
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(text) = name.to_str() else {
            continue;
        };
        if text == ".git" || text == ".mancer" {
            continue;
        }
        let src = entry.path();
        let canon = fs::canonicalize(&src).unwrap_or(src.clone());
        if !canon.starts_with(&project) {
            return Err("the path leaves the project".to_string());
        }
        if repos
            .iter()
            .any(|repo| canon == repo.path || canon.starts_with(&repo.path))
        {
            continue;
        }
        let dest = layout.join(text);
        if dest.exists() {
            continue;
        }
        std::os::unix::fs::symlink(&canon, &dest)
            .map_err(|_| "worktree directory cannot be created".to_string())?;
    }
    Ok(())
}

pub(super) fn add_worktree(
    repo: &Path,
    path: &Path,
    new_branch: Option<&str>,
    start: &str,
) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|_| "worktree directory cannot be created".to_string())?;
    }
    let mut args = vec!["worktree".to_string(), "add".to_string()];
    if let Some(branch) = new_branch {
        args.push("-b".to_string());
        args.push(branch.to_string());
    }
    args.push(path.display().to_string());
    args.push(start.to_string());
    git::git_ok(repo, &args, git::network_wait())
}

pub(super) fn finish_setup(
    repo: &Path,
    folder: &Path,
    config: &WorktreeConfig,
) -> Result<(), String> {
    if config.submodules != "skip" {
        let _ = git::git_ok(
            folder,
            &[
                "submodule".to_string(),
                "update".to_string(),
                "--init".to_string(),
            ],
            git::network_wait(),
        );
    }
    run_argv(&config.on_create, folder)?;
    if config.allow_project_scripts {
        run_argv(&project_script(repo), folder)?;
    }
    Ok(())
}

pub(super) fn run_argv(argv: &[String], cwd: &Path) -> Result<(), String> {
    if argv.is_empty() {
        return Ok(());
    }
    let mut command = Command::new(&argv[0]);
    command
        .args(&argv[1..])
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = command
        .spawn()
        .map_err(|_| "setup command failed".to_string())?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(_)) => return Err("setup command failed".to_string()),
            Ok(None) if started.elapsed() > SETUP_WAIT => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("setup command timed out".to_string());
            }
            Ok(None) => thread::sleep(Duration::from_millis(30)),
            Err(_) => return Err("setup command failed".to_string()),
        }
    }
}

pub(super) fn project_script(repo: &Path) -> Vec<String> {
    let text = fs::read_to_string(repo.join(".mancer").join("worktree.lua")).unwrap_or_default();
    let Some(start) = text.find("on_create") else {
        return Vec::new();
    };
    let Some(open) = text[start..].find('{') else {
        return Vec::new();
    };
    let rest = &text[start + open + 1..];
    let Some(close) = rest.find('}') else {
        return Vec::new();
    };
    rest[..close]
        .split(',')
        .filter_map(|part| {
            let part = part.trim().trim_matches('"').trim();
            (!part.is_empty()).then(|| part.to_string())
        })
        .collect()
}

pub(super) fn project_prefix(repo: &Path, fallback: &str) -> String {
    let text = fs::read_to_string(repo.join(".mancer").join("worktree.lua")).unwrap_or_default();
    for line in text.lines() {
        let line = line.trim();
        if let Some(value) = line.strip_prefix("prefix") {
            let value = value
                .trim()
                .trim_start_matches('=')
                .trim()
                .trim_matches('"');
            if valid_prefix(value) {
                return value.to_string();
            }
        }
    }
    if valid_prefix(fallback) {
        fallback.to_string()
    } else {
        "mancer".to_string()
    }
}

pub(super) fn valid_prefix(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 32
        && text
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
}

pub(super) fn ensure_room(repo: &Path) -> Result<(), String> {
    let live = rows_for(repo).len() + crate::review::legacy_count(repo);
    if live >= SAFETY_CEILING {
        return Err("too many open reviews".to_string());
    }
    Ok(())
}

pub(super) fn save_new(
    repo: &Path,
    path: &Path,
    branch: &str,
    base: &str,
    repos: &[String],
) -> Result<ReviewRow, String> {
    let id = unique_id();
    let record = Record {
        id: id.clone(),
        repo: repo.display().to_string(),
        path: path.display().to_string(),
        branch: branch.to_string(),
        base_ref: base.to_string(),
        repos: repos.to_vec(),
        threads: Vec::new(),
        last_active: now_secs(),
        pr_url: String::new(),
        settled_at: 0,
    };
    let row = row_to_review(&record);
    let mut file = load();
    file.records.push(record);
    save(&file)?;
    Ok(row)
}

pub(crate) fn remember_thread(id: &str, agent: &str, thread_id: &str) {
    let key = format!("{agent}/{thread_id}");
    let mut file = load();
    if let Some(row) = file.records.iter_mut().find(|row| row.id == id) {
        if !row.threads.iter().any(|thread| thread == &key) {
            row.threads.push(key);
        }
        row.last_active = now_secs();
    }
    let _ = save(&file);
}

pub(super) fn tree_dir(repo: &Path, branch: &str, prefix: &str) -> Result<PathBuf, String> {
    let parent = parent_dir()?;
    if !parent.is_absolute() || parent.parent().is_none() || parent == Path::new("/") {
        return Err("the worktree location must be an absolute folder".to_string());
    }
    let name = repo
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("repo");
    let common = git::git_text(repo, &["rev-parse", "--git-common-dir"], git::local_wait())
        .unwrap_or_default();
    let identity = format!("{}\0{branch}", common.trim());
    let hash = format!("{:016x}", fnv(&identity));
    let mut label = String::new();
    let source = branch.replace('/', "-");
    for ch in source.chars() {
        if label.len() + ch.len_utf8() > 23 {
            break;
        }
        label.push(ch);
    }
    if label.is_empty() {
        label = prefix.to_string();
    }
    let dir = parent.join(name);
    fs::create_dir_all(&dir).map_err(|_| "worktree directory cannot be created".to_string())?;
    let base = dir.join(format!("{label}-{hash}"));
    let mut path = base.clone();
    let mut suffix = 2u32;
    while path.exists() {
        path = PathBuf::from(format!("{}-{suffix}", base.display()));
        suffix += 1;
        if suffix > 100 {
            return Err("worktree directory cannot be created".to_string());
        }
    }
    Ok(path)
}
