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

impl TrayState {
    fn new() -> Self {
        Self {
            client: None,
            session: None,
            threads: Vec::new(),
            bots: Vec::new(),
            failed_turns: HashSet::new(),
        }
    }

    fn disconnect(&mut self) {
        self.client = None;
        self.session = None;
        self.failed_turns.clear();
    }

    fn poll(&mut self) -> Snapshot {
        if self.client.is_none() {
            self.client = Client::connect(&default_socket_path()).ok();
            self.session = None;
            self.failed_turns.clear();
        }
        let Some(connected) = self.client.as_ref() else {
            return Snapshot::down();
        };
        if self.session.is_none() {
            match connected.session_start() {
                Ok(started) => self.session = Some(started.session_id),
                Err(_) => {
                    self.disconnect();
                    return Snapshot::down();
                }
            }
        }
        let Some(current) = self.session.as_ref() else {
            return Snapshot::down();
        };
        let rows = match connected.threads(current) {
            Ok(rows) => rows,
            Err(_) => {
                self.disconnect();
                return Snapshot::down();
            }
        };
        self.threads = rows;
        if let Ok(bots) = connected.bots(current) {
            self.bots = bots;
        }
        let approvals = connected.approvals(current).unwrap_or_default();
        Snapshot::from_lists(&self.threads, &approvals)
    }

    fn on_notice(&mut self, notice: ServerNotice) -> Option<SystemNotice> {
        match notice {
            ServerNotice::TurnStarted { source, .. }
            | ServerNotice::Assistant { source, .. }
            | ServerNotice::Thinking { source, .. }
            | ServerNotice::Tool { source, .. } => {
                self.failed_turns.remove(&source);
                None
            }
            ServerNotice::BotChanged { bot } => {
                if let Some(existing) = self
                    .bots
                    .iter_mut()
                    .find(|item| item.config.id == bot.config.id)
                {
                    *existing = bot;
                } else {
                    self.bots.push(bot);
                }
                None
            }
            ServerNotice::PermissionRequested { request } => {
                let title = request
                    .source
                    .as_turn_source()
                    .as_ref()
                    .and_then(|source| thread_title_from_rows(&self.threads, source));
                Some(build_permission_notice(&request, title, &self.bots))
            }
            ServerNotice::QuestionRequested { request } => {
                let title = request
                    .source
                    .as_turn_source()
                    .as_ref()
                    .and_then(|source| thread_title_from_rows(&self.threads, source));
                Some(build_question_notice(&request, title, &self.bots))
            }
            ServerNotice::TakeoverRequested {
                bot_id, thread_id, ..
            } => {
                let target = TurnSource::Bot {
                    bot_id,
                    thread_id: if thread_id.is_empty() {
                        "main".to_string()
                    } else {
                        thread_id
                    },
                };
                let title = thread_title_from_rows(&self.threads, &target);
                Some(build_thread_notice(
                    NoticeKind::Takeover,
                    &target,
                    title,
                    &self.bots,
                ))
            }
            ServerNotice::Error {
                source: Some(source),
                ..
            } => {
                self.failed_turns.insert(source.clone());
                let title = thread_title_from_rows(&self.threads, &source);
                Some(build_thread_notice(
                    NoticeKind::Failed,
                    &source,
                    title,
                    &self.bots,
                ))
            }
            ServerNotice::TurnEnded { source } => {
                if self.failed_turns.remove(&source) {
                    return None;
                }
                let title = thread_title_from_rows(&self.threads, &source);
                Some(build_thread_notice(
                    NoticeKind::Finished,
                    &source,
                    title,
                    &self.bots,
                ))
            }
            _ => None,
        }
    }
}

fn post_if_window_closed_with(
    lock_path: &Path,
    notice: SystemNotice,
    poster: impl FnOnce(SystemNotice),
) -> bool {
    if !crate::instance::window_lock_is_free_at(lock_path) {
        return false;
    }
    poster(notice);
    true
}

fn spawn_notification(notice: SystemNotice) {
    let mut builder = notify_rust::Notification::new();
    builder
        .appname("Mancer")
        .summary(&notice.title)
        .body(&notice.body)
        .icon("mancer")
        .action("default", "default");
    let built = builder.finalize();
    let result = thread::Builder::new()
        .name("tray-notification".to_string())
        .spawn(move || match built.show() {
            Ok(handle) => handle.wait_for_action(|action| {
                if action == "default" {
                    open_window();
                }
            }),
            Err(error) => eprintln!("mancer: failed to show tray notification: {error}"),
        });
    if let Err(error) = result {
        eprintln!("mancer: failed to spawn tray notification thread: {error}");
    }
}

fn hold_lock() -> Option<File> {
    let dir = default_socket_dir();
    prepare_socket_dir(&dir).ok()?;
    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(dir.join("tray.lock"))
        .ok()?;
    match file.try_lock() {
        Ok(()) => Some(file),
        Err(std::fs::TryLockError::WouldBlock) => None,
        Err(std::fs::TryLockError::Error(error)) => {
            eprintln!("mancer: the tray lock failed: {error}");
            None
        }
    }
}

