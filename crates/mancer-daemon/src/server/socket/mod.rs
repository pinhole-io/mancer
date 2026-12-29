//! Async multi-client Unix domain socket server, per-connection reader/writer queues,
//! and background service/automation ticker.

use std::os::unix::net::UnixListener as StdUnixListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mancer_acp::PermissionAsk;
use mancer_lua::{InMemoryStore, MemoryStore, Runtime};
use mancer_protocol::{
    MAX_FRAME_BYTES, ProtocolError, RequestSource, ServerNotice, cap, chmod_socket,
    mcp_socket_path, prepare_socket_dir, replace_socket,
};
use porque::AppState;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::runtime::Handle;
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use crate::agents::{self, Roster};
use crate::bots::BotHost;
use crate::chief::ChiefHost;
use crate::jobs::JobHost;
use crate::mcp::SessionDesk;
use crate::services::{self, ServiceHost};
use crate::terminal::TerminalHost;
use crate::{DaemonError, Settings};

use super::approvals::decide_permission;
use super::dispatch::{dispatch, start_queued_job};
use super::hub::{CONN_QUEUE_CAP, Hub};
use super::mcp_sessions::McpSessions;

mod bind;
mod listener;
mod publish;

#[cfg(test)]
use bind::bind_socket;
use listener::listen;

const TICK_INTERVAL: Duration = Duration::from_millis(200);
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub(super) struct SharedParts {
    pub(super) hub: Arc<Hub>,
    pub(super) lua: Arc<Runtime>,
    pub(super) roster: Arc<Mutex<Roster>>,
    pub(super) bots: Arc<BotHost>,
    pub(super) chief: Arc<ChiefHost>,
    pub(super) memory: Arc<InMemoryStore>,
    pub(super) porque: Option<Arc<AppState>>,
    pub(super) services: Arc<ServiceHost>,
    pub(super) jobs: Arc<JobHost>,
    pub(super) terminals: Arc<TerminalHost>,
    pub(super) turn_runtime: Handle,
    pub(super) features: Arc<crate::features::FeatureGate>,
    pub(super) ask_modes: Arc<crate::ask_mode::AskStore>,
}

pub(crate) async fn serve(
    settings: Settings,
    stop: Arc<AtomicBool>,
    mut ready: Option<Sender<Result<(), DaemonError>>>,
) -> Result<(), DaemonError> {
    let result = listen(settings, stop, &mut ready).await;
    if let Some(sender) = ready.take() {
        let reported = match &result {
            Ok(()) => Ok(()),
            Err(error) => Err(DaemonError::Message(error.to_string())),
        };
        let _ = sender.send(reported);
    }
    result
}

async fn open_porque() -> Option<Arc<AppState>> {
    let stack = porque::local_stack::ensure().await;
    if let porque::local_stack::ServiceState::Unavailable { detail } = &stack.postgres {
        eprintln!("mancerd: porque postgres unavailable: {detail}");
        return None;
    }
    for (name, state) in [
        ("redis", &stack.redis),
        ("qdrant", &stack.qdrant),
        ("graphiti", &stack.graphiti),
    ] {
        if let porque::local_stack::ServiceState::Unavailable { detail } = state {
            eprintln!("mancerd: porque {name} unavailable: {detail}");
        }
    }
    crate::porque::open(&stack).await
}

#[cfg(test)]
mod tests;
