use super::client::unknown_method;
use super::*;

pub(super) fn decode_workspace_frame(id: u64, method: &str, params: &Value) -> ClientFrame {
    match method {
        METHOD_FS_LIST => match fs_path_params(params) {
            Ok((session_id, folder, path)) => ClientFrame::FsList {
                id,
                session_id,
                folder,
                path,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_FS_READ => match fs_path_params(params) {
            Ok((session_id, folder, path)) => ClientFrame::FsRead {
                id,
                session_id,
                folder,
                path,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_FS_WRITE => match fs_write_params(params) {
            Ok((session_id, folder, path, text, expected_version)) => ClientFrame::FsWrite {
                id,
                session_id,
                folder,
                path,
                text,
                expected_version,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_TERMINAL_OPEN => match terminal_open_params(params) {
            Ok((session_id, folder, cols, rows)) => ClientFrame::TerminalOpen {
                id,
                session_id,
                folder,
                cols,
                rows,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_TERMINAL_WRITE => match terminal_write_params(params) {
            Ok((session_id, terminal_id, data)) => ClientFrame::TerminalWrite {
                id,
                session_id,
                terminal_id,
                data,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_TERMINAL_RESIZE => match terminal_resize_params(params) {
            Ok((session_id, terminal_id, cols, rows)) => ClientFrame::TerminalResize {
                id,
                session_id,
                terminal_id,
                cols,
                rows,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_TERMINAL_CLOSE => match terminal_id_params(params) {
            Ok((session_id, terminal_id)) => ClientFrame::TerminalClose {
                id,
                session_id,
                terminal_id,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_GIT_REPOS => match folder_params(params) {
            Ok((session_id, folder)) => ClientFrame::GitRepos {
                id,
                session_id,
                folder,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_GIT_STATUS => match git_repo_params(params) {
            Ok((session_id, folder, repo)) => ClientFrame::GitStatus {
                id,
                session_id,
                folder,
                repo,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_GIT_STAGE => match git_paths_params(params) {
            Ok((session_id, folder, repo, paths)) => ClientFrame::GitStage {
                id,
                session_id,
                folder,
                repo,
                paths,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_GIT_UNSTAGE => match git_paths_params(params) {
            Ok((session_id, folder, repo, paths)) => ClientFrame::GitUnstage {
                id,
                session_id,
                folder,
                repo,
                paths,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_GIT_DISCARD => match git_paths_params(params) {
            Ok((session_id, folder, repo, paths)) => ClientFrame::GitDiscard {
                id,
                session_id,
                folder,
                repo,
                paths,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_GIT_DIFF => match git_diff_params(params) {
            Ok((session_id, folder, repo, path, staged, sha)) => ClientFrame::GitDiff {
                id,
                session_id,
                folder,
                repo,
                path,
                staged,
                sha,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_GIT_COMMIT => match git_commit_params(params) {
            Ok((session_id, folder, repo, message, amend, stage_all)) => ClientFrame::GitCommit {
                id,
                session_id,
                folder,
                repo,
                message,
                amend,
                stage_all,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_GIT_SYNC => match git_repo_params(params) {
            Ok((session_id, folder, repo)) => ClientFrame::GitSync {
                id,
                session_id,
                folder,
                repo,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_GIT_FETCH => match git_repo_params(params) {
            Ok((session_id, folder, repo)) => ClientFrame::GitFetch {
                id,
                session_id,
                folder,
                repo,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_GIT_PULL => match git_repo_params(params) {
            Ok((session_id, folder, repo)) => ClientFrame::GitPull {
                id,
                session_id,
                folder,
                repo,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_GIT_PUSH => match git_repo_params(params) {
            Ok((session_id, folder, repo)) => ClientFrame::GitPush {
                id,
                session_id,
                folder,
                repo,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_GIT_BRANCHES => match git_repo_params(params) {
            Ok((session_id, folder, repo)) => ClientFrame::GitBranches {
                id,
                session_id,
                folder,
                repo,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_GIT_CHECKOUT => match git_checkout_params(params) {
            Ok((session_id, folder, repo, name, create)) => ClientFrame::GitCheckout {
                id,
                session_id,
                folder,
                repo,
                name,
                create,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_GIT_GRAPH => match git_graph_params(params) {
            Ok((session_id, folder, repo, filter)) => ClientFrame::GitGraph {
                id,
                session_id,
                folder,
                repo,
                filter,
            },
            Err(message) => reject_params(id, message),
        },
        METHOD_WORKTREE_GET => match session_params(params) {
            Ok(session_id) => ClientFrame::WorktreeGet { id, session_id },
            Err(message) => reject_params(id, message),
        },
        METHOD_WORKTREE_CLEANUP => match session_params(params) {
            Ok(session_id) => ClientFrame::WorktreeCleanup { id, session_id },
            Err(message) => reject_params(id, message),
        },
        METHOD_GIT_GENERATE_COMMIT_MESSAGE => match git_repo_params(params) {
            Ok((session_id, folder, repo)) => ClientFrame::GitGenerateCommitMessage {
                id,
                session_id,
                folder,
                repo,
            },
            Err(message) => reject_params(id, message),
        },
        _ => unknown_method(id),
    }
}
