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

async fn listen(
    settings: Settings,
    stop: Arc<AtomicBool>,
    ready: &mut Option<Sender<Result<(), DaemonError>>>,
) -> Result<(), DaemonError> {
    if let Some(dir) = settings.config_dir.as_deref() {
        crate::config_seed::prepare_config_dir(dir)?;
    }
    // The socket file is the ready signal for the window. Create it after startup.
    let porque = open_porque().await;
    let cancel = CancellationToken::new();
    let memory = Arc::new(InMemoryStore::default());
    let lua = match Runtime::open_resilient(
        settings.config_dir.clone(),
        Arc::clone(&memory) as Arc<dyn MemoryStore>,
    ) {
        Ok(runtime) => {
            if let Ok(issues) = runtime.config_issues() {
                for issue in &issues {
                    eprintln!("mancerd: lua config: {issue}");
                }
            }
            Arc::new(runtime)
        }
        Err(error) => {
            let _ = std::fs::remove_file(&settings.socket);
            return Err(error.into());
        }
    };
    if let Ok(config) = lua.worktrees() {
        crate::worktree::set_settings(config);
    }
    let loaded = match lua.agents() {
        Ok(agents) => agents,
        Err(error) => {
            let _ = std::fs::remove_file(&settings.socket);
            return Err(error.into());
        }
    };

    let (specs, from_cli) = agents::resolve_specs(&settings.agent, loaded);
    let project = settings.project.clone();
    let titles = Arc::new(crate::titles::Titles::open_home(
        settings.config_dir.as_deref(),
    ));
    let hub = Arc::new(Hub::new(project.clone(), titles));
    hub.attach_porque(porque.clone());
    let turn_runtime = Handle::current();

    let on_permission: agents::Decide = Arc::new({
        let lua = Arc::clone(&lua);
        let hub = Arc::clone(&hub);
        let handle = turn_runtime.clone();
        move |agent_name: &str, thread_id: &str, folder: &Path, ask: PermissionAsk| {
            let source = RequestSource::Agent {
                agent: agent_name.to_string(),
                thread_id: thread_id.to_string(),
            };
            decide_permission(&lua, &hub, &handle, source, folder, ask)
        }
    });

    let on_question: agents::AskText = Arc::new({
        let hub = Arc::clone(&hub);
        let handle = turn_runtime.clone();
        move |agent_name: &str, thread_id: &str, _folder: &Path, ask| {
            let source = RequestSource::Agent {
                agent: agent_name.to_string(),
                thread_id: thread_id.to_string(),
            };
            crate::server::questions::ask_question(&hub, &handle, source, ask)
        }
    });

    let embedded = specs.is_empty() && !from_cli;
    let specs = if embedded {
        vec![mancer_lua::AgentSpec::new("harn", Vec::new())]
    } else {
        specs
    };

    let mcp = agents::mancer_command(&settings.socket);
    if mcp.is_none() {
        eprintln!("mancerd: mancer-mcp is missing. Agents open without the Mancer server.");
    }
    let roster = Arc::new(Mutex::new(Roster::pending(
        specs,
        from_cli,
        settings.config_dir.clone(),
        project.clone(),
        on_permission,
        on_question,
        mcp,
    )));
    let launching = Arc::clone(&roster);
    tokio::spawn(async move {
        agents::launch_pending(&launching).await;
    });

    let features = Arc::new(crate::features::FeatureGate::open(
        settings.config_dir.as_deref(),
    ));
    let ask_modes = Arc::new(crate::ask_mode::AskStore::open(
        settings.config_dir.as_deref(),
    ));
    hub.set_ask_mode(ask_modes.get());
    let flags = features.get();
    let supervisor = match services::open(&lua, flags.services) {
        Ok(supervisor) => supervisor,
        Err(error) => {
            let _ = std::fs::remove_file(&settings.socket);
            agents::shutdown(&roster).await;
            return Err(error);
        }
    };
    let services = ServiceHost::new(supervisor, settings.config_dir.clone());
    services.set_enabled(flags.services);
    services.set_reviews(flags.reviews);
    let jobs = match JobHost::open(&lua, settings.config_dir.clone()) {
        Ok(host) => Arc::new(host),
        Err(error) => {
            let _ = std::fs::remove_file(&settings.socket);
            services.supervisor.shutdown().await;
            agents::shutdown(&roster).await;
            return Err(DaemonError::Message(error));
        }
    };
    if !flags.jobs {
        jobs.set_jobs_enabled(false);
    }

    let bots = match BotHost::open(
        &settings,
        Arc::clone(&lua),
        Arc::clone(&hub),
        porque.clone(),
        cancel.clone(),
    )
    .await
    {
        Ok(host) => host,
        Err(error) => {
            let _ = std::fs::remove_file(&settings.socket);
            services.supervisor.shutdown().await;
            agents::shutdown(&roster).await;
            return Err(DaemonError::Message(error));
        }
    };
    bots.set_wakes(flags.bots);
    if !flags.bots
        && let Ok(list) = bots.list_bots().await
    {
        for bot in list.bots {
            let _ = bots.pause_bot(&bot.config.id).await;
        }
    }

    let terminals = Arc::new(TerminalHost::new(Arc::clone(&hub)));
    let sessions = Arc::new(McpSessions {
        roster: Arc::clone(&roster),
        hub: Arc::clone(&hub),
        lua: Arc::clone(&lua),
        memory: Arc::clone(&memory),
        porque: porque.clone(),
        jobs: Arc::clone(&jobs),
        turn_runtime: turn_runtime.clone(),
        cancel: cancel.clone(),
    });

    let chief = match ChiefHost::open(
        &settings,
        crate::chief::ChiefDeps {
            hub: Arc::clone(&hub),
            lua: Arc::clone(&lua),
            bots: Arc::clone(&bots),
            jobs: Arc::clone(&jobs),
            services: Arc::clone(&services),
            sessions: Arc::clone(&sessions) as Arc<dyn SessionDesk>,
            porque: porque.clone(),
        },
    ) {
        Ok(host) => host,
        Err(error) => {
            let _ = std::fs::remove_file(&settings.socket);
            services.supervisor.shutdown().await;
            agents::shutdown(&roster).await;
            return Err(DaemonError::Message(error));
        }
    };

    let mcp_path = mcp_socket_path(&settings.socket);
    let mcp_task = match crate::mcp::start(
        mcp_path.clone(),
        cancel.clone(),
        &turn_runtime,
        crate::mcp::McpParts {
            jobs: Arc::clone(&jobs),
            services: Arc::clone(&services),
            lua: Arc::clone(&lua),
            sessions,
            project: project.clone(),
        },
    ) {
        Ok(task) => task,
        Err(error) => {
            let _ = std::fs::remove_file(&settings.socket);
            services.supervisor.shutdown().await;
            agents::shutdown(&roster).await;
            return Err(error);
        }
    };

    let listener = match bind_ready(&settings.socket) {
        Ok(listener) => listener,
        Err(error) => {
            services.supervisor.shutdown().await;
            agents::shutdown(&roster).await;
            return Err(error);
        }
    };
    signal_ready(ready)?;
    watch_stop_signals(Arc::clone(&stop), cancel.clone());

    let shared = SharedParts {
        hub: Arc::clone(&hub),
        lua: Arc::clone(&lua),
        roster: Arc::clone(&roster),
        bots: Arc::clone(&bots),
        chief: Arc::clone(&chief),
        memory: Arc::clone(&memory),
        porque,
        services: Arc::clone(&services),
        jobs: Arc::clone(&jobs),
        terminals: Arc::clone(&terminals),
        turn_runtime,
        features,
        ask_modes,
    };

    let cleanup_hub = Arc::clone(&hub);
    let cleanup_lua = Arc::clone(&lua);
    let cleanup_cancel = cancel.clone();
    let cleanup = tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(15 * 60));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        interval.tick().await;
        loop {
            tokio::select! {
                biased;
                () = cleanup_cancel.cancelled() => break,
                _ = interval.tick() => {
                    if let Ok(config) = cleanup_lua.worktrees() {
                        crate::worktree::set_settings(config);
                    }
                    let hub = Arc::clone(&cleanup_hub);
                    let _ = tokio::task::spawn_blocking(move || {
                        crate::worktree::cleanup_quiet(|key| {
                            let Some((agent, thread_id)) = key.split_once('/') else {
                                return false;
                            };
                            hub.is_source_busy(&mancer_protocol::TurnSource::Agent {
                                agent: agent.to_string(),
                                thread_id: thread_id.to_string(),
                            })
                        })
                    })
                    .await;
                }
            }
        }
    });

    let ticker_parts = shared.clone();
    let ticker_cancel = cancel.clone();
    let ticker = tokio::spawn(async move {
        let mut interval = tokio::time::interval(TICK_INTERVAL);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut shown: Option<Vec<String>> = None;
        loop {
            tokio::select! {
                biased;
                () = ticker_cancel.cancelled() => break,
                _ = interval.tick() => {
                    publish_services(&ticker_parts).await;
                    publish_lua_config(&ticker_parts, &mut shown);
                }
            }
        }
    });

    accept_loop(listener, &stop, &cancel, &shared).await;

    stop.store(true, Ordering::Relaxed);
    cancel.cancel();
    let _ = ticker.await;
    let _ = cleanup.await;
    let _ = mcp_task.await;
    terminals.shutdown_all();
    let _ = std::fs::remove_file(&mcp_path);
    let _ = std::fs::remove_file(&settings.socket);
    services.supervisor.shutdown().await;
    agents::shutdown(&roster).await;
    Ok(())
}

