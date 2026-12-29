use super::repo::select_repos;
use super::tree::{layout_trees, project_prefix};
use super::*;

pub(super) fn create_branch(
    repo: &Path,
    prompt: &str,
    base: &str,
    start_from_origin: bool,
    repos: &[String],
    config: &WorktreeConfig,
) -> Result<ReviewRow, String> {
    let project = fs::canonicalize(repo).unwrap_or_else(|_| repo.to_path_buf());
    let selected = select_repos(&project, repos)?;
    if selected.is_empty() {
        return Err("no repository is selected".to_string());
    }
    let primary = &selected[0];
    ensure_room(&primary.path)?;
    let prefix = project_prefix(&primary.path, &config.prefix);
    let branch = unique_branch(&primary.path, &prefix, &slug(prompt))?;
    let start = start_point(&primary.path, base, start_from_origin)?;
    let base_sha = rev_parse(&primary.path, &start)?;
    let folder = if selected.len() == 1 {
        let path = tree_dir(&primary.path, &branch, &prefix)?;
        add_worktree(&primary.path, &path, Some(&branch), &start)?;
        path
    } else {
        layout_trees(&project, &selected, &branch, &start, &prefix)?
    };
    let keys: Vec<String> = selected.iter().map(|repo| repo.key.clone()).collect();
    let row = save_new(&primary.path, &folder, &branch, &base_sha, &keys)?;
    finish_setup(&primary.path, &folder, config)?;
    Ok(row)
}

pub(super) fn find_branch(repo: &Path, branch: &str) -> Option<Record> {
    let key = repo.display().to_string();
    load()
        .records
        .into_iter()
        .find(|row| row.repo == key && row.branch == branch)
}

pub(super) fn record_of(repo: &Path, id: &str) -> Option<Record> {
    let key = repo.display().to_string();
    load()
        .records
        .into_iter()
        .find(|row| row.repo == key && row.id == id)
}

pub(super) fn row_to_review(row: &Record) -> ReviewRow {
    ReviewRow {
        id: row.id.clone(),
        branch: row.branch.clone(),
        path: row.path.clone(),
        base_ref: row.base_ref.clone(),
        repos: row.repos.clone(),
        pr_url: row.pr_url.clone(),
    }
}

pub(super) fn stay(folder: &Path) -> FreshCheckout {
    FreshCheckout {
        folder: folder.to_path_buf(),
        review_id: String::new(),
        repo: None,
        created: false,
        pending: None,
    }
}

pub(super) fn created(repo: &Path, row: ReviewRow) -> FreshCheckout {
    FreshCheckout {
        folder: PathBuf::from(&row.path),
        review_id: row.id,
        repo: Some(repo.to_path_buf()),
        created: true,
        pending: None,
    }
}

pub(super) fn unique_branch(repo: &Path, prefix: &str, slug: &str) -> Result<String, String> {
    let mut name = format!("{prefix}/{slug}");
    if !valid_git_ref(&name) {
        return Err("invalid branch".to_string());
    }
    let mut n = 2u32;
    while ref_exists(repo, &name) {
        name = format!("{prefix}/{slug}-{n}");
        n += 1;
        if n > 50 || !valid_git_ref(&name) {
            return Err("invalid branch".to_string());
        }
    }
    Ok(name)
}

pub(super) fn slug(prompt: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for ch in prompt.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
        if out.len() >= 40 {
            break;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        "task".to_string()
    } else {
        out
    }
}

pub(super) fn start_point(repo: &Path, base: &str, from_origin: bool) -> Result<String, String> {
    if base.is_empty() {
        return Ok("HEAD".to_string());
    }
    if !valid_git_ref(base) {
        return Err("invalid branch".to_string());
    }
    if from_origin {
        git::git_ok(
            repo,
            &["fetch".to_string(), "origin".to_string(), base.to_string()],
            git::network_wait(),
        )
        .map_err(|error| redact(&error))?;
        let remote = format!("origin/{base}");
        if !valid_git_ref(&remote) {
            return Err("invalid branch".to_string());
        }
        return Ok(remote);
    }
    Ok(base.to_string())
}

pub(super) fn parent_dir() -> Result<PathBuf, String> {
    if let Some(path) = LOCAL.with(|slot| slot.borrow().parent.clone()) {
        return Ok(path);
    }
    let configured = settings().dir;
    if !configured.is_empty() {
        let path = PathBuf::from(&configured);
        if !path.is_absolute() || path.parent().is_none() || path == Path::new("/") {
            return Err("the worktree location must be an absolute folder".to_string());
        }
        return Ok(path);
    }
    Ok(home_dir().join("worktrees"))
}

