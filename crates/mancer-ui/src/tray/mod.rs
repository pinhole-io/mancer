//! Waybar tray icon. Right-click lists threads that are working.

use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io::BufReader;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use ksni::blocking::TrayMethods;
use ksni::menu::{MenuItem, StandardItem};
use ksni::{Icon, ToolTip};
use mancer_protocol::{
    BotSummary, Client, PermissionRequest, ServerNotice, SessionId, ThreadRow, TurnSource,
    default_socket_dir, default_socket_path, prepare_socket_dir,
};

use crate::notify::{
    NoticeKind, SystemNotice, build_permission_notice, build_question_notice, build_thread_notice,
    thread_title_from_rows,
};

mod spawn;

#[cfg(test)]
use spawn::restored_bin;
use spawn::{
    current_bin, hold_lock, icon_theme_path, load_icons, menu_text, open_window,
    post_if_window_closed_with, reset_daemon, spawn_detached, spawn_notification, thread_label,
};

const MAX_ROWS: usize = 12;
const POLL: Duration = Duration::from_secs(1);
const EVENT_WAIT: Duration = Duration::from_millis(200);
const MAX_DRAINED_EVENTS: usize = 64;

struct Snapshot {
    connected: bool,
    working: Vec<String>,
    waiting: Vec<String>,
    idle: usize,
}

impl Snapshot {
    fn down() -> Self {
        Self {
            connected: false,
            working: Vec::new(),
            waiting: Vec::new(),
            idle: 0,
        }
    }

    fn from_lists(rows: &[ThreadRow], approvals: &[PermissionRequest]) -> Self {
        let mut working = Vec::new();
        let mut idle = 0;
        let mut extra = 0;
        for row in rows {
            if !row.busy {
                idle += 1;
                continue;
            }
            if working.len() < MAX_ROWS {
                working.push(thread_label(row));
            } else {
                extra += 1;
            }
        }
        if extra > 0 {
            working.push(format!("{extra} more threads"));
        }
        let waiting = approvals
            .iter()
            .take(MAX_ROWS)
            .map(|request| menu_text(&request.title))
            .filter(|label| !label.is_empty())
            .collect();
        Self {
            connected: true,
            working,
            waiting,
            idle,
        }
    }

    fn tooltip(&self) -> String {
        if !self.connected {
            return "The daemon is not running".to_string();
        }
        if self.working.is_empty() {
            return "No thread is working".to_string();
        }
        self.working.join("\n")
    }
}

struct MancerTray {
    snapshot: Snapshot,
    icons: Vec<Icon>,
    theme: String,
}

impl ksni::Tray for MancerTray {
    fn id(&self) -> String {
        "mancer".to_string()
    }

    fn title(&self) -> String {
        "Mancer".to_string()
    }

    fn icon_name(&self) -> String {
        "mancer".to_string()
    }

    fn icon_theme_path(&self) -> String {
        self.theme.clone()
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        self.icons.clone()
    }

    fn status(&self) -> ksni::Status {
        if self.snapshot.waiting.is_empty() {
            ksni::Status::Active
        } else {
            ksni::Status::NeedsAttention
        }
    }