fn signal_ready(ready: &mut Option<Sender<Result<(), DaemonError>>>) -> Result<(), DaemonError> {
    if let Some(sender) = ready.take() {
        sender
            .send(Ok(()))
            .map_err(|_| DaemonError::Message("the ready channel closed".to_string()))?;
    }
    Ok(())
}

fn watch_stop_signals(stop: Arc<AtomicBool>, cancel: CancellationToken) {
    let stop_ctrlc = Arc::clone(&stop);
    let cancel_ctrlc = cancel.clone();
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            stop_ctrlc.store(true, Ordering::Relaxed);
            cancel_ctrlc.cancel();
        }
    });

    tokio::spawn(async move {
        while !stop.load(Ordering::Relaxed) {
            tokio::select! {
                () = cancel.cancelled() => break,
                () = tokio::time::sleep(Duration::from_millis(40)) => {}
            }
        }
        cancel.cancel();
    });
}

fn bind_ready(path: &Path) -> Result<UnixListener, DaemonError> {
    let std_listener = bind_socket(path)?;
    std_listener.set_nonblocking(true).map_err(|source| {
        let _ = std::fs::remove_file(path);
        DaemonError::Io {
            path: path.to_path_buf(),
            source,
        }
    })?;
    UnixListener::from_std(std_listener).map_err(|source| {
        let _ = std::fs::remove_file(path);
        DaemonError::Io {
            path: path.to_path_buf(),
            source,
        }
    })
}