fn open_window() {
    let Some(exe) = current_bin() else {
        return;
    };
    spawn_detached(Command::new(exe));
}

/// Restart the user service. The next poll connects again.
fn reset_daemon() {
    let mut command = Command::new("systemctl");
    command.args(["--user", "restart", "mancerd.service"]);
    spawn_detached(command);
}

/// The running program after `install` replaces the file.
/// Linux then reports the old path with a ` (deleted)` suffix.
fn current_bin() -> Option<PathBuf> {
    restored_bin(&std::env::current_exe().ok()?)
}

fn restored_bin(path: &Path) -> Option<PathBuf> {
    if path.is_file() {
        return Some(path.to_path_buf());
    }
    let text = path.to_string_lossy();
    let trimmed = text.strip_suffix(" (deleted)")?;
    let restored = PathBuf::from(trimmed);
    restored.is_file().then_some(restored)
}

fn spawn_detached(mut command: Command) {
    let child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn();
    match child {
        Ok(mut child) => {
            thread::spawn(move || {
                let _ = child.wait();
            });
        }
        Err(error) => eprintln!("mancer: the program did not start: {error}"),
    }
}

fn icon_theme_path() -> String {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    home.map(|dir| dir.join(".local/share/icons").display().to_string())
        .unwrap_or_default()
}

fn load_icons() -> Vec<Icon> {
    let Some(home) = std::env::var_os("HOME") else {
        return Vec::new();
    };
    let path = PathBuf::from(home).join(".local/share/icons/hicolor/32x32/apps/mancer.png");
    load_png(&path).into_iter().collect()
}

fn load_png(path: &Path) -> Option<Icon> {
    let file = File::open(path).ok()?;
    let decoder = png::Decoder::new(BufReader::new(file));
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let bytes = &buf[..info.buffer_size()];
    let data = match info.color_type {
        png::ColorType::Rgba => rgba_to_argb(bytes)?,
        png::ColorType::Rgb => rgb_to_argb(bytes)?,
        _ => return None,
    };
    Some(Icon {
        width: i32::try_from(info.width).ok()?,
        height: i32::try_from(info.height).ok()?,
        data,
    })
}

fn rgba_to_argb(bytes: &[u8]) -> Option<Vec<u8>> {
    if !bytes.len().is_multiple_of(4) {
        return None;
    }
    let mut data = bytes.to_vec();
    for pixel in data.as_chunks_mut::<4>().0 {
        pixel.rotate_right(1);
    }
    Some(data)
}

fn rgb_to_argb(bytes: &[u8]) -> Option<Vec<u8>> {
    if !bytes.len().is_multiple_of(3) {
        return None;
    }
    let mut data = Vec::with_capacity(bytes.len() / 3 * 4);
    for pixel in bytes.as_chunks::<3>().0 {
        data.extend_from_slice(&[255, pixel[0], pixel[1], pixel[2]]);
    }
    Some(data)
}

fn thread_label(row: &ThreadRow) -> String {
    let who = match &row.target {
        TurnSource::Agent { agent, .. } => agent.as_str(),
        TurnSource::Bot { bot_id, .. } => bot_id.as_str(),
        TurnSource::Chief { .. } => "Chief",
    };
    let title = row.title.trim();
    let title = if title.is_empty() {
        row.target.thread_id()
    } else {
        title
    };
    menu_text(&format!("{who}: {title}"))
}

