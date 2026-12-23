//! Waybar tray icon. Right-click lists threads that are working.

use std::fs::{File, OpenOptions};
use std::io::BufReader;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

use ksni::blocking::TrayMethods;
use ksni::menu::{MenuItem, StandardItem};
use ksni::{Icon, ToolTip};
use mancer_protocol::{
    Client, PermissionRequest, SessionId, ThreadRow, TurnSource, default_socket_dir,
    default_socket_path, prepare_socket_dir,
};

const MAX_ROWS: usize = 12;
const POLL: Duration = Duration::from_secs(1);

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
    let mut client = None;
    let mut session = None;
    loop {
        let snapshot = poll(&mut client, &mut session);
        if handle.update(|tray| tray.snapshot = snapshot).is_none() {
            return;
        }
        thread::sleep(POLL);
    }
}

fn poll(client: &mut Option<Client>, session: &mut Option<SessionId>) -> Snapshot {
    if client.is_none() {
        *client = Client::connect(&default_socket_path()).ok();
        *session = None;
    }
    let Some(connected) = client.as_ref() else {
        return Snapshot::down();
    };
    if session.is_none() {
        match connected.session_start() {
            Ok(started) => *session = Some(started.session_id),
            Err(_) => {
                *client = None;
                *session = None;
                return Snapshot::down();
            }
        }
    }
    let Some(current) = session.as_ref() else {
        return Snapshot::down();
    };
    let rows = match connected.threads(current) {
        Ok(rows) => rows,
        Err(_) => {
            *client = None;
            *session = None;
            return Snapshot::down();
        }
    };
    let approvals = connected.approvals(current).unwrap_or_default();
    Snapshot::from_lists(&rows, &approvals)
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
}