/// A live listener answers `connect`.
/// A missing path and a stale socket do not.
fn socket_is_listening(path: &Path) -> Result<bool, DaemonError> {
    match std::os::unix::net::UnixStream::connect(path) {
        Ok(_stream) => Ok(true),
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound
                || error.kind() == std::io::ErrorKind::ConnectionRefused =>
        {
            Ok(false)
        }
        Err(source) => Err(DaemonError::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

fn bind_socket(path: &Path) -> Result<StdUnixListener, DaemonError> {
    if let Some(parent) = path.parent() {
        let parent = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        };
        prepare_socket_dir(parent)?;
    }
    if socket_is_listening(path)? {
        return Err(DaemonError::Message(format!(
            "mancerd is already listening on {}",
            path.display()
        )));
    }
    replace_socket(path)?;
    let listener = StdUnixListener::bind(path).map_err(|source| DaemonError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    chmod_socket(path)?;
    Ok(listener)
}

async fn accept_loop(
    listener: UnixListener,
    stop: &AtomicBool,
    cancel: &CancellationToken,
    parts: &SharedParts,
) {
    let mut conns = JoinSet::new();
    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        tokio::select! {
            biased;
            () = cancel.cancelled() => break,
            accepted = listener.accept() => {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let Ok((stream, _)) = accepted else {
                    break;
                };
                let conn_parts = parts.clone();
                let conn_cancel = cancel.child_token();
                conns.spawn(async move {
                    serve_connection(stream, conn_cancel, conn_parts).await;
                });
            }
        }
    }
    conns.abort_all();
    while conns.join_next().await.is_some() {}
}

async fn serve_connection(stream: UnixStream, conn_cancel: CancellationToken, parts: SharedParts) {
    let (read_half, mut write_half) = stream.into_split();
    let (tx, mut rx) = mpsc::channel::<Arc<[u8]>>(CONN_QUEUE_CAP);
    let conn_id = parts.hub.attach_conn(tx, conn_cancel.clone());

    let writer_cancel = conn_cancel.clone();
    let writer = tokio::spawn(async move {
        loop {
            let frame = tokio::select! {
                biased;
                () = writer_cancel.cancelled() => break,
                next = rx.recv() => match next {
                    Some(frame) => frame,
                    None => break,
                },
            };
            let timed = tokio::time::timeout(WRITE_TIMEOUT, async {
                write_half.write_all(&frame).await?;
                write_half.flush().await
            })
            .await;
            if !matches!(timed, Ok(Ok(()))) {
                writer_cancel.cancel();
                break;
            }
        }
    });

    let mut reader = BufReader::new(read_half);
    loop {
        let read_res = tokio::select! {
            biased;
            () = conn_cancel.cancelled() => break,
            res = read_frame_async(&mut reader) => res,
        };
        match read_res {
            Ok(bytes) => dispatch(conn_id, &bytes, &parts),
            Err(ProtocolError::Disconnected) => break,
            Err(ProtocolError::FrameTooLarge) => {
                parts.hub.send_event(ServerNotice::Error {
                    source: None,
                    message: cap("the socket frame is larger than 1 MiB"),
                });
            }
            Err(error) => {
                parts.hub.send_event(ServerNotice::Error {
                    source: None,
                    message: cap(&error.to_string()),
                });
                break;
            }
        }
    }

    conn_cancel.cancel();
    let _ = writer.await;
    if let Some(session_id) = parts.hub.detach_conn(conn_id) {
        parts.terminals.shutdown_session(&session_id);
        parts.services.stop_session(&session_id);
    }
}

async fn read_frame_async<R: AsyncBufRead + Unpin>(
    reader: &mut R,
) -> Result<Vec<u8>, ProtocolError> {
    let mut buf = Vec::new();
    loop {
        let available = reader
            .fill_buf()
            .await
            .map_err(|source| ProtocolError::Io {
                path: PathBuf::from("socket"),
                source,
            })?;
        if available.is_empty() {
            if buf.is_empty() {
                return Err(ProtocolError::Disconnected);
            }
            return Err(ProtocolError::Message(
                "the frame has no newline".to_string(),
            ));
        }
        if let Some(pos) = available.iter().position(|byte| *byte == b'\n') {
            if buf.len().saturating_add(pos) > MAX_FRAME_BYTES {
                reader.consume(pos.saturating_add(1));
                return Err(ProtocolError::FrameTooLarge);
            }
            buf.extend_from_slice(&available[..=pos]);
            reader.consume(pos.saturating_add(1));
            pop_newline(&mut buf);
            return Ok(buf);
        }
        if buf.len().saturating_add(available.len()) > MAX_FRAME_BYTES {
            drain_until_newline_async(reader).await?;
            return Err(ProtocolError::FrameTooLarge);
        }
        let count = available.len();
        buf.extend_from_slice(available);
        reader.consume(count);
    }
}

async fn drain_until_newline_async<R: AsyncBufRead + Unpin>(
    reader: &mut R,
) -> Result<(), ProtocolError> {
    loop {
        let available = reader
            .fill_buf()
            .await
            .map_err(|source| ProtocolError::Io {
                path: PathBuf::from("socket"),
                source,
            })?;
        if available.is_empty() {
            return Ok(());
        }
        if let Some(pos) = available.iter().position(|byte| *byte == b'\n') {
            reader.consume(pos.saturating_add(1));
            return Ok(());
        }
        let count = available.len();
        reader.consume(count);
    }
}

fn pop_newline(buf: &mut Vec<u8>) {
    if buf.last() == Some(&b'\n') {
        buf.pop();
    }
    if buf.last() == Some(&b'\r') {
        buf.pop();
    }
}

fn publish_lua_config(parts: &SharedParts, shown: &mut Option<Vec<String>>) {
    let Ok(issues) = parts.lua.config_issues() else {
        return;
    };
    let issues = issues
        .into_iter()
        .map(|issue| cap(&issue))
        .collect::<Vec<_>>();
    if shown.as_ref() == Some(&issues) || (shown.is_none() && issues.is_empty()) {
        return;
    }
    parts.hub.send_event(ServerNotice::LuaConfig {
        issues: issues.clone(),
    });
    *shown = Some(issues);
}

async fn publish_services(parts: &SharedParts) {
    if let Err(error) = parts.bots.reconcile_lua().await {
        parts.hub.send_event(ServerNotice::Error {
            source: None,
            message: cap(&error),
        });
    }
    let lua = Arc::clone(&parts.lua);
    let services_host = Arc::clone(&parts.services);
    let jobs = Arc::clone(&parts.jobs);
    let hub = Arc::clone(&parts.hub);
    let bus_hub = Arc::clone(&parts.hub);

    let pumped = tokio::task::spawn_blocking(move || {
        let svc_res = services::pump(&services_host, &lua);
        if let Ok(notices) = &svc_res {
            for notice in notices {
                if let ServerNotice::Service { name, state, .. } = notice
                    && state == "failed"
                {
                    let _ = jobs.emit_crash(&lua, name);
                }
            }
        }
        for event in bus_hub.drain_bus() {
            let _ = jobs.emit_event(&lua, &event.name, &event.payload);
        }
        let tick_res = jobs.tick(&lua);
        (svc_res, tick_res)
    })
    .await;

    if let Ok((svc_res, tick_res)) = pumped {
        match svc_res {
            Ok(notices) => {
                for notice in notices {
                    let notice = match notice {
                        ServerNotice::Error { source, message } => ServerNotice::Error {
                            source,
                            message: cap(&message),
                        },
                        other => other,
                    };
                    hub.send_event(notice);
                }
            }
            Err(message) => hub.send_event(ServerNotice::Error {
                source: None,
                message: cap(&message),
            }),
        }
        match tick_res {
            Ok(changed) => {
                for id in changed {
                    hub.send_event(ServerNotice::Job { id });
                }
            }
            Err(message) => {
                hub.send_event(ServerNotice::Error {
                    source: None,
                    message: cap(&message),
                });
                hub.send_event(super::lua_config_event(vec![message]));
            }
        }
    }

    start_queued_job(parts);
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;

    use super::bind_socket;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Result<Self, String> {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|error| error.to_string())?
                .as_nanos();
            let dir = std::env::temp_dir().join(format!(
                "mancer-bind-{label}-{}-{nanos}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
            Ok(Self(dir))
        }

        fn socket(&self) -> PathBuf {
            self.0.join("mancerd.sock")
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_live_socket_is_left_in_place() -> Result<(), String> {
        let dir = TempDir::new("live")?;
        let path = dir.socket();
        let listener = UnixListener::bind(&path).map_err(|error| error.to_string())?;
        let before = std::fs::symlink_metadata(&path)
            .map_err(|error| error.to_string())?
            .ino();
        let error = bind_socket(&path).err().ok_or("live socket was replaced")?;
        if !error.to_string().contains("already listening") {
            return Err(error.to_string());
        }
        let after = std::fs::symlink_metadata(&path)
            .map_err(|error| error.to_string())?
            .ino();
        if before != after {
            return Err("the live socket inode changed".to_string());
        }
        drop(listener);
        Ok(())
    }

    #[test]
    fn a_stale_socket_is_replaced() -> Result<(), String> {
        let dir = TempDir::new("stale")?;
        let path = dir.socket();
        let listener = UnixListener::bind(&path).map_err(|error| error.to_string())?;
        drop(listener);
        if !path.exists() {
            return Err("the stale socket file is missing".to_string());
        }
        let bound = bind_socket(&path).map_err(|error| error.to_string())?;
        std::os::unix::net::UnixStream::connect(&path).map_err(|error| error.to_string())?;
        drop(bound);
        Ok(())
    }
}
