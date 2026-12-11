//! Closed daemon. The window talks to this process over the local socket.

mod agents;
mod bots;
mod checkpoint;
mod chief;
mod features;
mod fs;
mod git;
mod jobs;
mod mcp;
mod models;
mod porque;
mod review;
mod server;
mod services;
mod terminal;
mod thread_index;
mod thread_log;
mod thread_ops;
mod titles;

use std::os::unix::fs::PermissionsExt;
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

/// Print one daemon line when `RUST_LOG` is set. An empty value stays quiet.
pub(crate) fn log_line(message: &str) {
    let Ok(raw) = std::env::var("RUST_LOG") else {
        return;
    };
    if raw.trim().is_empty() {
        return;
    }
    eprintln!("mancerd: {message}");
}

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

/// Startup configuration for `mancerd`.
#[derive(Clone, Debug)]
pub struct Settings {
    pub agent: Vec<String>,
    pub config_dir: Option<PathBuf>,
    pub project: PathBuf,
    pub socket: PathBuf,
    /// Optional Unix socket path override for `kevind`.
    pub kevin_socket: Option<PathBuf>,
    /// Optional pre-connected `kevin::Client` (used by integration tests).
    pub kevin_client: Option<kevin::Client>,
    /// Optional OpenAI-compatible gateway base URL override for bots and the chief.
    pub model_base_url: Option<String>,
    /// Optional API key override for bots and the chief in test environments.
    pub model_api_key: Option<String>,
}

impl Settings {
    /// Creates settings with default optional overrides.
    pub fn new(project: PathBuf, socket: PathBuf) -> Self {
        Self {
            agent: Vec::new(),
            config_dir: None,
            project,
            socket,
            kevin_socket: None,
            kevin_client: None,
            model_base_url: None,
            model_api_key: None,
        }
    }

    #[must_use]
    pub fn with_agent(mut self, agent: Vec<String>) -> Self {
        self.agent = agent;
        self
    }

    #[must_use]
    pub fn with_config_dir(mut self, config_dir: Option<PathBuf>) -> Self {
        self.config_dir = config_dir;
        self
    }

    #[must_use]
    pub fn with_kevin_socket(mut self, kevin_socket: PathBuf) -> Self {
        self.kevin_socket = Some(kevin_socket);
        self
    }

    #[must_use]
    pub fn with_kevin_client(mut self, kevin_client: kevin::Client) -> Self {
        self.kevin_client = Some(kevin_client);
        self
    }

    #[must_use]
    pub fn with_model_base_url(mut self, url: impl Into<String>) -> Self {
        self.model_base_url = Some(url.into());
        self
    }

    #[must_use]
    pub fn with_model_api_key(mut self, api_key: impl Into<String>) -> Self {
        self.model_api_key = Some(api_key.into());
        self
    }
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

/// Directory for `config.lua` when `--config` is omitted.
///
/// The path is `$MANCER_CONFIG` or `~/.mancer`. The directory mode is `0700`.
pub fn default_config_dir() -> Result<PathBuf, DaemonError> {
    let dir = titles::state_dir(None);
    std::fs::create_dir_all(&dir).map_err(|source| DaemonError::Io {
        path: dir.clone(),
        source,
    })?;
    let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    Ok(dir)
}

fn runtime() -> Result<tokio::runtime::Runtime, DaemonError> {
    let workers = std::thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(4)
        .max(4);
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(workers)
        .enable_all()
        .build()
        .map_err(|source| DaemonError::Io {
            path: PathBuf::from("tokio"),
            source,
        })
}
