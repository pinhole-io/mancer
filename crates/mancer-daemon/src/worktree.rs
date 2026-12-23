//! Git worktrees for agent threads.
//!
//! A new tree lives under `~/.mancer/worktrees`. The registry file
//! `~/.mancer/worktrees.json` is the identity of that tree.
//! An old tree at `<repo>/.mancer/worktrees/<id>` still resolves.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use mancer_protocol::{ReviewRow, WorkspacePlan, WorktreeConfig, valid_git_ref};
use serde::{Deserialize, Serialize};

use crate::git::{self, redact};

pub(crate) const SAFETY_CEILING: usize = 128;
const SETUP_WAIT: Duration = Duration::from_secs(120);

pub(crate) struct FreshCheckout {
    pub folder: PathBuf,
    pub review_id: String,
    pub repo: Option<PathBuf>,
    pub created: bool,
    pub pending: Option<WorkspacePlan>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Record {
    id: String,
    repo: String,
    path: String,
    branch: String,
    base_ref: String,
    #[serde(default)]
    repos: Vec<String>,
    #[serde(default)]
    threads: Vec<String>,
    #[serde(default)]
    last_active: u64,
    #[serde(default)]
    pr_url: String,
    #[serde(default)]
    settled_at: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Pending {
    agent: String,
    thread_id: String,
    repo: String,
    #[serde(default)]
    base: String,
    #[serde(default)]
    start_from_origin: bool,
    #[serde(default)]
    repos: Vec<String>,
    #[serde(default)]
    prefix: String,
}

#[derive(Default, Serialize, Deserialize)]
struct RegistryFile {
    #[serde(default)]
    records: Vec<Record>,
    #[serde(default)]
    pending: Vec<Pending>,
}

struct Overrides {
    registry: Option<PathBuf>,
    parent: Option<PathBuf>,
    gh: Option<PathBuf>,
}

static SETTINGS: Mutex<WorktreeConfig> = Mutex::new(WorktreeConfig {
    default_mode: String::new(),
    dir: String::new(),
    prefix: String::new(),
    on_create: Vec::new(),
    allow_project_scripts: false,
    submodules: String::new(),
    delete_with_thread: false,
    delete_merged: false,
    idle_days: 0,
    settle_days: 0,
    delete_unchanged: false,
    keep_dirty: true,
});

std::thread_local! {
    static LOCAL: std::cell::RefCell<Overrides> = const { std::cell::RefCell::new(Overrides {
        registry: None,
        parent: None,
        gh: None,
    }) };
}

pub(crate) fn set_settings(config: WorktreeConfig) {
    *SETTINGS.lock().unwrap_or_else(|poison| poison.into_inner()) = config;
}

pub(crate) fn settings() -> WorktreeConfig {
    let current = SETTINGS
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .clone();
    if current.default_mode.is_empty() {
        WorktreeConfig::default()
    } else {
        current
    }
}

/// Give this thread a private registry and worktree parent.
#[cfg(test)]
pub(crate) fn isolate() {
    static N: AtomicU64 = AtomicU64::new(1);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("mancer-wt-{}-{n}", std::process::id()));
    let _ = fs::create_dir_all(&dir);
    LOCAL.with(|slot| {
        let mut slot = slot.borrow_mut();
        slot.registry = Some(dir.join("registry.json"));
        slot.parent = Some(dir.join("trees"));
    });
}

pub(crate) fn create_prompt(
    repo: &Path,
    prompt: &str,
    base: &str,
    start_from_origin: bool,
    repos: &[String],
) -> Result<ReviewRow, String> {
    let settings = settings();
    create_branch(repo, prompt, base, start_from_origin, repos, &settings)
}

pub(crate) fn checkout_branch(repo: &Path, branch: &str) -> Result<ReviewRow, String> {
    if !valid_git_ref(branch) {
        return Err("invalid branch".to_string());
    }
    let repo = git_root(repo)?;
    if current_branch(&repo).as_deref() == Some(branch) {
        return Err("the branch is checked out in the project folder".to_string());
    }
    if let Some(row) = find_branch(&repo, branch) {
        return Ok(row_to_review(&row));
    }
    ensure_room(&repo)?;
    let head = head_sha(&repo)?;
    let path = tree_dir(&repo, branch, &settings().prefix)?;
    add_worktree(&repo, &path, None, branch)?;
    let row = save_new(&repo, &path, branch, &head, &[String::new()])?;
    finish_setup(&repo, &path, &settings())?;
    Ok(row)
}

pub(crate) fn attach_branch(repo: &Path, branch: &str) -> Result<ReviewRow, String> {
    let repo = git_root(repo)?;
    let Some(row) = find_branch(&repo, branch) else {
        return Err("the worktree is missing".to_string());
    };
    if !Path::new(&row.path).join(".git").exists() {
        return Err("the worktree is missing".to_string());
    }
    Ok(row_to_review(&row))
}

pub(crate) fn prepare(
    thread_id: Option<&str>,
    folder: &Path,
    workspace: Option<&WorkspacePlan>,
) -> Result<FreshCheckout, String> {
    if thread_id.is_some_and(|id| !id.is_empty()) {
        return Ok(stay(folder));
    }
    if crate::review::legacy_id(folder).is_some() || id_for_path(folder).is_some() {
        let id = crate::review::legacy_id(folder)
            .or_else(|| id_for_path(folder))
            .unwrap_or_default();
        return Ok(FreshCheckout {
            folder: folder.to_path_buf(),
            review_id: id,
            repo: repo_of_path(folder),
            created: false,
            pending: None,
        });
    }
    let plan = workspace.cloned().unwrap_or_else(|| {
        let config = settings();
        WorkspacePlan {
            mode: config.default_mode,
            base: String::new(),
            start_from_origin: false,
            branch: String::new(),
            repos: Vec::new(),
            prompt: String::new(),
        }
    });
    match plan.mode.as_str() {
        "folder" | "" => Ok(stay(folder)),
        "checkout" => {
            let row = checkout_branch(folder, &plan.branch)?;
            Ok(created(folder, row))
        }
        "attach" => {
            let row = attach_branch(folder, &plan.branch)?;
            Ok(FreshCheckout {
                folder: PathBuf::from(&row.path),
                review_id: row.id,
                repo: Some(folder.to_path_buf()),
                created: false,
                pending: None,
            })
        }
        "branch" => {
            if plan.prompt.trim().is_empty() {
                return Ok(FreshCheckout {
                    folder: folder.to_path_buf(),
                    review_id: String::new(),
                    repo: Some(folder.to_path_buf()),
                    created: false,
                    pending: Some(plan),
                });
            }
            let row = create_prompt(
                folder,
                &plan.prompt,
                &plan.base,
                plan.start_from_origin,
                &plan.repos,
            )?;
            Ok(created(folder, row))
        }
        _ => Err("invalid workspace".to_string()),
    }
}

pub(crate) fn note_pending(agent: &str, thread_id: &str, repo: &Path, plan: &WorkspacePlan) {
    let mut file = load();
    file.pending
        .retain(|row| !(row.agent == agent && row.thread_id == thread_id));
    file.pending.push(Pending {
        agent: agent.to_string(),
        thread_id: thread_id.to_string(),
        repo: repo.display().to_string(),
        base: plan.base.clone(),
        start_from_origin: plan.start_from_origin,
        repos: plan.repos.clone(),
        prefix: settings().prefix,
    });
    let _ = save(&file);
}

pub(crate) fn materialize(
    agent: &str,
    thread_id: &str,
    prompt: &str,
) -> Result<Option<ReviewRow>, String> {
    let mut file = load();
    let Some(index) = file
        .pending
        .iter()
        .position(|row| row.agent == agent && row.thread_id == thread_id)
    else {
        return Ok(None);
    };
    let pending = file.pending.remove(index);
    save(&file)?;
    let row = create_branch(
        Path::new(&pending.repo),
        prompt,
        &pending.base,
        pending.start_from_origin,
        &pending.repos,
        &settings(),
    )?;
    remember_thread(&row.id, agent, thread_id);
    Ok(Some(row))
}

pub(crate) fn rows_for(repo: &Path) -> Vec<ReviewRow> {
    let Ok(repo) = git_root(repo) else {
        return Vec::new();
    };
    let key = repo.display().to_string();
    load()
        .records
        .iter()
        .filter(|row| row.repo == key && Path::new(&row.path).join(".git").exists())
        .map(row_to_review)
        .collect()
}

pub(crate) fn registered_path(repo: &Path, id: &str) -> Option<PathBuf> {
    let repo = git_root(repo).ok()?;
    let key = repo.display().to_string();
    load()
        .records
        .into_iter()
        .find_map(|row| (row.repo == key && row.id == id).then(|| PathBuf::from(row.path)))
}

pub(crate) fn registered_branch(repo: &Path, id: &str) -> Option<String> {
    let repo = git_root(repo).ok()?;
    let key = repo.display().to_string();
    load()
        .records
        .into_iter()
        .find(|row| row.repo == key && row.id == id)
        .map(|row| row.branch)
}

pub(crate) fn registered_base(repo: &Path, id: &str) -> Option<String> {
    let repo = git_root(repo).ok()?;
    let key = repo.display().to_string();
    load()
        .records
        .into_iter()
        .find(|row| row.repo == key && row.id == id)
        .map(|row| row.base_ref)
}

pub(crate) fn id_for_path(path: &Path) -> Option<String> {
    let canon = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    load().records.into_iter().find_map(|row| {
        let row_path = fs::canonicalize(&row.path).unwrap_or_else(|_| PathBuf::from(&row.path));
        (row_path == canon).then_some(row.id)
    })
}

pub(crate) fn repo_of_path(path: &Path) -> Option<PathBuf> {
    let canon = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    load().records.into_iter().find_map(|row| {
        let row_path = fs::canonicalize(&row.path).unwrap_or_else(|_| PathBuf::from(&row.path));
        (row_path == canon).then(|| PathBuf::from(row.repo))
    })
}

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

/// Remove trees that match the cleanup rules.
///
/// Returns an error when every cleanup rule is off.
pub(crate) fn cleanup(busy: impl Fn(&str) -> bool) -> Result<usize, String> {
    let config = settings();
    if !config.cleanup_enabled() {
        return Err("cleanup is off".to_string());
    }
    Ok(cleanup_with(&config, &busy))
}

pub(crate) fn cleanup_quiet(busy: impl Fn(&str) -> bool) -> usize {
    let config = settings();
    if !config.cleanup_enabled() {
        return 0;
    }
    cleanup_with(&config, &busy)
}

fn cleanup_with(config: &WorktreeConfig, busy: &impl Fn(&str) -> bool) -> usize {
    let now = now_secs();
    let mut file = load();
    let mut removed = 0;
    let mut keep = Vec::new();
    for row in file.records.drain(..) {
        if row.threads.iter().any(|thread| busy(thread)) {
            keep.push(row);
            continue;
        }
        let path = PathBuf::from(&row.path);
        if config.keep_dirty && dirty(&path) {
            keep.push(row);
            continue;
        }
        let idle = config.idle_days > 0
            && row.last_active > 0
            && now.saturating_sub(row.last_active) >= u64::from(config.idle_days) * 86_400;
        let settled = config.settle_days > 0
            && row.settled_at > 0
            && now.saturating_sub(row.settled_at) >= u64::from(config.settle_days) * 86_400;
        let unchanged = config.delete_unchanged && !has_commits(&path, &row.base_ref, &row.branch);
        let merged = config.delete_merged && merged_pr(&path, &row.pr_url);
        let orphan = config.delete_with_thread && row.threads.is_empty();
        if idle || settled || unchanged || merged || orphan {
            let _ = remove_worktree(Path::new(&row.repo), &path, &row.branch);
            removed += 1;
        } else {
            keep.push(row);
        }
    }
    file.records = keep;
    let _ = save(&file);
    removed
}

fn create_branch(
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

struct RepoPick {
    key: String,
    path: PathBuf,
    name: String,
}

fn select_repos(folder: &Path, requested: &[String]) -> Result<Vec<RepoPick>, String> {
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

fn layout_trees(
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

fn link_shared(project: &Path, layout: &Path, repos: &[RepoPick]) -> Result<(), String> {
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

fn add_worktree(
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

fn finish_setup(repo: &Path, folder: &Path, config: &WorktreeConfig) -> Result<(), String> {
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

fn run_argv(argv: &[String], cwd: &Path) -> Result<(), String> {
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

fn project_script(repo: &Path) -> Vec<String> {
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

fn project_prefix(repo: &Path, fallback: &str) -> String {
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

fn valid_prefix(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 32
        && text
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
}

fn ensure_room(repo: &Path) -> Result<(), String> {
    let live = rows_for(repo).len() + crate::review::legacy_count(repo);
    if live >= SAFETY_CEILING {
        return Err("too many open reviews".to_string());
    }
    Ok(())
}

fn save_new(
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

fn find_branch(repo: &Path, branch: &str) -> Option<Record> {
    let key = repo.display().to_string();
    load()
        .records
        .into_iter()
        .find(|row| row.repo == key && row.branch == branch)
}

fn record_of(repo: &Path, id: &str) -> Option<Record> {
    let key = repo.display().to_string();
    load()
        .records
        .into_iter()
        .find(|row| row.repo == key && row.id == id)
}

fn row_to_review(row: &Record) -> ReviewRow {
    ReviewRow {
        id: row.id.clone(),
        branch: row.branch.clone(),
        path: row.path.clone(),
        base_ref: row.base_ref.clone(),
        repos: row.repos.clone(),
        pr_url: row.pr_url.clone(),
    }
}

fn stay(folder: &Path) -> FreshCheckout {
    FreshCheckout {
        folder: folder.to_path_buf(),
        review_id: String::new(),
        repo: None,
        created: false,
        pending: None,
    }
}

fn created(repo: &Path, row: ReviewRow) -> FreshCheckout {
    FreshCheckout {
        folder: PathBuf::from(&row.path),
        review_id: row.id,
        repo: Some(repo.to_path_buf()),
        created: true,
        pending: None,
    }
}

fn tree_dir(repo: &Path, branch: &str, prefix: &str) -> Result<PathBuf, String> {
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

fn unique_branch(repo: &Path, prefix: &str, slug: &str) -> Result<String, String> {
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

fn slug(prompt: &str) -> String {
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

fn start_point(repo: &Path, base: &str, from_origin: bool) -> Result<String, String> {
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

fn parent_dir() -> Result<PathBuf, String> {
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

fn registry_path() -> PathBuf {
    if let Some(path) = LOCAL.with(|slot| slot.borrow().registry.clone()) {
        return path;
    }
    home_dir().join("worktrees.json")
}

fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".mancer")
}

fn load() -> RegistryFile {
    let path = registry_path();
    let Ok(text) = fs::read_to_string(&path) else {
        return RegistryFile::default();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

fn save(file: &RegistryFile) -> Result<(), String> {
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

fn gh_program() -> PathBuf {
    LOCAL
        .with(|slot| slot.borrow().gh.clone())
        .unwrap_or_else(|| PathBuf::from("gh"))
}

#[cfg(test)]
pub(crate) fn set_gh_for_test(path: PathBuf) {
    LOCAL.with(|slot| slot.borrow_mut().gh = Some(path));
}

fn git_root(repo: &Path) -> Result<PathBuf, String> {
    let text = git::git_text(repo, &["rev-parse", "--show-toplevel"], git::local_wait())?;
    let reported = PathBuf::from(text.trim());
    let reported = fs::canonicalize(&reported).unwrap_or(reported);
    let wanted = fs::canonicalize(repo).map_err(|_| "workspace is not a git root".to_string())?;
    if reported != wanted {
        return Err("workspace is not a git root".to_string());
    }
    Ok(wanted)
}

fn head_sha(repo: &Path) -> Result<String, String> {
    let text = git::git_text(repo, &["rev-parse", "HEAD"], git::local_wait())?;
    let text = text.trim().to_string();
    if text.is_empty() {
        return Err("git could not read HEAD".to_string());
    }
    Ok(text)
}

fn rev_parse(repo: &Path, rev: &str) -> Result<String, String> {
    let text = git::git_text(repo, &["rev-parse", rev], git::local_wait())
        .map_err(|_| "git could not read HEAD".to_string())?;
    Ok(text.trim().to_string())
}

fn current_branch(repo: &Path) -> Option<String> {
    let text = git::git_text(
        repo,
        &["symbolic-ref", "--short", "HEAD"],
        git::local_wait(),
    )
    .ok()?;
    let text = text.trim().to_string();
    (!text.is_empty()).then_some(text)
}

fn ref_exists(repo: &Path, name: &str) -> bool {
    git::git_text(
        repo,
        &["rev-parse", "--verify", "--quiet", name],
        git::local_wait(),
    )
    .is_ok()
}

fn dirty(path: &Path) -> bool {
    git::git_text(path, &["status", "--porcelain"], git::local_wait())
        .map(|text| !text.trim().is_empty())
        .unwrap_or(false)
}

fn has_commits(path: &Path, base: &str, branch: &str) -> bool {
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

fn merged_pr(path: &Path, url: &str) -> bool {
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

fn remove_worktree(repo: &Path, path: &Path, branch: &str) -> Result<(), String> {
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

fn fnv(text: &str) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn unique_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let tick = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{tick:x}{n:x}")
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

use std::os::unix::fs::PermissionsExt;

#[cfg(test)]
mod tests {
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
        let linked =
            fs::read_to_string(layout.join("README")).map_err(|error| error.to_string())?;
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
        fs::write(Path::new(&row.path).join("note.txt"), "hello")
            .map_err(|error| error.to_string())?;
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
        fs::write(Path::new(&busy.path).join("dirty.txt"), "x")
            .map_err(|error| error.to_string())?;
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
}