fn menu_text(text: &str) -> String {
    let clipped: String = text.trim().chars().take(80).collect();
    clipped.replace('_', "__")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(title: &str, busy: bool) -> ThreadRow {
        ThreadRow {
            target: TurnSource::Agent {
                agent: "harn".to_string(),
                thread_id: "t1".to_string(),
            },
            title: title.to_string(),
            updated_at: String::new(),
            folder: None,
            busy,
        }
    }

    #[test]
    fn a_busy_thread_is_listed_as_working() {
        let rows = vec![row("Fix the tray", true), row("Idle note", false)];
        let snapshot = Snapshot::from_lists(&rows, &[]);
        assert_eq!(snapshot.working, vec!["harn: Fix the tray".to_string()]);
        assert_eq!(snapshot.idle, 1);
        assert!(snapshot.connected);
        assert_eq!(snapshot.tooltip(), "harn: Fix the tray");
    }

    #[test]
    fn an_underscore_in_a_title_is_escaped() {
        assert_eq!(menu_text("fix_tray"), "fix__tray");
    }

    #[test]
    fn the_menu_ends_with_reset_and_exit() {
        let tray = MancerTray {
            snapshot: Snapshot::down(),
            icons: Vec::new(),
            theme: String::new(),
        };
        let labels: Vec<String> = ksni::Tray::menu(&tray)
            .into_iter()
            .filter_map(|item| match item {
                MenuItem::Standard(item) => Some(item.label),
                _ => None,
            })
            .collect();
        assert!(labels.iter().any(|label| label == "Open Mancer"));
        let tail: Vec<&str> = labels.iter().rev().take(2).map(String::as_str).collect();
        assert_eq!(tail, ["Exit", "Reset daemon"]);
    }

    #[test]
    fn a_disconnected_snapshot_says_the_daemon_is_down() {
        assert_eq!(Snapshot::down().tooltip(), "The daemon is not running");
    }

    #[test]
    fn a_replaced_binary_path_points_at_the_new_file() {
        let dir = std::env::temp_dir().join(format!("mancer-bin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_else(|error| panic!("{error:?}"));
        let bin = dir.join("mancer");
        std::fs::write(&bin, b"x").unwrap_or_else(|error| panic!("{error:?}"));
        let deleted = PathBuf::from(format!("{} (deleted)", bin.display()));
        assert_eq!(restored_bin(&deleted).as_deref(), Some(bin.as_path()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tray_skips_notification_while_window_lock_is_held() {
        let dir = std::env::temp_dir().join(format!("mancer-tray-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_else(|error| panic!("{error:?}"));
        let lock_path = dir.join("window.lock");
        let lock_file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)
            .unwrap_or_else(|error| panic!("{error:?}"));
        lock_file
            .try_lock()
            .unwrap_or_else(|error| panic!("{error:?}"));

        let sample = SystemNotice {
            id: "finished:agent:harn:t1".to_string(),
            title: "Turn finished".to_string(),
            body: "harn: Fix the tray".to_string(),
            target: None,
        };
        let mut posted = Vec::new();
        let sent = post_if_window_closed_with(&lock_path, sample.clone(), |notice| {
            posted.push(notice);
        });
        assert!(!sent);
        assert!(posted.is_empty());

        drop(lock_file);
        let sent = post_if_window_closed_with(&lock_path, sample.clone(), |notice| {
            posted.push(notice);
        });
        assert!(sent);
        assert_eq!(posted, vec![sample]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tray_suppresses_turn_ended_after_error_for_same_thread() {
        let mut state = TrayState::new();
        let source = TurnSource::Agent {
            agent: "harn".to_string(),
            thread_id: "t1".to_string(),
        };
        state.threads = vec![row("Fix the tray", true)];

        let failed = state.on_notice(ServerNotice::Error {
            source: Some(source.clone()),
            message: "boom".to_string(),
        });
        assert_eq!(
            failed.as_ref().map(|item| item.title.as_str()),
            Some("Turn failed")
        );
        assert_eq!(
            failed.as_ref().map(|item| item.body.as_str()),
            Some("harn: Fix the tray")
        );

        let trailing_end = state.on_notice(ServerNotice::TurnEnded {
            source: source.clone(),
        });
        assert!(trailing_end.is_none());

        let next_end = state.on_notice(ServerNotice::TurnEnded { source });
        assert_eq!(
            next_end.as_ref().map(|item| item.title.as_str()),
            Some("Turn finished")
        );
    }

    #[test]
    fn tray_builds_notices_for_approval_and_takeover() {
        use mancer_protocol::{BotId, QuestionRequest, RequestId, RequestSource, ToolKind};

        let mut state = TrayState::new();
        state.threads = vec![row("Fix the tray", true)];

        let approval = state.on_notice(ServerNotice::PermissionRequested {
            request: PermissionRequest {
                id: RequestId::new("req-1").unwrap_or_else(|error| panic!("{error:?}")),
                source: RequestSource::Agent {
                    agent: "harn".to_string(),
                    thread_id: "t1".to_string(),
                },
                kind: ToolKind::Execute,
                title: "Run cargo test".to_string(),
                command: Some("cargo test".to_string()),
                path: None,
                project: None,
                resource: None,
                input: String::new(),
                expires_unix: None,
                requires_human: false,
            },
        });
        assert_eq!(
            approval.as_ref().map(|item| item.title.as_str()),
            Some("Approval needed")
        );

        let question = state.on_notice(ServerNotice::QuestionRequested {
            request: QuestionRequest {
                id: RequestId::new("q-1").unwrap_or_else(|error| panic!("{error:?}")),
                source: RequestSource::Agent {
                    agent: "harn".to_string(),
                    thread_id: "t1".to_string(),
                },
                prompt: "secret prompt".to_string(),
                choices: Vec::new(),
            },
        });
        assert_eq!(
            question.as_ref().map(|item| item.title.as_str()),
            Some("Question waiting")
        );
        assert_eq!(
            question.as_ref().map(|item| item.body.as_str()),
            Some("harn: Fix the tray")
        );
        assert_eq!(
            approval.as_ref().map(|item| item.body.as_str()),
            Some("harn: Fix the tray")
        );

        let bot_id = BotId::new("qa-bot").unwrap_or_else(|error| panic!("{error:?}"));
        let takeover = state.on_notice(ServerNotice::TakeoverRequested {
            bot_id,
            thread_id: "main".to_string(),
            reason: "Captcha".to_string(),
            view_url: "https://example.test".to_string(),
            ws_url: String::new(),
        });
        assert_eq!(
            takeover.as_ref().map(|item| item.title.as_str()),
            Some("Takeover needed")
        );
        assert_eq!(
            takeover.as_ref().map(|item| item.body.as_str()),
            Some("bot:qa-bot needs takeover")
        );
    }
}
