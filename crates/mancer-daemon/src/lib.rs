//! Closed daemon. The window talks to this process over the local socket.

mod agents;
mod fs;
mod jobs;
mod mcp;
mod porque;
mod review;
mod server;
mod services;
mod terminal;
mod titles;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::Duration;

use mancer_acp::AcpError;
use mancer_lua::LuaError;
use mancer_protocol::ProtocolError;
use thiserror::Error;

use server::serve;

#[derive(Debug, Error)]
pub enum DaemonError {
    #[error("{0}")]
    Message(String),
    #[error(transparent)]
    Protocol(#[from] ProtocolError),
    #[error(transparent)]
    Lua(#[from] LuaError),
    #[error(transparent)]
    Agent(#[from] AcpError),
    #[error("failed to use {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

#[derive(Clone, Debug)]
pub struct Settings {
    pub agent: Vec<String>,
    pub config_dir: Option<PathBuf>,
    pub project: PathBuf,
    pub socket: PathBuf,
}

pub struct Daemon {
    stop: Arc<AtomicBool>,
    socket: PathBuf,
    thread: Option<JoinHandle<Result<(), DaemonError>>>,
}

impl Daemon {
    pub fn spawn(settings: Settings) -> Result<Self, DaemonError> {
        let stop = Arc::new(AtomicBool::new(false));
        let socket = settings.socket.clone();
        let (ready_tx, ready_rx) = mpsc::channel();
        let stop_thread = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("mancerd".to_string())
            .spawn(move || {
                let runtime = runtime()?;
                runtime.block_on(serve(settings, stop_thread, Some(ready_tx)))
            })
            .map_err(|source| DaemonError::Io {
                path: PathBuf::from("mancerd"),
                source,
            })?;
        let ready = ready_rx
            .recv_timeout(Duration::from_secs(10))
            .map_err(|_| {
                DaemonError::Message("mancerd stopped before the socket was ready".to_string())
            })?;
        match ready {
            Ok(()) => Ok(Self {
                stop,
                socket,
                thread: Some(thread),
            }),
            Err(error) => {
                let _ = thread.join();
                Err(error)
            }
        }
    }

    pub fn run(settings: Settings) -> Result<(), DaemonError> {
        let stop = Arc::new(AtomicBool::new(false));
        let runtime = runtime()?;
        runtime.block_on(serve(settings, stop, None))
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = std::os::unix::net::UnixStream::connect(&self.socket);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Replace this process with the agent after `--clean-env --`.
///
/// The child keeps home, locale, and model credentials. Other variables are dropped.
/// Credential values stay in the environment. They are not command arguments.
pub fn exec_clean_agent_env() -> ! {
    agents::exec_clean_agent_env()
}

fn runtime() -> Result<tokio::runtime::Runtime, DaemonError> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|source| DaemonError::Io {
            path: PathBuf::from("tokio"),
            source,
        })
}
