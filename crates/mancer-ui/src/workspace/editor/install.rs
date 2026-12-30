//! Install a language server from the status bar.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gpui::Task;
use tokio::sync::oneshot;

use super::lsp::{InstallError, Release, install, servers_dir};
use super::*;

const POLL: Duration = Duration::from_millis(250);

enum Install {
    Running { percent: u64, _task: Task<()> },
    Failed(InstallError),
}

/// Installs in progress or failed, by server program.
#[derive(Default)]
pub(super) struct Installs(HashMap<&'static str, Install>);

fn percent(received: u64, size: u64) -> u64 {
    (received.saturating_mul(100) / size.max(1)).min(100)
}

impl CodeEditor {
    fn install_server(&mut self, release: &'static Release, cx: &mut Context<Self>) {
        let program = release.program;
        let installs = &mut self.linting.installs.0;
        if matches!(installs.get(program), Some(Install::Running { .. })) {
            return;
        }
        let Some(root) = servers_dir() else {
            installs.insert(program, Install::Failed(InstallError::NoDataFolder));
            cx.notify();
            return;
        };
        let progress = Arc::new(AtomicU64::new(0));
        let (done, mut result) = oneshot::channel();
        let counter = progress.clone();
        let spawned = std::thread::Builder::new()
            .name("mancer-lsp-install".to_string())
            .spawn(move || {
                let _ = done.send(install(release, &root, &counter));
            });
        if spawned.is_err() {
            installs.insert(program, Install::Failed(InstallError::Download));
            cx.notify();
            return;
        }
        let background = cx.background_executor().clone();
        let task = cx.spawn(async move |editor, cx| {
            loop {
                background.timer(POLL).await;
                let outcome = match result.try_recv() {
                    Ok(outcome) => Some(outcome),
                    Err(oneshot::error::TryRecvError::Empty) => None,
                    Err(oneshot::error::TryRecvError::Closed) => Some(Err(InstallError::Download)),
                };
                let shown = percent(progress.load(Ordering::Relaxed), release.size);
                let alive = editor.update(cx, |editor, cx| {
                    editor.install_progress(program, shown, outcome, cx);
                });
                if alive.is_err() || outcome.is_some() {
                    return;
                }
            }
        });
        installs.insert(
            program,
            Install::Running {
                percent: 0,
                _task: task,
            },
        );
        cx.notify();
    }

    fn install_progress(
        &mut self,
        program: &'static str,
        shown: u64,
        outcome: Option<Result<(), InstallError>>,
        cx: &mut Context<Self>,
    ) {
        let installs = &mut self.linting.installs.0;
        match outcome {
            None => {
                if let Some(Install::Running { percent, .. }) = installs.get_mut(program)
                    && *percent != shown
                {
                    *percent = shown;
                    cx.notify();
                }
            }
            Some(Ok(())) => {
                installs.remove(program);
                self.server_installed(cx);
                cx.notify();
            }
            Some(Err(error)) => {
                installs.insert(program, Install::Failed(error));
                self.status = format!("{program}: {}", error.reason());
                cx.notify();
            }
        }
    }
}

/// The install control for `tab`, when a server is missing.
pub(super) fn install_status(
    editor: &CodeEditor,
    tab: &FileTab,
    cx: &mut Context<CodeEditor>,
) -> Option<AnyElement> {
    let release = editor.install_offer(tab)?;
    let program = release.program;
    let (label, tip) = match editor.linting.installs.0.get(program) {
        Some(Install::Running { percent, .. }) => {
            return Some(
                div()
                    .child(format!("Installing {program} {percent}%"))
                    .into_any_element(),
            );
        }
        Some(Install::Failed(error)) => (
            format!("Install {program} again"),
            format!("{program}: {}", error.reason()),
        ),
        None => (
            format!("Install {program}"),
            format!(
                "Download {program} ({} MB)",
                release.size.div_ceil(1_000_000)
            ),
        ),
    };
    Some(
        button("editor-install-server")
            .label(label)
            .tooltip(tip)
            .xsmall()
            .ghost()
            .on_click(cx.listener(move |editor, _, _, cx| editor.install_server(release, cx)))
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_stays_within_range() {
        assert_eq!(percent(40, 100), 40);
        assert_eq!(percent(200, 100), 100);
        assert_eq!(percent(0, 0), 0);
    }
}
