//! Git panel actions. The daemon owns every git command.

use gpui::{Context, Window};
use mancer_protocol::{
    GitBranchList, GitCommitMessage, GitDiff, GitGraph, GitRepoInfo, GitStatus,
    valid_commit_message, valid_git_ref,
};

use crate::workspace::GitUi;

use super::{Desk, DeskEvent, DiffSource, ToggleGit};

impl Desk {
    pub(super) fn render_git_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        self.flush_git_message(window, cx);
        crate::workspace::git_pane(self, window, cx)
    }

    pub(super) fn toggle_git(&mut self, _: &ToggleGit, _: &mut Window, cx: &mut Context<Self>) {
        if self.active_folder().is_none() {
            self.git_open = false;
            cx.emit(DeskEvent::SyncDocks);
            cx.notify();
            return;
        }
        self.git_open = !self.git_open;
        if self.git_open {
            self.refresh_git();
        }
        cx.emit(DeskEvent::SyncDocks);
        cx.notify();
    }

    pub(crate) fn close_git(&mut self, cx: &mut Context<Self>) {
        self.git_open = false;
        cx.emit(DeskEvent::SyncDocks);
        cx.notify();
    }

    pub(super) fn refresh_git(&mut self) {
        let Some(folder) = self.active_folder().map(str::to_owned) else {
            self.git_open = false;
            return;
        };
        if self.git.folder != folder {
            self.git.reset(folder.clone());
        }
        self.link.git_repos(folder);
    }

    pub(crate) fn git_act(&mut self, action: GitUi, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            GitUi::ToggleRepo(repo) => self.toggle_git_repo(repo, window, cx),
            GitUi::Stage(repo, paths) => self.send_git_paths(repo, paths, PathKind::Stage, cx),
            GitUi::Unstage(repo, paths) => self.send_git_paths(repo, paths, PathKind::Unstage, cx),
            GitUi::Discard(repo, paths) => self.send_git_paths(repo, paths, PathKind::Discard, cx),
            GitUi::Commit {
                repo,
                amend,
                and_sync,
            } => self.send_git_commit(repo, amend, and_sync, cx),
            GitUi::Generate(repo) => self.generate_git_message(repo, cx),
            GitUi::Fetch(repo) => self.send_git_remote(repo, RemoteKind::Fetch, cx),
            GitUi::Pull(repo) => self.send_git_remote(repo, RemoteKind::Pull, cx),
            GitUi::Push(repo) => self.send_git_remote(repo, RemoteKind::Push, cx),
            GitUi::Sync(repo) => self.send_git_remote(repo, RemoteKind::Sync, cx),
            GitUi::Refresh => {
                self.refresh_git();
                cx.notify();
            }
            GitUi::Branches(repo) => self.open_git_branches(repo, cx),
            GitUi::Checkout { repo, name, create } => self.checkout_git(repo, name, create, cx),
            GitUi::DiffFile { repo, path, staged } => {
                self.open_git_file_diff(repo, path, staged, cx);
            }
            GitUi::DiffCommit { repo, sha } => self.open_git_commit_diff(repo, sha, cx),
            GitUi::ToggleWorkspaces => {
                self.git.workspaces_open = !self.git.workspaces_open;
                cx.notify();
            }
            GitUi::GraphToggle => self.toggle_git_graph(cx),
            GitUi::GraphRepo(repo) => self.set_git_graph_repo(repo, cx),
            GitUi::GraphFilter(filter) => self.set_git_graph_filter(filter, cx),
        }
    }

    pub(super) fn on_git_repos(&mut self, folder: String, repos: Vec<GitRepoInfo>) {
        if self.active_folder() != Some(folder.as_str()) {
            return;
        }
        self.git.repos = repos;
        self.git.error.clear();
        if self.git.expanded.is_empty()
            && let Some(first) = self.git.repos.first()
        {
            self.git.expanded.insert(first.repo.clone());
            self.git.message_repo = Some(first.repo.clone());
        }
        if self.git.graph_repo.is_none() {
            self.git.graph_repo = self.git.repos.first().map(|repo| repo.repo.clone());
        }
        let keys: Vec<String> = self
            .git
            .repos
            .iter()
            .map(|repo| repo.repo.clone())
            .collect();
        for repo in keys {
            self.link.git_status(folder.clone(), repo);
        }
        if self.git.graph_open {
            self.request_git_graph();
        }
    }

    pub(super) fn on_git_status(&mut self, status: GitStatus) {
        let repo = status.repo.clone();
        self.git.busy.remove(&repo);
        self.git.error.clear();
        self.git.status.insert(repo.clone(), status);
        if self.git.pending_sync.remove(&repo)
            && let Some(folder) = self.active_folder().map(str::to_owned)
        {
            self.git.busy.insert(repo.clone());
            self.link.git_sync(folder, repo.clone());
        }
        self.refresh_git_views(&repo);
    }

    pub(super) fn on_git_diff(&mut self, diff: GitDiff) {
        self.git.diff_error.clear();
        self.git.diff_title = if diff.sha.is_empty() {
            diff.path.clone()
        } else {
            diff.sha.chars().take(12).collect()
        };
        self.git.diff_text = diff.diff;
        self.diff_source = DiffSource::Git;
    }

    pub(super) fn on_git_branches(&mut self, list: GitBranchList) {
        self.git.branches.insert(list.repo, list.branches);
    }

    pub(super) fn on_git_graph(&mut self, graph: GitGraph) {
        if self.git.graph_repo.as_deref() == Some(graph.repo.as_str())
            || self.git.graph_repo.is_none()
        {
            self.git.graph_repo = Some(graph.repo);
            self.git.lane_count = graph.lane_count;
            self.git.commits = graph.commits;
        }
    }

    pub(super) fn on_git_message(&mut self, message: GitCommitMessage) {
        self.git.generating.remove(&message.repo);
        self.git.pending_message = Some((message.repo, message.message));
    }

    pub(super) fn on_git_failed(&mut self, repo: String, message: String) {
        self.git.error = message;
        if repo.is_empty() {
            self.git.busy.clear();
            self.git.generating.clear();
            self.git.pending_sync.clear();
        } else {
            self.git.busy.remove(&repo);
            self.git.generating.remove(&repo);
            self.git.pending_sync.remove(&repo);
        }
    }

    fn flush_git_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((repo, message)) = self.git.pending_message.take() else {
            return;
        };
        self.git.drafts.insert(repo.clone(), message.clone());
        if self.git.message_repo.as_deref() == Some(repo.as_str()) {
            self.git
                .message
                .update(cx, |state, cx| state.set_value(message, window, cx));
        }
    }

    fn toggle_git_repo(&mut self, repo: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.git.expanded.contains(&repo) {
            self.git.expanded.remove(&repo);
            cx.notify();
            return;
        }
        self.git.expanded.insert(repo.clone());
        self.select_git_repo(repo.clone(), window, cx);
        if let Some(folder) = self.active_folder().map(str::to_owned) {
            self.link.git_status(folder, repo);
        }
        cx.notify();
    }

    fn select_git_repo(&mut self, repo: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.git.message_repo.as_deref() == Some(repo.as_str()) {
            return;
        }
        if let Some(current) = self.git.message_repo.clone() {
            let text = self.git.message.read(cx).value().to_string();
            self.git.drafts.insert(current, text);
        }
        let draft = self.git.drafts.get(&repo).cloned().unwrap_or_default();
        self.git.message_repo = Some(repo);
        self.git
            .message
            .update(cx, |state, cx| state.set_value(draft, window, cx));
    }

    fn send_git_paths(
        &mut self,
        repo: String,
        paths: Vec<String>,
        kind: PathKind,
        cx: &mut Context<Self>,
    ) {
        let Some(folder) = self.active_folder().map(str::to_owned) else {
            return;
        };
        self.git.busy.insert(repo.clone());
        match kind {
            PathKind::Stage => self.link.git_stage(folder, repo, paths),
            PathKind::Unstage => self.link.git_unstage(folder, repo, paths),
            PathKind::Discard => self.link.git_discard(folder, repo, paths),
        }
        cx.notify();
    }

    fn send_git_commit(
        &mut self,
        repo: String,
        amend: bool,
        and_sync: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(folder) = self.active_folder().map(str::to_owned) else {
            return;
        };
        let message = self.current_git_message(&repo, cx);
        if !valid_commit_message(&message) {
            self.git.error = "Write a commit message first.".to_string();
            cx.notify();
            return;
        }
        let staged = self
            .git
            .status
            .get(&repo)
            .is_some_and(|status| status.files.iter().any(|file| file.staged));
        self.git.busy.insert(repo.clone());
        if and_sync {
            self.git.pending_sync.insert(repo.clone());
        }
        self.link
            .git_commit(folder, repo, message, amend, !amend && !staged);
        cx.notify();
    }

    fn current_git_message(&mut self, repo: &str, cx: &mut Context<Self>) -> String {
        if self.git.message_repo.as_deref() == Some(repo) {
            let text = self.git.message.read(cx).value().to_string();
            self.git.drafts.insert(repo.to_string(), text.clone());
            text
        } else {
            self.git.drafts.get(repo).cloned().unwrap_or_default()
        }
    }

    fn generate_git_message(&mut self, repo: String, cx: &mut Context<Self>) {
        let Some(folder) = self.active_folder().map(str::to_owned) else {
            return;
        };
        self.git.generating.insert(repo.clone());
        self.git.error.clear();
        self.link.git_generate(folder, repo);
        cx.notify();
    }

    fn send_git_remote(&mut self, repo: String, kind: RemoteKind, cx: &mut Context<Self>) {
        let Some(folder) = self.active_folder().map(str::to_owned) else {
            return;
        };
        self.git.busy.insert(repo.clone());
        match kind {
            RemoteKind::Fetch => self.link.git_fetch(folder, repo),
            RemoteKind::Pull => self.link.git_pull(folder, repo),
            RemoteKind::Push => self.link.git_push(folder, repo),
            RemoteKind::Sync => self.link.git_sync(folder, repo),
        }
        cx.notify();
    }

    fn open_git_branches(&mut self, repo: String, cx: &mut Context<Self>) {
        if self.git.branch_open.as_deref() == Some(repo.as_str()) {
            self.git.branch_open = None;
            cx.notify();
            return;
        }
        self.git.branch_open = Some(repo.clone());
        if let Some(folder) = self.active_folder().map(str::to_owned) {
            self.link.git_branches(folder, repo);
        }
        cx.notify();
    }

    fn checkout_git(&mut self, repo: String, name: String, create: bool, cx: &mut Context<Self>) {
        if !valid_git_ref(&name) {
            self.git.error = "That branch name is not valid.".to_string();
            cx.notify();
            return;
        }
        let Some(folder) = self.active_folder().map(str::to_owned) else {
            return;
        };
        self.git.busy.insert(repo.clone());
        self.git.branch_open = None;
        self.link.git_checkout(folder, repo, name, create);
        cx.notify();
    }

    fn open_git_file_diff(
        &mut self,
        repo: String,
        path: String,
        staged: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(folder) = self.active_folder().map(str::to_owned) else {
            return;
        };
        self.diff_source = DiffSource::Git;
        self.git.diff_title = path.clone();
        self.git.diff_error.clear();
        self.link
            .git_diff(folder, repo, path, staged, String::new());
        cx.emit(DeskEvent::OpenDiff);
        cx.notify();
    }

    fn open_git_commit_diff(&mut self, repo: String, sha: String, cx: &mut Context<Self>) {
        let Some(folder) = self.active_folder().map(str::to_owned) else {
            return;
        };
        self.diff_source = DiffSource::Git;
        self.git.diff_title = sha.chars().take(12).collect();
        self.git.diff_error.clear();
        self.link.git_diff(folder, repo, String::new(), false, sha);
        cx.emit(DeskEvent::OpenDiff);
        cx.notify();
    }

    fn toggle_git_graph(&mut self, cx: &mut Context<Self>) {
        self.git.graph_open = !self.git.graph_open;
        if self.git.graph_open {
            self.request_git_graph();
        }
        cx.notify();
    }

    fn set_git_graph_repo(&mut self, repo: String, cx: &mut Context<Self>) {
        self.git.graph_repo = Some(repo);
        self.git.graph_open = true;
        self.request_git_graph();
        cx.notify();
    }

    fn set_git_graph_filter(&mut self, filter: String, cx: &mut Context<Self>) {
        self.git.graph_filter = filter;
        self.request_git_graph();
        cx.notify();
    }

    fn request_git_graph(&mut self) {
        let Some(folder) = self.active_folder().map(str::to_owned) else {
            return;
        };
        let Some(repo) = self
            .git
            .graph_repo
            .clone()
            .or_else(|| self.git.repos.first().map(|info| info.repo.clone()))
        else {
            return;
        };
        self.git.graph_repo = Some(repo.clone());
        self.link
            .git_graph(folder, repo, self.git.graph_filter.clone());
    }

    fn refresh_git_views(&mut self, repo: &str) {
        let Some(folder) = self.active_folder().map(str::to_owned) else {
            return;
        };
        if self.git.branch_open.as_deref() == Some(repo) {
            self.link.git_branches(folder.clone(), repo.to_string());
        }
        if self.git.graph_open && self.git.graph_repo.as_deref() == Some(repo) {
            self.link
                .git_graph(folder, repo.to_string(), self.git.graph_filter.clone());
        }
    }
}

enum PathKind {
    Stage,
    Unstage,
    Discard,
}

enum RemoteKind {
    Fetch,
    Pull,
    Push,
    Sync,
}
