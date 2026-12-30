use super::run_git_command::run_git_command;
use super::run_settings_command::run_settings_command;
use super::*;

pub(crate) fn run_command(slot: &Slot, command: Command, notes: &Sender<Note>) {
    let client = lock(&slot.client).clone();
    let session = lock(&slot.session).clone();
    let (Some(client), Some(session)) = (client, session) else {
        let message = "The daemon has no session yet.".to_string();
        let note = match command {
            Command::Prompt { target, .. } | Command::Build { target, .. } => {
                Note::PromptFailed { target, message }
            }
            Command::Decide(request_id, _) => Note::DecideFailed {
                request_id,
                message,
            },
            Command::Answer(request_id, _) => Note::AnswerFailed {
                request_id,
                message,
            },
            Command::Open { ticket, .. } => Note::OpenFailed { ticket, message },
            Command::BotSave(_) | Command::BotDelete(_) => Note::BotFailed(message),
            Command::TerminalOpen { .. }
            | Command::TerminalWrite { .. }
            | Command::TerminalResize { .. }
            | Command::TerminalClose(_) => Note::TerminalFailed(message),
            _ => Note::CallFailed(message),
        };
        let _ = notes.send(note);
        return;
    };
    let note = match command {
        Command::Prompt {
            target,
            text,
            resume_user,
        } => match client.prompt_from(&session, &target, &text, resume_user) {
            Ok(()) => Note::PromptDone { target },
            Err(error) => Note::PromptFailed {
                target,
                message: error.to_string(),
            },
        },
        Command::Cancel { target } => match client.cancel(&session, &target) {
            Ok(()) => Note::Cancelled { target },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::Decide(request_id, decision) => {
            match client.decide(&session, &request_id, decision) {
                Ok(()) => Note::Decided {
                    request_id,
                    decision,
                },
                Err(error) => Note::DecideFailed {
                    request_id,
                    message: error.to_string(),
                },
            }
        }
        Command::Approvals => match client.approvals(&session) {
            Ok(rows) => Note::Approvals(rows),
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::Answer(request_id, answer) => {
            match client.answer(&session, &request_id, &answer) {
                Ok(()) => Note::Answered { request_id },
                Err(error) => Note::AnswerFailed {
                    request_id,
                    message: error.to_string(),
                },
            }
        }
        Command::Questions => match client.questions(&session) {
            Ok(rows) => Note::Questions(rows),
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::Open {
            target,
            folder,
            workspace,
            ticket,
        } => {
            match client.open_workspace(&session, &target, folder.as_deref(), workspace.as_ref()) {
                Ok(opened) => Note::Opened {
                    opened: fill_opened_log(&client, &session, opened),
                    ticket,
                },
                Err(error) => Note::OpenFailed {
                    ticket,
                    message: error.to_string(),
                },
            }
        }
        Command::Refresh => match client.threads(&session) {
            Ok(rows) => Note::Threads(rows),
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::Model { target, model } => match client.set_model(&session, &target, &model) {
            Ok(list) => Note::Models { target, list },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::Build {
            target,
            model,
            text,
        } => 'build: {
            if !model.is_empty() {
                match client.set_model(&session, &target, &model) {
                    Ok(list) => {
                        let _ = notes.send(Note::Models {
                            target: target.clone(),
                            list,
                        });
                    }
                    Err(error) => break 'build Note::CallFailed(error.to_string()),
                }
            }
            match client.prompt(&session, &target, &text) {
                Ok(()) => Note::PromptDone { target },
                Err(error) => Note::PromptFailed {
                    target,
                    message: error.to_string(),
                },
            }
        }
        Command::Thinking { target, level } => match client.set_thinking(&session, &target, &level)
        {
            Ok(()) => Note::Thinking { target, level },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::Models { target } => match client.models(&session, &target) {
            Ok(list) => Note::Models { target, list },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::Paths { folder, query } => match client.paths(&session, &folder, &query) {
            Ok(paths) => Note::Paths {
                folder,
                query,
                paths,
            },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::Delete { target } => match client.delete_thread(&session, &target) {
            Ok(opened) => Note::Deleted {
                target,
                opened: opened.map(|opened| fill_opened_log(&client, &session, opened)),
            },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::Clear { target } => match client.clear_thread(&session, &target) {
            Ok(opened) => Note::Cleared {
                previous: target,
                opened: fill_opened_log(&client, &session, opened),
            },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        command @ (Command::ConfigGet
        | Command::ConfigSet(..)
        | Command::FeaturesGet
        | Command::FeaturesSet(..)
        | Command::PermissionsGet
        | Command::PermissionsSet(..)
        | Command::RulesList
        | Command::RulesPut { .. }
        | Command::RulesDelete(..)
        | Command::SetupSave(..)) => run_settings_command(&client, &session, command),
        Command::BotList => match client.bots(&session) {
            Ok(rows) => Note::Bots(rows),
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::BotSave(bot) => match client.bot_save(&session, &bot) {
            Ok(summary) => Note::BotSaved(summary),
            Err(error) => Note::BotFailed(error.to_string()),
        },
        Command::BotDelete(bot_id) => match client.bot_delete(&session, &bot_id) {
            Ok(()) => Note::BotDeleted(bot_id),
            Err(error) => Note::BotFailed(error.to_string()),
        },
        Command::BotWake { bot_id, prompt } => {
            match client.bot_wake(&session, &bot_id, prompt.as_deref()) {
                Ok(()) => match client.bots(&session) {
                    Ok(rows) => Note::Bots(rows),
                    Err(error) => Note::CallFailed(error.to_string()),
                },
                Err(error) => Note::CallFailed(error.to_string()),
            }
        }
        Command::BotPause(bot_id) => match client.bot_pause(&session, &bot_id) {
            Ok(()) => match client.bots(&session) {
                Ok(rows) => Note::Bots(rows),
                Err(error) => Note::CallFailed(error.to_string()),
            },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::BotLiveView {
            bot_id,
            interactive,
        } => match client.bot_live_view(&session, &bot_id, interactive) {
            Ok(opened) => {
                launch_browser(&opened.view_url);
                Note::LiveViewOpened { bot_id, opened }
            }
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::BotReleaseTakeover(bot_id) => {
            match client.bot_release_takeover(&session, &bot_id) {
                Ok(()) => Note::TakeoverReleased(bot_id),
                Err(error) => Note::CallFailed(error.to_string()),
            }
        }
        Command::Services => match client.services(&session) {
            Ok(rows) => Note::Services(rows),
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::ServiceLogs(id) => match client.service_logs(&session, &id) {
            Ok(text) => Note::ServiceLogs { id, text },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::ServiceStop(id) => match client.service_stop(&session, &id) {
            Ok(()) => match client.services(&session) {
                Ok(rows) => Note::Services(rows),
                Err(error) => Note::CallFailed(error.to_string()),
            },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::ServiceRestart(id) => match client.service_restart(&session, &id) {
            Ok(()) => match client.services(&session) {
                Ok(rows) => Note::Services(rows),
                Err(error) => Note::CallFailed(error.to_string()),
            },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::ServiceSet { id, restart } => match client.service_set(&session, &id, restart) {
            Ok(_) => match client.services(&session) {
                Ok(rows) => Note::Services(rows),
                Err(error) => Note::CallFailed(error.to_string()),
            },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::ReviewDiff { folder, id } => match client.review_diff(&session, &folder, &id) {
            Ok(text) => Note::ReviewDiff { id, text },
            Err(error) => Note::ReviewFailed {
                id,
                message: error.to_string(),
            },
        },
        Command::WorktreeGet => match client.worktree_config(&session) {
            Ok(config) => Note::Worktrees(config),
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::WorktreeCleanup => match client.worktree_cleanup(&session) {
            Ok(removed) => Note::WorktreeCleaned(removed),
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::ReviewAccept { folder, id } => {
            match client.review_accept(&session, &folder, &id) {
                Ok(_url) => match client.reviews(&session, &folder) {
                    Ok(rows) => Note::Reviews(rows),
                    Err(error) => Note::ReviewFailed {
                        id,
                        message: error.to_string(),
                    },
                },
                Err(error) => Note::ReviewFailed {
                    id,
                    message: error.to_string(),
                },
            }
        }
        Command::ReviewToss { folder, id } => match client.review_toss(&session, &folder, &id) {
            Ok(()) => match client.reviews(&session, &folder) {
                Ok(rows) => Note::Reviews(rows),
                Err(error) => Note::ReviewFailed {
                    id,
                    message: error.to_string(),
                },
            },
            Err(error) => Note::ReviewFailed {
                id,
                message: error.to_string(),
            },
        },
        Command::Reviews { folder } => match client.reviews(&session, &folder) {
            Ok(rows) => Note::Reviews(rows),
            Err(error) => Note::ReviewFailed {
                id: String::new(),
                message: error.to_string(),
            },
        },
        Command::Jobs => match client.jobs(&session) {
            Ok(rows) => Note::Jobs(rows),
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::JobRun(id) => match client.job_run(&session, &id) {
            Ok(()) => match client.jobs(&session) {
                Ok(rows) => Note::Jobs(rows),
                Err(error) => Note::CallFailed(error.to_string()),
            },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::JobPause(id) => match client.job_pause(&session, &id) {
            Ok(()) => match client.jobs(&session) {
                Ok(rows) => Note::Jobs(rows),
                Err(error) => Note::CallFailed(error.to_string()),
            },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::JobResume(id) => match client.job_resume(&session, &id) {
            Ok(()) => match client.jobs(&session) {
                Ok(rows) => Note::Jobs(rows),
                Err(error) => Note::CallFailed(error.to_string()),
            },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::JobSave(draft) => match client.job_save(&session, &draft) {
            Ok(()) => match client.jobs(&session) {
                Ok(rows) => Note::JobSaved(rows),
                Err(error) => Note::CallFailed(error.to_string()),
            },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::JobRemove(id) => match client.job_remove(&session, &id) {
            Ok(()) => match client.jobs(&session) {
                Ok(rows) => Note::JobSaved(rows),
                Err(error) => Note::CallFailed(error.to_string()),
            },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::FsList { folder, path } => match client.fs_list(&session, &folder, &path) {
            Ok(list) => Note::FsListed {
                root: list.root,
                path: list.path,
                entries: list.entries,
            },
            Err(error) => Note::FsFailed {
                path,
                message: error.to_string(),
            },
        },
        Command::FsRead { folder, path } => match client.fs_read(&session, &folder, &path) {
            Ok(file) => Note::FsRead(file),
            Err(error) => Note::FsFailed {
                path,
                message: error.to_string(),
            },
        },
        Command::FsWrite {
            folder,
            path,
            text,
            version,
        } => match client.fs_write(&session, &folder, &path, &text, version.as_deref()) {
            Ok(written) => Note::FsWritten(written),
            Err(error) => Note::FsFailed {
                path,
                message: error.to_string(),
            },
        },
        Command::TerminalOpen { folder, cols, rows } => {
            match client.terminal_open(&session, &folder, cols, rows) {
                Ok(opened) => Note::TerminalOpened {
                    terminal_id: opened.terminal_id,
                    cwd: opened.cwd,
                },
                Err(error) => Note::TerminalFailed(error.to_string()),
            }
        }
        Command::TerminalWrite { terminal_id, data } => {
            match client.terminal_write(&session, &terminal_id, &data) {
                Ok(()) => return,
                Err(error) => Note::TerminalFailed(error.to_string()),
            }
        }
        Command::TerminalResize {
            terminal_id,
            cols,
            rows,
        } => match client.terminal_resize(&session, &terminal_id, cols, rows) {
            Ok(()) => return,
            Err(error) => Note::TerminalFailed(error.to_string()),
        },
        Command::TerminalClose(terminal_id) => {
            match client.terminal_close(&session, &terminal_id) {
                Ok(()) => return,
                Err(error) => Note::TerminalFailed(error.to_string()),
            }
        }
        command @ (Command::GitRepos { .. }
        | Command::GitStatus { .. }
        | Command::GitStage { .. }
        | Command::GitUnstage { .. }
        | Command::GitDiscard { .. }
        | Command::GitDiff { .. }
        | Command::GitCommit { .. }
        | Command::GitSync { .. }
        | Command::GitFetch { .. }
        | Command::GitPull { .. }
        | Command::GitPush { .. }
        | Command::GitBranches { .. }
        | Command::GitCheckout { .. }
        | Command::GitGraph { .. }
        | Command::GitGenerate { .. }) => run_git_command(&client, &session, command),
    };
    let _ = notes.send(note);
}
