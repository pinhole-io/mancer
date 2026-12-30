use super::plan::{
    clip_plan, default_keep_dirty, default_worktree_mode, default_worktree_prefix,
    default_worktree_submodules, plan_priority, plan_status, run_done,
};
use super::*;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSection {
    pub section: String,
    #[serde(default)]
    pub from_cli: bool,
    pub agents: Vec<AgentConfig>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelList {
    pub current: String,
    pub thinking: String,
    pub models: Vec<String>,
    #[serde(default)]
    pub levels: Vec<String>,
    /// Reasoning levels for each catalog id. Empty on older servers.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub catalog_levels: BTreeMap<String, Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathList {
    pub paths: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceStatus {
    pub id: String,
    pub name: String,
    pub state: String,
    pub port: u16,
    pub on_crash: String,
    /// What the supervisor does after the process exits on its own.
    #[serde(default)]
    pub restart: ServiceRestart,
}

/// Crash-restart policy of one service. A missing value is `OnFailure`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ServiceRestart {
    Never,
    #[default]
    OnFailure,
    Always,
}

impl ServiceRestart {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Never => "never",
            Self::OnFailure => "on-failure",
            Self::Always => "always",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "never" => Some(Self::Never),
            "on-failure" => Some(Self::OnFailure),
            "always" => Some(Self::Always),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceList {
    pub services: Vec<ServiceStatus>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceLogs {
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewRow {
    pub id: String,
    pub branch: String,
    pub path: String,
    pub base_ref: String,
    #[serde(default)]
    pub repos: Vec<String>,
    #[serde(default)]
    pub pr_url: String,
}

/// How a new thread uses the project folder.
///
/// `prompt` is the first message when the client already has it.
/// The daemon names a `branch` mode tree from that text before the agent starts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspacePlan {
    pub mode: String,
    #[serde(default)]
    pub base: String,
    #[serde(default)]
    pub start_from_origin: bool,
    #[serde(default)]
    pub branch: String,
    #[serde(default)]
    pub repos: Vec<String>,
    #[serde(default)]
    pub prompt: String,
}

/// Worktree policy from `mancer.worktrees`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeConfig {
    #[serde(default = "default_worktree_mode")]
    pub default_mode: String,
    #[serde(default)]
    pub dir: String,
    #[serde(default = "default_worktree_prefix")]
    pub prefix: String,
    #[serde(default)]
    pub on_create: Vec<String>,
    #[serde(default)]
    pub allow_project_scripts: bool,
    #[serde(default = "default_worktree_submodules")]
    pub submodules: String,
    #[serde(default)]
    pub delete_with_thread: bool,
    #[serde(default)]
    pub delete_merged: bool,
    #[serde(default)]
    pub idle_days: u32,
    #[serde(default)]
    pub settle_days: u32,
    #[serde(default)]
    pub delete_unchanged: bool,
    #[serde(default = "default_keep_dirty")]
    pub keep_dirty: bool,
}

impl Default for WorktreeConfig {
    fn default() -> Self {
        Self {
            default_mode: default_worktree_mode(),
            dir: String::new(),
            prefix: default_worktree_prefix(),
            on_create: Vec::new(),
            allow_project_scripts: false,
            submodules: default_worktree_submodules(),
            delete_with_thread: false,
            delete_merged: false,
            idle_days: 0,
            settle_days: 0,
            delete_unchanged: false,
            keep_dirty: true,
        }
    }
}

impl WorktreeConfig {
    pub fn cleanup_enabled(&self) -> bool {
        self.delete_with_thread
            || self.delete_merged
            || self.idle_days > 0
            || self.settle_days > 0
            || self.delete_unchanged
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewList {
    pub reviews: Vec<ReviewRow>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewDiff {
    pub diff: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobStatus {
    pub id: String,
    pub name: String,
    pub when: String,
    pub next: String,
    pub last_result: String,
    pub paused: bool,
    pub owner: String,
    pub created_by: String,
    pub session: String,
    pub kind: String,
    pub catch_up: String,
    pub overlap: String,
    pub rate: String,
    pub prompt: String,
    pub project: String,
    #[serde(default)]
    pub agent: String,
    #[serde(default)]
    pub worktree: bool,
    pub managed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobSave {
    pub name: String,
    pub when: String,
    pub catch_up: String,
    pub overlap: String,
    pub rate: String,
    pub prompt: String,
    pub project: String,
    pub agent: String,
    pub worktree: bool,
    pub previous: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobRun {
    pub name: String,
    pub at: String,
    pub message: String,
    #[serde(default)]
    pub response: String,
    #[serde(default)]
    pub thread: String,
    #[serde(default)]
    pub agent: String,
    #[serde(default = "run_done")]
    pub done: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobList {
    pub jobs: Vec<JobStatus>,
    #[serde(default)]
    pub runs: Vec<JobRun>,
}

/// A directory entry or a file entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FsEntryKind {
    Dir,
    File,
}

/// One row in a directory listing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsEntry {
    pub name: String,
    pub path: String,
    pub kind: FsEntryKind,
    pub size: u64,
}

/// A directory under the requested folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsListing {
    pub root: String,
    pub path: String,
    pub entries: Vec<FsEntry>,
}

/// A text file and the version the daemon read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsFile {
    pub path: String,
    pub text: String,
    pub version: String,
}

/// The version written by `fs/write`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsWritten {
    pub path: String,
    pub version: String,
}

/// One step in an agent plan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanStep {
    pub content: String,
    /// `high`, `medium`, or `low`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub priority: String,
    /// `pending`, `in_progress`, or `completed`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub status: String,
}

impl PlanStep {
    /// Drop an empty step, cap the list, and clip each line.
    ///
    /// An unknown priority becomes `medium`. An unknown status becomes `pending`.
    #[must_use]
    pub fn bound(entries: impl IntoIterator<Item = Self>) -> Vec<Self> {
        entries
            .into_iter()
            .filter_map(Self::checked)
            .take(MAX_PLAN_ENTRIES)
            .collect()
    }

    pub(super) fn checked(step: Self) -> Option<Self> {
        let content = clip_plan(&step.content);
        if content.is_empty() {
            return None;
        }
        Some(Self {
            content,
            priority: plan_priority(&step.priority),
            status: plan_status(&step.status),
        })
    }
}

/// A live terminal in a host folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalOpened {
    pub terminal_id: String,
    pub cwd: String,
}

/// Whether a model key is already configured. The value is never the key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupStatus {
    /// True when the environment or the private file has a key.
    #[serde(default)]
    pub key_present: bool,
}

/// Which key the setup flow saves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SetupProvider {
    /// `OPENAI_API_KEY`.
    OpenAi,
    /// `SUPERGLUE_GATEWAY_URL` and `SUPERGLUE_GATEWAY_KEY`.
    Gateway,
}

/// A key the daemon may store. The error text does not include the key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SetupKey {
    pub provider: SetupProvider,
    pub api_key: String,
    pub base_url: Option<String>,
}
