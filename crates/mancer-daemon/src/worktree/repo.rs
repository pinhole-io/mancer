use super::branch::{gh_program, record_of};
use super::*;

pub(crate) fn open_pr(repo: &Path, id: &str) -> Result<String, String> {
    let repo = git_root(repo)?;
    let Some(row) = record_of(&repo, id) else {
        return Err("unknown review".to_string());
    };
    let path = PathBuf::from(&row.path);
    if !path.join(".git").exists() {
        return Err("worktree is missing".to_string());
    }
    let remote = git::git_text(&path, &["remote", "get-url", "origin"], git::local_wait());
    if remote.map(|text| text.trim().is_empty()).unwrap_or(true) {
        return Err("origin is missing".to_string());
    }
    git::git_ok(
        &path,
        &[
            "push".to_string(),
            "-u".to_string(),
            "origin".to_string(),
            "HEAD".to_string(),
        ],
        git::network_wait(),
    )
    .map_err(|error| redact(&error))?;
    let gh = gh_program();
    let output = Command::new(&gh)
        .current_dir(&path)
        .args(["pr", "create", "--fill"])
        .stdin(Stdio::null())
        .output()
        .map_err(|_| "gh is missing".to_string())?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let text = redact(stderr.trim());
        if text.is_empty() {
            return Err("gh pr create failed".to_string());
        }
        return Err(text);
    }
    let url = String::from_utf8_lossy(&output.stdout)
        .lines()
        .find(|line| line.starts_with("http"))
        .unwrap_or("")
        .trim()
        .to_string();
    if url.is_empty() {
        return Err("gh pr create failed".to_string());
    }
    let mut file = load();
    if let Some(found) = file
        .records
        .iter_mut()
        .find(|item| item.repo == repo.display().to_string() && item.id == id)
    {
        found.pr_url = url.clone();
        found.settled_at = now_secs();
    }
    save(&file)?;
    Ok(url)
}

pub(crate) fn forget(repo: &Path, id: &str) {
    let Ok(repo) = git_root(repo) else {
        return;
    };
    let key = repo.display().to_string();
    let mut file = load();
    file.records
        .retain(|row| !(row.repo == key && row.id == id));
    let _ = save(&file);
}

pub(crate) fn note_thread_gone(agent: &str, thread_id: &str) {
    let key = format!("{agent}/{thread_id}");
    let mut file = load();
    for row in &mut file.records {
        row.threads.retain(|thread| thread != &key);
    }
    let _ = save(&file);
    if settings().delete_with_thread {
        let _ = cleanup(|_| false);
    }
}

pub(super) struct RepoPick {
    pub(super) key: String,
    pub(super) path: PathBuf,
    pub(super) name: String,
}

pub(super) fn select_repos(folder: &Path, requested: &[String]) -> Result<Vec<RepoPick>, String> {
    let listed = git::listed_repos(folder)
        .unwrap_or_else(|_| mancer_protocol::GitRepoList { repos: Vec::new() });
    let mut found = Vec::new();
    for info in listed.repos {
        found.push(RepoPick {
            key: info.repo,
            name: info.name,
            path: PathBuf::from(info.path),
        });
    }
    if found.is_empty()
        && let Ok(root) = git_root(folder)
    {
        found.push(RepoPick {
            key: String::new(),
            name: root
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("repo")
                .to_string(),
            path: root,
        });
    }
    if found.is_empty() {
        return Err("workspace is not a git root".to_string());
    }
    if !requested.is_empty() {
        let picked: Vec<RepoPick> = found
            .into_iter()
            .filter(|repo| requested.iter().any(|key| key == &repo.key))
            .collect();
        if picked.is_empty() {
            return Err("no repository is selected".to_string());
        }
        return Ok(picked);
    }
    if found.len() > 8 {
        return Ok(Vec::new());
    }
    Ok(found)
}

pub(super) fn unique_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let tick = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{tick:x}{n:x}")
}

pub(super) fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}