pub(super) fn registry_path() -> PathBuf {
    if let Some(path) = LOCAL.with(|slot| slot.borrow().registry.clone()) {
        return path;
    }
    home_dir().join("worktrees.json")
}

pub(super) fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".mancer")
}

pub(super) fn load() -> RegistryFile {
    let path = registry_path();
    let Ok(text) = fs::read_to_string(&path) else {
        return RegistryFile::default();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

pub(super) fn save(file: &RegistryFile) -> Result<(), String> {
    let path = registry_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|_| "worktree directory cannot be created".to_string())?;
    }
    let text =
        serde_json::to_string(file).map_err(|_| "worktree base cannot be saved".to_string())?;
    fs::write(&path, text).map_err(|_| "worktree base cannot be saved".to_string())?;
    let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    Ok(())
}

pub(super) fn gh_program() -> PathBuf {
    LOCAL
        .with(|slot| slot.borrow().gh.clone())
        .unwrap_or_else(|| PathBuf::from("gh"))
}

#[cfg(test)]
pub(crate) fn set_gh_for_test(path: PathBuf) {
    LOCAL.with(|slot| slot.borrow_mut().gh = Some(path));
}

pub(super) fn git_root(repo: &Path) -> Result<PathBuf, String> {
    let text = git::git_text(repo, &["rev-parse", "--show-toplevel"], git::local_wait())?;
    let reported = PathBuf::from(text.trim());
    let reported = fs::canonicalize(&reported).unwrap_or(reported);
    let wanted = fs::canonicalize(repo).map_err(|_| "workspace is not a git root".to_string())?;
    if reported != wanted {
        return Err("workspace is not a git root".to_string());
    }
    Ok(wanted)
}

pub(super) fn head_sha(repo: &Path) -> Result<String, String> {
    let text = git::git_text(repo, &["rev-parse", "HEAD"], git::local_wait())?;
    let text = text.trim().to_string();
    if text.is_empty() {
        return Err("git could not read HEAD".to_string());
    }
    Ok(text)
}

pub(super) fn rev_parse(repo: &Path, rev: &str) -> Result<String, String> {
    let text = git::git_text(repo, &["rev-parse", rev], git::local_wait())
        .map_err(|_| "git could not read HEAD".to_string())?;
    Ok(text.trim().to_string())
}

pub(super) fn current_branch(repo: &Path) -> Option<String> {
    let text = git::git_text(
        repo,
        &["symbolic-ref", "--short", "HEAD"],
        git::local_wait(),
    )
    .ok()?;
    let text = text.trim().to_string();
    (!text.is_empty()).then_some(text)
}

pub(super) fn ref_exists(repo: &Path, name: &str) -> bool {
    git::git_text(
        repo,
        &["rev-parse", "--verify", "--quiet", name],
        git::local_wait(),
    )
    .is_ok()
}

pub(super) fn dirty(path: &Path) -> bool {
    git::git_text(path, &["status", "--porcelain"], git::local_wait())
        .map(|text| !text.trim().is_empty())
        .unwrap_or(false)
}

pub(super) fn has_commits(path: &Path, base: &str, branch: &str) -> bool {
    if base.is_empty() {
        return true;
    }
    git::git_text(
        path,
        &["rev-list", "--count", &format!("{base}..{branch}")],
        git::local_wait(),
    )
    .map(|text| text.trim() != "0")
    .unwrap_or(true)
}

pub(super) fn merged_pr(path: &Path, url: &str) -> bool {
    if url.is_empty() {
        return false;
    }
    let output = Command::new(gh_program())
        .current_dir(path)
        .args(["pr", "view", url, "--json", "state", "-q", ".state"])
        .output();
    let Ok(output) = output else {
        return false;
    };
    String::from_utf8_lossy(&output.stdout).trim() == "MERGED"
}

pub(super) fn remove_worktree(repo: &Path, path: &Path, branch: &str) -> Result<(), String> {
    let _ = git::git_ok(
        repo,
        &[
            "worktree".to_string(),
            "remove".to_string(),
            "--force".to_string(),
            path.display().to_string(),
        ],
        git::local_wait(),
    );
    if !branch.is_empty() && valid_git_ref(branch) {
        let _ = git::git_ok(
            repo,
            &["branch".to_string(), "-D".to_string(), branch.to_string()],
            git::local_wait(),
        );
    }
    Ok(())
}

pub(super) fn fnv(text: &str) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}
