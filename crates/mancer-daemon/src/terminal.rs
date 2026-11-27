//! Shells for an open host folder, scoped to the owning `SessionId`.
//!
//! The daemon owns the PTY. Each client session only writes, resizes, closes,
//! and receives output for its own terminals.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use mancer_protocol::{ServerNotice, SessionId, TerminalOpened};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

use crate::server::Hub;

const MAX_TERMINALS: usize = 4;
const MAX_TOTAL_TERMINALS: usize = 16;
const CHUNK: usize = 16 * 1024;
const COALESCE: Duration = Duration::from_millis(8);

pub(crate) struct SpawnedPty {
    pub(crate) reader: Box<dyn Read + Send>,
    pub(crate) writer: Box<dyn Write + Send>,
    pub(crate) handle: Box<dyn PtyControl>,
}

pub(crate) trait PtyControl: Send {
    fn resize(&self, size: PtySize) -> Result<(), String>;
    fn kill(&mut self);
}

pub(crate) trait PtySpawner: Send + Sync {
    fn spawn(&self, cwd: &Path, size: PtySize) -> Result<SpawnedPty, String>;
}

struct NativePtyControl {
    master: Box<dyn MasterPty + Send>,
    child: Box<dyn Child + Send>,
}

impl PtyControl for NativePtyControl {
    fn resize(&self, size: PtySize) -> Result<(), String> {
        self.master
            .resize(size)
            .map_err(|_| "the terminal is closed".to_string())
    }

    fn kill(&mut self) {
        let _ = self.child.kill();
    }
}

struct NativePtySpawner;

impl PtySpawner for NativePtySpawner {
    fn spawn(&self, cwd: &Path, size: PtySize) -> Result<SpawnedPty, String> {
        let pair = native_pty_system()
            .openpty(size)
            .map_err(|_| "the terminal did not start".to_string())?;
        let mut command = CommandBuilder::new(shell_program());
        command.cwd(cwd);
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
        Ok(SpawnedPty {
            reader,
            writer,
            handle: Box::new(NativePtyControl {
                master: pair.master,
                child,
            }),
        })
    }
}

struct Live {
    owner: SessionId,
    writer: Box<dyn Write + Send>,
    handle: Box<dyn PtyControl>,
    stop: Arc<AtomicBool>,
    reader: Option<JoinHandle<()>>,
}

pub(crate) struct TerminalHost {
    hub: Arc<Hub>,
    spawner: Arc<dyn PtySpawner>,
    next: AtomicU64,
    live: Mutex<HashMap<String, Live>>,
}

impl TerminalHost {
    pub(crate) fn new(hub: Arc<Hub>) -> Self {
        Self::with_spawner(hub, Arc::new(NativePtySpawner))
    }

    pub(crate) fn with_spawner(hub: Arc<Hub>, spawner: Arc<dyn PtySpawner>) -> Self {
        Self {
            hub,
            spawner,
            next: AtomicU64::new(1),
            live: Mutex::new(HashMap::new()),
        }
    }

    pub(crate) fn open(
        &self,
        owner: &SessionId,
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
            if live.len() >= MAX_TOTAL_TERMINALS {
                return Err("too many terminals".to_string());
            }
            let owned = live.values().filter(|slot| &slot.owner == owner).count();
            if owned >= MAX_TERMINALS {
                return Err("too many terminals".to_string());
            }
        }
        let id = format!("t{}", self.next.fetch_add(1, Ordering::Relaxed));
        let spawned = self.spawner.spawn(
            &cwd,
            PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            },
        )?;
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let hub = Arc::clone(&self.hub);
        let reader_owner = owner.clone();
        let thread_id = id.clone();
        let reader_ref = spawned.reader;
        let reader_thread = std::thread::Builder::new()
            .name("mancer-pty".to_string())
            .spawn(move || read_output(reader_ref, thread_stop, hub, reader_owner, thread_id))
            .map_err(|_| "the terminal did not start".to_string())?;
        lock(&self.live).insert(
            id.clone(),
            Live {
                owner: owner.clone(),
                writer: spawned.writer,
                handle: spawned.handle,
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

    pub(crate) fn write(
        &self,
        owner: &SessionId,
        id: &str,
        data: &[u8],
    ) -> Result<serde_json::Value, String> {
        let mut live = lock(&self.live);
        let session = live
            .get_mut(id)
            .ok_or_else(|| "the terminal is closed".to_string())?;
        if &session.owner != owner {
            return Err("the terminal belongs to another session".to_string());
        }
        session
            .writer
            .write_all(data)
            .and_then(|_| session.writer.flush())
            .map_err(|_| "the terminal is closed".to_string())?;
        Ok(serde_json::json!({}))
    }

    pub(crate) fn resize(
        &self,
        owner: &SessionId,
        id: &str,
        cols: u16,
        rows: u16,
    ) -> Result<serde_json::Value, String> {
        let live = lock(&self.live);
        let session = live
            .get(id)
            .ok_or_else(|| "the terminal is closed".to_string())?;
        if &session.owner != owner {
            return Err("the terminal belongs to another session".to_string());
        }
        session.handle.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })?;
        Ok(serde_json::json!({}))
    }

    pub(crate) fn close(&self, owner: &SessionId, id: &str) -> Result<serde_json::Value, String> {
        let session = {
            let mut live = lock(&self.live);
            let current = live
                .get(id)
                .ok_or_else(|| "the terminal is closed".to_string())?;
            if &current.owner != owner {
                return Err("the terminal belongs to another session".to_string());
            }
            live.remove(id)
                .ok_or_else(|| "the terminal is closed".to_string())?
        };
        stop_live(session);
        Ok(serde_json::json!({}))
    }

    pub(crate) fn shutdown_session(&self, owner: &SessionId) {
        let sessions: Vec<Live> = {
            let mut live = lock(&self.live);
            let keys: Vec<String> = live
                .iter()
                .filter(|(_, slot)| &slot.owner == owner)
                .map(|(id, _)| id.clone())
                .collect();
            keys.into_iter()
                .filter_map(|key| live.remove(&key))
                .collect()
        };
        for session in sessions {
            stop_live(session);
        }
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
    session.handle.kill();
    drop(session.writer);
    if let Some(reader) = session.reader.take() {
        let _ = reader.join();
    }
}

