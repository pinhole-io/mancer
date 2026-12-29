use super::*;

pub(super) fn run_git_command(client: &Client, session: &SessionId, command: Command) -> Note {
    match command {
        Command::GitRepos { folder } => match client.git_repos(&session, &folder) {
            Ok(list) => Note::GitRepos {
                folder,
                repos: list.repos,
            },
            Err(error) => Note::GitFailed {
                repo: String::new(),
                message: error.to_string(),
            },
        },
        Command::GitStatus { folder, repo } => {
            let result = client.git_status(&session, &folder, &repo);
            git_status_note(repo, result)
        }
        Command::GitStage {
            folder,
            repo,
            paths,
        } => {
            let result = client.git_stage(&session, &folder, &repo, &paths);
            git_status_note(repo, result)
        }
        Command::GitUnstage {
            folder,
            repo,
            paths,
        } => {
            let result = client.git_unstage(&session, &folder, &repo, &paths);
            git_status_note(repo, result)
        }
        Command::GitDiscard {
            folder,
            repo,
            paths,
        } => {
            let result = client.git_discard(&session, &folder, &repo, &paths);
            git_status_note(repo, result)
        }
        Command::GitDiff {
            folder,
            repo,
            path,
            staged,
            sha,
        } => match client.git_diff(&session, &folder, &repo, &path, staged, &sha) {
            Ok(diff) => Note::GitDiff(diff),
            Err(error) => Note::GitFailed {
                repo,
                message: error.to_string(),
            },
        },
        Command::GitCommit {
            folder,
            repo,
            message,
            amend,
            stage_all,
        } => {
            let result = client.git_commit(&session, &folder, &repo, &message, amend, stage_all);
            git_status_note(repo, result)
        }
        Command::GitSync { folder, repo } => {
            let result = client.git_sync(&session, &folder, &repo);
            git_status_note(repo, result)
        }
        Command::GitFetch { folder, repo } => {
            let result = client.git_fetch(&session, &folder, &repo);
            git_status_note(repo, result)
        }
        Command::GitPull { folder, repo } => {
            let result = client.git_pull(&session, &folder, &repo);
            git_status_note(repo, result)
        }
        Command::GitPush { folder, repo } => {
            let result = client.git_push(&session, &folder, &repo);
            git_status_note(repo, result)
        }
        Command::GitBranches { folder, repo } => {
            match client.git_branches(&session, &folder, &repo) {
                Ok(list) => Note::GitBranches(list),
                Err(error) => Note::GitFailed {
                    repo,
                    message: error.to_string(),
                },
            }
        }
        Command::GitCheckout {
            folder,
            repo,
            name,
            create,
        } => {
            let result = client.git_checkout(&session, &folder, &repo, &name, create);
            git_status_note(repo, result)
        }
        Command::GitGraph {
            folder,
            repo,
            filter,
        } => match client.git_graph(&session, &folder, &repo, &filter) {
            Ok(graph) => Note::GitGraph(graph),
            Err(error) => Note::GitFailed {
                repo,
                message: error.to_string(),
            },
        },
        Command::GitGenerate { folder, repo } => {
            match client.git_generate_commit_message(&session, &folder, &repo) {
                Ok(message) => Note::GitMessage(message),
                Err(error) => Note::GitFailed {
                    repo,
                    message: error.to_string(),
                },
            }
        }
        // `run_command` routes only the commands above to this helper.
        _ => Note::CallFailed("unsupported command".to_string()),
    }
}
