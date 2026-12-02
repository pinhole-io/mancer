//! Git source-control types shared by the daemon and the window.

use serde::{Deserialize, Serialize};

/// Most repositories one `git/repos` result returns.
pub const MAX_GIT_REPOS: usize = 32;
/// Most paths in one stage, unstage, or discard call.
pub const MAX_GIT_PATHS: usize = 512;
/// Most commits in one graph.
pub const MAX_GIT_COMMITS: usize = 500;
/// Most bytes in one commit message.
pub const MAX_COMMIT_MESSAGE: usize = 8 * 1024;
/// Most bytes in one git ref name.
pub const MAX_GIT_REF: usize = 250;
/// Most bytes of diff text returned to the window.
pub const MAX_GIT_DIFF: usize = 256 * 1024;

/// A branch name or a remote-tracking name the daemon may pass to git.
///
/// The name cannot be a flag, a reflog selector, or a path that walks upward.
pub fn valid_git_ref(name: &str) -> bool {
    if name.is_empty()
        || name.len() > MAX_GIT_REF
        || name.starts_with('-')
        || name.ends_with('.')
        || name.ends_with('/')
        || name.ends_with(".lock")
        || name.contains("..")
        || name.contains("@{")
        || name.contains("//")
        || name.contains([
            '\0', '\n', '\r', ' ', '\t', '\\', ':', '~', '^', '?', '*', '[',
        ])
    {
        return false;
    }
    name.split('/').all(|part| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && !part.ends_with(".lock")
            && !part.starts_with('.')
    }) && name
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.' | '/'))
}

/// A commit id is 4 to 64 hex characters.
pub fn valid_git_sha(sha: &str) -> bool {
    (4..=64).contains(&sha.len()) && sha.chars().all(|ch| ch.is_ascii_hexdigit())
}

/// A commit message is non-empty, bounded, and has no NUL.
pub fn valid_commit_message(text: &str) -> bool {
    let trimmed = text.trim();
    !trimmed.is_empty() && text.len() <= MAX_COMMIT_MESSAGE && !text.contains('\0')
}

/// How a discovered repository relates to the host folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GitRepoKind {
    Root,
    Submodule,
    Nested,
}

/// One repository the window can operate on.
///
/// `repo` is the key the window sends back. It is empty for the repository
/// that contains the host folder. Every other key is a relative path under
/// that folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitRepoInfo {
    pub repo: String,
    pub path: String,
    pub name: String,
    pub kind: GitRepoKind,
}

/// Repositories under one host folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitRepoList {
    pub repos: Vec<GitRepoInfo>,
}

/// What changed in one path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GitChangeKind {
    Added,
    Modified,
    Deleted,
    Renamed,
    Copied,
    Untracked,
    Conflict,
    TypeChange,
}

/// One staged or unstaged path.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitFileChange {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    pub kind: GitChangeKind,
    pub staged: bool,
}

/// Branch and file status for one repository.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitStatus {
    pub repo: String,
    pub path: String,
    pub branch: String,
    pub upstream: String,
    pub ahead: u32,
    pub behind: u32,
    pub detached: bool,
    pub files: Vec<GitFileChange>,
    #[serde(default)]
    pub truncated: bool,
}

/// A unified diff for a worktree path or a commit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitDiff {
    pub repo: String,
    pub path: String,
    pub staged: bool,
    pub sha: String,
    pub diff: String,
}

/// A local or remote branch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitBranch {
    pub name: String,
    pub current: bool,
    pub remote: bool,
}

/// Branches in one repository.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitBranchList {
    pub repo: String,
    pub branches: Vec<GitBranch>,
}

/// A parent link already placed on the graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitGraphEdge {
    pub from_column: u16,
    pub to_column: u16,
}

/// One commit row. Lane geometry is computed by the daemon.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitGraphCommit {
    pub sha: String,
    pub parents: Vec<String>,
    pub author: String,
    pub time: i64,
    pub subject: String,
    pub refs: Vec<String>,
    pub column: u16,
    pub rails: Vec<u16>,
    pub edges: Vec<GitGraphEdge>,
}

/// A bounded commit graph.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitGraph {
    pub repo: String,
    pub commits: Vec<GitGraphCommit>,
    pub lane_count: u16,
}

/// Text the model proposed for the commit box.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitCommitMessage {
    pub repo: String,
    pub message: String,
}

#[cfg(test)]
mod tests {
    use super::{valid_commit_message, valid_git_ref, valid_git_sha};

    #[test]
    fn a_normal_branch_name_is_valid() {
        assert!(valid_git_ref("main"));
        assert!(valid_git_ref("feature/git-panel"));
        assert!(valid_git_ref("origin/main"));
    }

    #[test]
    fn a_ref_that_is_a_flag_or_a_walk_is_rejected() {
        assert!(!valid_git_ref("-rf"));
        assert!(!valid_git_ref("--force"));
        assert!(!valid_git_ref("HEAD@{1}"));
        assert!(!valid_git_ref("../main"));
        assert!(!valid_git_ref("a..b"));
        assert!(!valid_git_ref(""));
    }

    #[test]
    fn a_sha_must_be_hex() {
        assert!(valid_git_sha("abc123"));
        assert!(valid_git_sha("a1b2"));
        assert!(!valid_git_sha("abc"));
        assert!(!valid_git_sha("zzzz"));
        assert!(!valid_git_sha("-abc"));
    }

    #[test]
    fn a_commit_message_must_have_text() {
        assert!(valid_commit_message("Add the git panel"));
        assert!(!valid_commit_message("   "));
        assert!(!valid_commit_message("a\0b"));
    }
}
