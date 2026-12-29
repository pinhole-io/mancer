use super::optional::{optional_bool, required_str};
use super::*;

pub(super) fn git_repo_params(params: &Value) -> Result<(SessionId, String, String), String> {
    let (session_id, folder) = folder_params(params)?;
    let repo = params
        .get("repo")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if !valid_workspace_path(&repo) {
        return Err("invalid repo".to_string());
    }
    Ok((session_id, folder, repo))
}

pub(super) fn git_paths_params(
    params: &Value,
) -> Result<(SessionId, String, String, Vec<String>), String> {
    let (session_id, folder, repo) = git_repo_params(params)?;
    let paths = match params.get("paths") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => {
            if items.len() > MAX_GIT_PATHS {
                return Err("too many paths".to_string());
            }
            let mut paths = Vec::new();
            for item in items {
                let path = item
                    .as_str()
                    .ok_or_else(|| "invalid path".to_string())?
                    .to_string();
                if path.is_empty() || !valid_workspace_path(&path) {
                    return Err("invalid path".to_string());
                }
                paths.push(path);
            }
            paths
        }
        Some(_) => return Err("invalid paths".to_string()),
    };
    Ok((session_id, folder, repo, paths))
}

pub(super) fn git_diff_params(
    params: &Value,
) -> Result<(SessionId, String, String, String, bool, String), String> {
    let (session_id, folder, repo) = git_repo_params(params)?;
    let path = params
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if !path.is_empty() && !valid_workspace_path(&path) {
        return Err("invalid workspace path".to_string());
    }
    let sha = params
        .get("sha")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if !sha.is_empty() && !valid_git_sha(&sha) {
        return Err("invalid commit".to_string());
    }
    let staged = optional_bool(params, "staged")?;
    Ok((session_id, folder, repo, path, staged, sha))
}

pub(super) fn git_commit_params(
    params: &Value,
) -> Result<(SessionId, String, String, String, bool, bool), String> {
    let (session_id, folder, repo) = git_repo_params(params)?;
    let message = required_str(params, "message")?;
    if message.len() > MAX_COMMIT_MESSAGE || !valid_commit_message(&message) {
        return Err("invalid commit message".to_string());
    }
    Ok((
        session_id,
        folder,
        repo,
        message,
        optional_bool(params, "amend")?,
        optional_bool(params, "stage_all")?,
    ))
}

pub(super) fn git_checkout_params(
    params: &Value,
) -> Result<(SessionId, String, String, String, bool), String> {
    let (session_id, folder, repo) = git_repo_params(params)?;
    let name = required_str(params, "name")?;
    if !valid_git_ref(&name) {
        return Err("invalid branch".to_string());
    }
    Ok((
        session_id,
        folder,
        repo,
        name,
        optional_bool(params, "create")?,
    ))
}

pub(super) fn git_graph_params(
    params: &Value,
) -> Result<(SessionId, String, String, String), String> {
    let (session_id, folder, repo) = git_repo_params(params)?;
    let filter = params
        .get("filter")
        .and_then(Value::as_str)
        .unwrap_or("auto")
        .to_string();
    if filter == "auto" || filter == "all" {
        return Ok((session_id, folder, repo, filter));
    }
    if let Some(name) = filter.strip_prefix("branch:")
        && valid_git_ref(name)
    {
        return Ok((session_id, folder, repo, filter));
    }
    Err("invalid graph filter".to_string())
}
