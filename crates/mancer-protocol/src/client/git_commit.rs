use super::*;

impl Client {
    /// Repositories under `folder`, including the repository that contains it.
    pub fn git_repos(
        &self,
        session: &SessionId,
        folder: &str,
    ) -> Result<GitRepoList, ProtocolError> {
        let value = self.call(
            METHOD_GIT_REPOS,
            json!({ "session_id": session.as_str(), "folder": folder }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    /// Branch and file status for one repository key.
    pub fn git_status(
        &self,
        session: &SessionId,
        folder: &str,
        repo: &str,
    ) -> Result<GitStatus, ProtocolError> {
        self.git_status_call(METHOD_GIT_STATUS, session, folder, repo, json!({}))
    }

    /// Stage `paths`. An empty list stages every change.
    pub fn git_stage(
        &self,
        session: &SessionId,
        folder: &str,
        repo: &str,
        paths: &[String],
    ) -> Result<GitStatus, ProtocolError> {
        self.git_paths_call(METHOD_GIT_STAGE, session, folder, repo, paths)
    }

    /// Unstage `paths`. An empty list unstages every change.
    pub fn git_unstage(
        &self,
        session: &SessionId,
        folder: &str,
        repo: &str,
        paths: &[String],
    ) -> Result<GitStatus, ProtocolError> {
        self.git_paths_call(METHOD_GIT_UNSTAGE, session, folder, repo, paths)
    }

    /// Restore tracked files and delete untracked files.
    pub fn git_discard(
        &self,
        session: &SessionId,
        folder: &str,
        repo: &str,
        paths: &[String],
    ) -> Result<GitStatus, ProtocolError> {
        self.git_paths_call(METHOD_GIT_DISCARD, session, folder, repo, paths)
    }

    /// Diff one worktree path, or one commit when `sha` is set.
    pub fn git_diff(
        &self,
        session: &SessionId,
        folder: &str,
        repo: &str,
        path: &str,
        staged: bool,
        sha: &str,
    ) -> Result<GitDiff, ProtocolError> {
        let value = self.call(
            METHOD_GIT_DIFF,
            json!({
                "session_id": session.as_str(),
                "folder": folder,
                "repo": repo,
                "path": path,
                "staged": staged,
                "sha": sha,
            }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    /// Commit staged changes. `stage_all` stages the worktree first.
    pub fn git_commit(
        &self,
        session: &SessionId,
        folder: &str,
        repo: &str,
        message: &str,
        amend: bool,
        stage_all: bool,
    ) -> Result<GitStatus, ProtocolError> {
        let value = self.call(
            METHOD_GIT_COMMIT,
            json!({
                "session_id": session.as_str(),
                "folder": folder,
                "repo": repo,
                "message": message,
                "amend": amend,
                "stage_all": stage_all,
            }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    /// Fetch, fast-forward, then push.
    pub fn git_sync(
        &self,
        session: &SessionId,
        folder: &str,
        repo: &str,
    ) -> Result<GitStatus, ProtocolError> {
        self.git_status_call(METHOD_GIT_SYNC, session, folder, repo, json!({}))
    }

    /// Fetch remotes for one repository.
    pub fn git_fetch(
        &self,
        session: &SessionId,
        folder: &str,
        repo: &str,
    ) -> Result<GitStatus, ProtocolError> {
        self.git_status_call(METHOD_GIT_FETCH, session, folder, repo, json!({}))
    }

    /// Fast-forward the current branch.
    pub fn git_pull(
        &self,
        session: &SessionId,
        folder: &str,
        repo: &str,
    ) -> Result<GitStatus, ProtocolError> {
        self.git_status_call(METHOD_GIT_PULL, session, folder, repo, json!({}))
    }

    /// Push the current branch.
    pub fn git_push(
        &self,
        session: &SessionId,
        folder: &str,
        repo: &str,
    ) -> Result<GitStatus, ProtocolError> {
        self.git_status_call(METHOD_GIT_PUSH, session, folder, repo, json!({}))
    }

    /// Local and remote branches.
    pub fn git_branches(
        &self,
        session: &SessionId,
        folder: &str,
        repo: &str,
    ) -> Result<GitBranchList, ProtocolError> {
        let value = self.call(
            METHOD_GIT_BRANCHES,
            json!({ "session_id": session.as_str(), "folder": folder, "repo": repo }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    /// Switch to `name`, or create it when `create` is set.
    pub fn git_checkout(
        &self,
        session: &SessionId,
        folder: &str,
        repo: &str,
        name: &str,
        create: bool,
    ) -> Result<GitStatus, ProtocolError> {
        let value = self.call(
            METHOD_GIT_CHECKOUT,
            json!({
                "session_id": session.as_str(),
                "folder": folder,
                "repo": repo,
                "name": name,
                "create": create,
            }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    /// Commit graph. `filter` is `auto`, `all`, or `branch:<name>`.
    pub fn git_graph(
        &self,
        session: &SessionId,
        folder: &str,
        repo: &str,
        filter: &str,
    ) -> Result<GitGraph, ProtocolError> {
        let value = self.call(
            METHOD_GIT_GRAPH,
            json!({
                "session_id": session.as_str(),
                "folder": folder,
                "repo": repo,
                "filter": filter,
            }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    /// Ask the model for a commit message from the current diff.
    pub fn git_generate_commit_message(
        &self,
        session: &SessionId,
        folder: &str,
        repo: &str,
    ) -> Result<GitCommitMessage, ProtocolError> {
        let value = self.call(
            METHOD_GIT_GENERATE_COMMIT_MESSAGE,
            json!({ "session_id": session.as_str(), "folder": folder, "repo": repo }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub(super) fn git_status_call(
        &self,
        method: &str,
        session: &SessionId,
        folder: &str,
        repo: &str,
        extra: serde_json::Value,
    ) -> Result<GitStatus, ProtocolError> {
        let mut params = json!({
            "session_id": session.as_str(),
            "folder": folder,
            "repo": repo,
        });
        if let (Some(params), Some(extra)) = (params.as_object_mut(), extra.as_object()) {
            for (key, value) in extra {
                params.insert(key.clone(), value.clone());
            }
        }
        let value = self.call(method, params)?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub(super) fn git_paths_call(
        &self,
        method: &str,
        session: &SessionId,
        folder: &str,
        repo: &str,
        paths: &[String],
    ) -> Result<GitStatus, ProtocolError> {
        self.git_status_call(method, session, folder, repo, json!({ "paths": paths }))
    }

    pub fn jobs(&self, session: &SessionId) -> Result<JobList, ProtocolError> {
        let value = self.call(METHOD_JOB_LIST, json!({ "session_id": session.as_str() }))?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }
}
