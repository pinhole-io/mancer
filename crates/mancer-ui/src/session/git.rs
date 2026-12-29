use super::terminal::ordered_terminal;
use super::*;

impl Link {
    pub(crate) fn git_repos(&self, folder: String) {
        let _ = self.commands.send(Command::GitRepos { folder });
    }

    pub(crate) fn git_status(&self, folder: String, repo: String) {
        let _ = self.commands.send(Command::GitStatus { folder, repo });
    }

    pub(crate) fn git_stage(&self, folder: String, repo: String, paths: Vec<String>) {
        let _ = self.commands.send(Command::GitStage {
            folder,
            repo,
            paths,
        });
    }

    pub(crate) fn git_unstage(&self, folder: String, repo: String, paths: Vec<String>) {
        let _ = self.commands.send(Command::GitUnstage {
            folder,
            repo,
            paths,
        });
    }

    pub(crate) fn git_discard(&self, folder: String, repo: String, paths: Vec<String>) {
        let _ = self.commands.send(Command::GitDiscard {
            folder,
            repo,
            paths,
        });
    }

    pub(crate) fn git_diff(
        &self,
        folder: String,
        repo: String,
        path: String,
        staged: bool,
        sha: String,
    ) {
        let _ = self.commands.send(Command::GitDiff {
            folder,
            repo,
            path,
            staged,
            sha,
        });
    }

    pub(crate) fn git_commit(
        &self,
        folder: String,
        repo: String,
        message: String,
        amend: bool,
        stage_all: bool,
    ) {
        let _ = self.commands.send(Command::GitCommit {
            folder,
            repo,
            message,
            amend,
            stage_all,
        });
    }

    pub(crate) fn git_sync(&self, folder: String, repo: String) {
        let _ = self.commands.send(Command::GitSync { folder, repo });
    }

    pub(crate) fn git_fetch(&self, folder: String, repo: String) {
        let _ = self.commands.send(Command::GitFetch { folder, repo });
    }

    pub(crate) fn git_pull(&self, folder: String, repo: String) {
        let _ = self.commands.send(Command::GitPull { folder, repo });
    }

    pub(crate) fn git_push(&self, folder: String, repo: String) {
        let _ = self.commands.send(Command::GitPush { folder, repo });
    }

    pub(crate) fn git_branches(&self, folder: String, repo: String) {
        let _ = self.commands.send(Command::GitBranches { folder, repo });
    }

    pub(crate) fn git_checkout(&self, folder: String, repo: String, name: String, create: bool) {
        let _ = self.commands.send(Command::GitCheckout {
            folder,
            repo,
            name,
            create,
        });
    }

    pub(crate) fn git_graph(&self, folder: String, repo: String, filter: String) {
        let _ = self.commands.send(Command::GitGraph {
            folder,
            repo,
            filter,
        });
    }

    pub(crate) fn git_generate(&self, folder: String, repo: String) {
        let _ = self.commands.send(Command::GitGenerate { folder, repo });
    }
}

pub(crate) fn command_loop(slot: Arc<Slot>, commands: Receiver<Command>, notes: Sender<Note>) {
    while let Ok(command) = commands.recv() {
        if ordered_terminal(&command) {
            run_command(&slot, command, &notes);
            continue;
        }
        let slot = Arc::clone(&slot);
        let notes = notes.clone();
        thread::spawn(move || run_command(&slot, command, &notes));
    }
}

pub(super) fn git_status_note(
    repo: String,
    result: Result<mancer_protocol::GitStatus, mancer_protocol::ProtocolError>,
) -> Note {
    match result {
        Ok(status) => Note::GitStatus(status),
        Err(error) => Note::GitFailed {
            repo,
            message: error.to_string(),
        },
    }
}

/// Accept only bounded `http://` and `https://` URLs with no whitespace or control characters.
pub(crate) fn safe_browser_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.len() > 2048
        || trimmed
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        Some(trimmed.to_string())
    } else {
        None
    }
}

pub(super) fn launch_browser(raw_url: &str) {
    let Some(url) = safe_browser_url(raw_url) else {
        return;
    };
    #[cfg(not(test))]
    {
        let _ = thread::Builder::new()
            .name("mancer-open-url".to_string())
            .spawn(move || {
                open_url_blocking(&url);
            });
    }
    #[cfg(test)]
    {
        let _ = url;
    }
}

#[cfg(not(test))]
pub(super) fn open_url_blocking(url: &str) {
    use std::process::{Command as ProcessCommand, Stdio};
    let programs: [&str; 2] = if cfg!(target_os = "macos") {
        ["open", "xdg-open"]
    } else {
        ["xdg-open", "open"]
    };
    for program in programs {
        let status = ProcessCommand::new(program)
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if status.is_ok() {
            break;
        }
    }
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}