    fn tool_tip(&self) -> ToolTip {
        ToolTip {
            title: "Mancer".to_string(),
            description: self.snapshot.tooltip(),
            ..ToolTip::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        open_window();
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let mut items = Vec::new();
        items.push(label_item("Mancer"));
        items.push(MenuItem::Separator);
        if !self.snapshot.connected {
            items.push(label_item("The daemon is not running"));
        } else if self.snapshot.working.is_empty() {
            items.push(label_item("No thread is working"));
        } else {
            items.push(label_item("Working"));
            for line in &self.snapshot.working {
                items.push(label_item(line));
            }
        }
        if !self.snapshot.waiting.is_empty() {
            items.push(MenuItem::Separator);
            items.push(label_item("Waiting on you"));
            for line in &self.snapshot.waiting {
                items.push(label_item(line));
            }
        }
        if self.snapshot.connected && self.snapshot.idle > 0 {
            items.push(label_item(&format!("Idle threads: {}", self.snapshot.idle)));
        }
        items.push(MenuItem::Separator);
        items.push(
            StandardItem {
                label: "Open Mancer".to_string(),
                enabled: true,
                activate: Box::new(|_| open_window()),
                ..Default::default()
            }
            .into(),
        );
        items.push(
            StandardItem {
                label: "Reset daemon".to_string(),
                enabled: true,
                activate: Box::new(|_| reset_daemon()),
                ..Default::default()
            }
            .into(),
        );
        items.push(
            StandardItem {
                label: "Exit".to_string(),
                enabled: true,
                activate: Box::new(|_| std::process::exit(0)),
                ..Default::default()
            }
            .into(),
        );
        items
    }
}

fn label_item(text: &str) -> MenuItem<MancerTray> {
    StandardItem {
        label: text.to_string(),
        enabled: false,
        ..Default::default()
    }
    .into()
}

/// Start the tray when this window is the first one.
/// A second start exits because the lock is held.
pub(crate) fn ensure() {
    let Some(exe) = current_bin() else {
        return;
    };
    let mut command = Command::new(exe);
    command.arg("--tray");
    spawn_detached(command);
}

/// Own the tray until the process exits.
pub(crate) fn run() {
    let Some(_lock) = hold_lock() else {
        return;
    };
    let tray = MancerTray {
        snapshot: Snapshot::down(),
        icons: load_icons(),
        theme: icon_theme_path(),
    };
    let handle = match tray.assume_sni_available(true).spawn() {
        Ok(handle) => handle,
        Err(error) => {
            eprintln!("mancer: the tray did not start: {error:?}");
            return;
        }
    };
    let mut state = TrayState::new();
    let window_lock = crate::instance::lock_path();
    let mut next_poll = Instant::now();
    loop {
        if Instant::now() >= next_poll || state.client.is_none() {
            let snapshot = state.poll();
            if handle.update(|tray| tray.snapshot = snapshot).is_none() {
                return;
            }
            next_poll = Instant::now() + POLL;
            if state.client.is_none() {
                thread::sleep(POLL);
                continue;
            }
        }
        let Some(connected) = state.client.as_ref() else {
            continue;
        };
        let timeout = next_poll
            .saturating_duration_since(Instant::now())
            .min(EVENT_WAIT);
        match connected.wait_event(timeout) {
            Ok(Some(first)) => {
                let mut notices = vec![first];
                while notices.len() < MAX_DRAINED_EVENTS {
                    match connected.wait_event(Duration::ZERO) {
                        Ok(Some(more)) => notices.push(more),
                        Ok(None) => break,
                        Err(_) => {
                            state.disconnect();
                            let _ = handle.update(|tray| tray.snapshot = Snapshot::down());
                            next_poll = Instant::now() + POLL;
                            break;
                        }
                    }
                }
                let mut refresh = false;
                for notice in notices {
                    if matches!(
                        notice,
                        ServerNotice::PermissionRequested { .. }
                            | ServerNotice::ApprovalResolved { .. }
                            | ServerNotice::QuestionRequested { .. }
                            | ServerNotice::QuestionResolved { .. }
                            | ServerNotice::TakeoverRequested { .. }
                            | ServerNotice::TurnEnded { .. }
                    ) {
                        refresh = true;
                    }
                    if let Some(sys_notice) = state.on_notice(notice) {
                        post_if_window_closed_with(&window_lock, sys_notice, spawn_notification);
                    }
                }
                if refresh && state.client.is_some() {
                    next_poll = Instant::now();
                }
            }
            Ok(None) => {}
            Err(_) => {
                state.disconnect();
                if handle
                    .update(|tray| tray.snapshot = Snapshot::down())
                    .is_none()
                {
                    return;
                }
                next_poll = Instant::now() + POLL;
                thread::sleep(POLL);
            }
        }
    }
}

struct TrayState {
    client: Option<Client>,
    session: Option<SessionId>,
    threads: Vec<ThreadRow>,
    bots: Vec<BotSummary>,
    failed_turns: HashSet<TurnSource>,
}

#[cfg(test)]
mod tests;
