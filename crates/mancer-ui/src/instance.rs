//! One Mancer window. A second start raises that window.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use mancer_protocol::{default_socket_dir, prepare_socket_dir, replace_socket};

const PING: &[u8] = b"focus\n";
const WAIT: Duration = Duration::from_millis(100);
const WAITS: u32 = 30;

static FOCUS: AtomicBool = AtomicBool::new(false);

/// The process that owns the open window.
pub(crate) struct WindowClaim {
    _lock: File,
}

pub(crate) enum Claim {
    Owner(WindowClaim),
    AlreadyOpen,
}

/// Take the window, or raise the one that is already open.
pub(crate) fn claim() -> Claim {
    if ping(&socket_path()) {
        let _ = raise_via_compositor();
        return Claim::AlreadyOpen;
    }
    if raise_via_compositor() {
        return Claim::AlreadyOpen;
    }
    if let Some(lock) = hold_lock() {
        if let Err(error) = listen(&socket_path(), || {
            FOCUS.store(true, Ordering::Release);
        }) {
            eprintln!("mancer: the window socket did not open: {error}");
        }
        return Claim::Owner(WindowClaim { _lock: lock });
    }
    for _ in 0..WAITS {
        thread::sleep(WAIT);
        if ping(&socket_path()) || raise_via_compositor() {
            let _ = raise_via_compositor();
            return Claim::AlreadyOpen;
        }
    }
    Claim::AlreadyOpen
}

pub(crate) fn focus_pending() -> bool {
    FOCUS.load(Ordering::Acquire)
}

pub(crate) fn clear_focus() {
    FOCUS.store(false, Ordering::Release);
}

/// Ask Sway to focus the open window.
///
/// Wayland does not raise a window unless the request carries a seat press.
/// The compositor can still focus the window by its app id.
pub(crate) fn raise_via_compositor() -> bool {
    if std::env::var_os("SWAYSOCK").is_none() {
        return false;
    }
    Command::new("swaymsg")
        .args(["[app_id=\"mancer\"]", "focus"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

fn socket_path() -> PathBuf {
    default_socket_dir().join("window.sock")
}

pub(crate) fn lock_path() -> PathBuf {
    default_socket_dir().join("window.lock")
}

/// Returns true when no window process holds the lock at `path`.
///
/// Releases the lock immediately if acquired so the window can claim it at any time.
pub(crate) fn window_lock_is_free_at(path: &Path) -> bool {
    let file = match OpenOptions::new().read(true).write(true).open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return true,
        Err(_) => return false,
    };
    match file.try_lock() {
        Ok(()) => {
            drop(file);
            true
        }
        Err(std::fs::TryLockError::WouldBlock) => false,
        Err(_) => false,
    }
}

fn hold_lock() -> Option<File> {
    let dir = default_socket_dir();
    prepare_socket_dir(&dir).ok()?;
    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(lock_path())
        .ok()?;
    match file.try_lock() {
        Ok(()) => Some(file),
        Err(std::fs::TryLockError::WouldBlock) => None,
        Err(std::fs::TryLockError::Error(error)) => {
            eprintln!("mancer: the window lock failed: {error}");
            None
        }
    }
}

fn ping(path: &Path) -> bool {
    let mut stream = match UnixStream::connect(path) {
        Ok(stream) => stream,
        Err(_) => return false,
    };
    let _ = stream.set_write_timeout(Some(WAIT));
    stream.write_all(PING).is_ok()
}

fn listen(path: &Path, on_focus: impl Fn() + Send + 'static) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        prepare_socket_dir(dir).map_err(|error| std::io::Error::other(error.to_string()))?;
    }
    replace_socket(path).map_err(|error| std::io::Error::other(error.to_string()))?;
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else {
                continue;
            };
            let _ = stream.set_read_timeout(Some(WAIT));
            let mut buf = [0u8; 16];
            let _ = stream.read(&mut buf);
            on_focus();
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ping_wakes_the_listener() {
        let dir = std::env::temp_dir().join(format!("mancer-window-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_else(|error| panic!("{error:?}"));
        let path = dir.join("window.sock");
        let flag = std::sync::Arc::new(AtomicBool::new(false));
        let woke = flag.clone();
        listen(&path, move || woke.store(true, Ordering::Release))
            .unwrap_or_else(|error| panic!("{error:?}"));
        assert!(ping(&path));
        let mut seen = false;
        for _ in 0..20 {
            if flag.load(Ordering::Acquire) {
                seen = true;
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(seen);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
