//! Shells for the open thread folder.
//!
//! The daemon owns the PTY. The window only sends bytes and receives chunks.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use mancer_protocol::{ServerNotice, TerminalOpened};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

use crate::server::Hub;

const MAX_TERMINALS: usize = 4;
const CHUNK: usize = 16 * 1024;
const COALESCE: Duration = Duration::from_millis(8);

struct Live {
    writer: Box<dyn Write + Send>,
    master: Box<dyn MasterPty + Send>,
    child: Box<dyn Child + Send>,
    stop: Arc<AtomicBool>,
    reader: Option<JoinHandle<()>>,
}

pub(crate) struct TerminalHost {
    hub: Arc<Hub>,
    next: AtomicU64,
    live: Mutex<HashMap<String, Live>>,
}

impl TerminalHost {
    pub(crate) fn new(hub: Arc<Hub>) -> Self {
        Self {
            hub,
            next: AtomicU64::new(1),
            live: Mutex::new(HashMap::new()),
        }
    }

    pub(crate) fn open(
        &self,
        cwd: &Path,
        cols: u16,
        rows: u16,
    ) -> Result<serde_json::Value, String> {
        let cwd = std::fs::canonicalize(cwd).map_err(|_| "the folder is missing".to_string())?;
        if !cwd.is_dir() {
            return Err("the folder is not a directory".to_string());
        }
        {
            let live = lock(&self.live);
            if live.len() >= MAX_TERMINALS {
                return Err("too many terminals".to_string());
            }
        }
        let id = format!("t{}", self.next.fetch_add(1, Ordering::Relaxed));
        let pair = native_pty_system()
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|_| "the terminal did not start".to_string())?;
        let mut command = CommandBuilder::new(shell_program());
        command.cwd(&cwd);
        command.env_clear();
        copy_shell_env(&mut command);
        let child = pair
            .slave
            .spawn_command(command)
            .map_err(|_| "the terminal did not start".to_string())?;
        let reader = pair
            .master
            .try_clone_reader()
            .map_err(|_| "the terminal did not start".to_string())?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|_| "the terminal did not start".to_string())?;
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let hub = Arc::clone(&self.hub);
        let thread_id = id.clone();
        let reader_thread = std::thread::Builder::new()
            .name("mancer-pty".to_string())
            .spawn(move || read_output(reader, thread_stop, hub, thread_id))
            .map_err(|_| "the terminal did not start".to_string())?;
        lock(&self.live).insert(
            id.clone(),
            Live {
                writer,
                master: pair.master,
                child,
                stop,
                reader: Some(reader_thread),
            },
        );
        let opened = TerminalOpened {
            terminal_id: id,
            cwd: cwd.display().to_string(),
        };
        serde_json::to_value(&opened).map_err(|error| error.to_string())
    }

    pub(crate) fn write(&self, id: &str, data: &[u8]) -> Result<serde_json::Value, String> {
        let mut live = lock(&self.live);
        let session = live
            .get_mut(id)
            .ok_or_else(|| "the terminal is closed".to_string())?;
        session
            .writer
            .write_all(data)
            .and_then(|_| session.writer.flush())
            .map_err(|_| "the terminal is closed".to_string())?;
        Ok(serde_json::json!({}))
    }

    pub(crate) fn resize(
        &self,
        id: &str,
        cols: u16,
        rows: u16,
    ) -> Result<serde_json::Value, String> {
        let live = lock(&self.live);
        let session = live
            .get(id)
            .ok_or_else(|| "the terminal is closed".to_string())?;
        session
            .master
            .resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|_| "the terminal is closed".to_string())?;
        Ok(serde_json::json!({}))
    }

    pub(crate) fn close(&self, id: &str) -> Result<serde_json::Value, String> {
        let session = lock(&self.live)
            .remove(id)
            .ok_or_else(|| "the terminal is closed".to_string())?;
        stop_live(session);
        Ok(serde_json::json!({}))
    }

    pub(crate) fn shutdown_all(&self) {
        let sessions: Vec<Live> = lock(&self.live).drain().map(|(_, live)| live).collect();
        for session in sessions {
            stop_live(session);
        }
    }
}

fn stop_live(mut session: Live) {
    session.stop.store(true, Ordering::Relaxed);
    let _ = session.child.kill();
    drop(session.writer);
    if let Some(reader) = session.reader.take() {
        let _ = reader.join();
    }
}

fn read_output(mut reader: Box<dyn Read + Send>, stop: Arc<AtomicBool>, hub: Arc<Hub>, id: String) {
    let mut buf = [0u8; 4_096];
    let mut batch = Vec::with_capacity(CHUNK);
    let mut started = Instant::now();
    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(count) => {
                if batch.is_empty() {
                    started = Instant::now();
                }
                batch.extend_from_slice(&buf[..count]);
                let burst =
                    count == buf.len() && batch.len() < CHUNK && started.elapsed() < COALESCE;
                if !burst {
                    emit(&hub, &id, &batch);
                    batch.clear();
                }
            }
            Err(_) => break,
        }
    }
    if !batch.is_empty() {
        emit(&hub, &id, &batch);
    }
    hub.send_event(ServerNotice::TerminalExit {
        terminal_id: id,
        code: 0,
    });
}

fn emit(hub: &Hub, id: &str, bytes: &[u8]) {
    if bytes.is_empty() {
        return;
    }
    let data = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, bytes);
    hub.send_event(ServerNotice::TerminalOutput {
        terminal_id: id.to_string(),
        data,
    });
}

fn shell_program() -> String {
    std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_string())
}

fn copy_shell_env(command: &mut CommandBuilder) {
    for key in [
        "HOME", "USER", "LOGNAME", "PATH", "LANG", "LC_ALL", "LC_CTYPE", "SHELL", "TMPDIR",
    ] {
        if let Ok(value) = std::env::var(key) {
            command.env(key, value);
        }
    }
    command.env("TERM", "xterm-256color");
    command.env("COLORTERM", "truecolor");
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::Hub;

    #[test]
    fn a_terminal_echoes_and_then_stops() {
        let hub = Arc::new(Hub::new(
            std::env::temp_dir(),
            Arc::new(crate::titles::Titles::open(None)),
        ));
        let host = TerminalHost::new(Arc::clone(&hub));
        let opened = host.open(&std::env::temp_dir(), 80, 24).expect("open");
        let id = opened["terminal_id"].as_str().expect("id").to_string();
        host.write(&id, b"printf ready\n").expect("write");
        host.resize(&id, 40, 12).expect("resize");
        host.close(&id).expect("close");
        assert!(host.write(&id, b"x").is_err());
        for _ in 0..4 {
            host.open(&std::env::temp_dir(), 80, 24).expect("slot");
        }
        assert!(host.open(&std::env::temp_dir(), 80, 24).is_err());
        host.shutdown_all();
    }
}