fn read_output(
    mut reader: Box<dyn Read + Send>,
    stop: Arc<AtomicBool>,
    hub: Arc<Hub>,
    owner: SessionId,
    id: String,
) {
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
                    emit(&hub, &owner, &id, &batch);
                    batch.clear();
                }
            }
            Err(_) => break,
        }
    }
    if !batch.is_empty() {
        emit(&hub, &owner, &id, &batch);
    }
    hub.send_session_event(
        &owner,
        ServerNotice::TerminalExit {
            terminal_id: id,
            code: 0,
        },
    );
}

fn emit(hub: &Hub, owner: &SessionId, id: &str, bytes: &[u8]) {
    if bytes.is_empty() {
        return;
    }
    let data = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, bytes);
    hub.send_session_event(
        owner,
        ServerNotice::TerminalOutput {
            terminal_id: id.to_string(),
            data,
        },
    );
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
    use std::sync::mpsc;

    use super::*;
    use crate::server::Hub;

    struct PipeReader {
        rx: mpsc::Receiver<Vec<u8>>,
        pending: Vec<u8>,
    }

    impl Read for PipeReader {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.pending.is_empty() {
                match self.rx.recv() {
                    Ok(chunk) => self.pending = chunk,
                    Err(_) => return Ok(0),
                }
            }
            let n = buf.len().min(self.pending.len());
            buf[..n].copy_from_slice(&self.pending[..n]);
            self.pending.drain(..n);
            Ok(n)
        }
    }

    struct PipeWriter {
        tx: mpsc::Sender<Vec<u8>>,
    }

    impl Write for PipeWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.tx
                .send(buf.to_vec())
                .map_err(|_| std::io::Error::new(std::io::ErrorKind::BrokenPipe, "closed"))?;
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    struct PipeControl;

    impl PtyControl for PipeControl {
        fn resize(&self, _size: PtySize) -> Result<(), String> {
            Ok(())
        }

        fn kill(&mut self) {}
    }

    struct PipePtySpawner;

    impl PtySpawner for PipePtySpawner {
        fn spawn(&self, _cwd: &Path, _size: PtySize) -> Result<SpawnedPty, String> {
            let (tx, rx) = mpsc::channel();
            Ok(SpawnedPty {
                reader: Box::new(PipeReader {
                    rx,
                    pending: Vec::new(),
                }),
                writer: Box::new(PipeWriter { tx }),
                handle: Box::new(PipeControl),
            })
        }
    }

    #[test]
    fn terminals_enforce_session_ownership_and_per_session_shutdown() -> Result<(), String> {
        let hub = Arc::new(Hub::new(
            std::env::temp_dir(),
            Arc::new(crate::titles::Titles::open(None)),
        ));
        let host = TerminalHost::with_spawner(Arc::clone(&hub), Arc::new(PipePtySpawner));
        let owner_a = SessionId::new("s1").map_err(|error| error.to_string())?;
        let owner_b = SessionId::new("s2").map_err(|error| error.to_string())?;

        let opened = host.open(&owner_a, &std::env::temp_dir(), 80, 24)?;
        let id = opened["terminal_id"]
            .as_str()
            .ok_or_else(|| "missing terminal_id".to_string())?
            .to_string();

        assert!(host.write(&owner_b, &id, b"nope\n").is_err());
        assert!(host.resize(&owner_b, &id, 40, 12).is_err());
        assert!(host.close(&owner_b, &id).is_err());

        host.write(&owner_a, &id, b"printf ready\n")?;
        host.resize(&owner_a, &id, 40, 12)?;
        host.close(&owner_a, &id)?;
        assert!(host.write(&owner_a, &id, b"x").is_err());

        for _ in 0..MAX_TERMINALS {
            host.open(&owner_a, &std::env::temp_dir(), 80, 24)?;
        }
        assert!(host.open(&owner_a, &std::env::temp_dir(), 80, 24).is_err());

        let opened_b = host.open(&owner_b, &std::env::temp_dir(), 80, 24)?;
        let id_b = opened_b["terminal_id"]
            .as_str()
            .ok_or_else(|| "missing b id".to_string())?
            .to_string();

        host.shutdown_session(&owner_a);
        host.write(&owner_b, &id_b, b"true\n")?;
        host.open(&owner_a, &std::env::temp_dir(), 80, 24)?;

        host.shutdown_all();
        Ok(())
    }
}
