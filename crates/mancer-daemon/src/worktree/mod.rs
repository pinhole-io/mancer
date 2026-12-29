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

mod branch;
mod quiet;
mod repo;
mod tree;

#[cfg(test)]
pub(crate) use branch::set_gh_for_test;
use branch::{
    create_branch, created, current_branch, find_branch, git_root, head_sha, load, row_to_review,
    save, stay,
};
pub(crate) use quiet::{cleanup, cleanup_quiet};
#[cfg(test)]
use repo::unique_id;
pub(crate) use repo::{forget, note_thread_gone, open_pr};
pub(crate) use tree::remember_thread;
use tree::{add_worktree, ensure_room, finish_setup, save_new, tree_dir};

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

use std::os::unix::fs::PermissionsExt;

#[cfg(test)]
mod tests;
