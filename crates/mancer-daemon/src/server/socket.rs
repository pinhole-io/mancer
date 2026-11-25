//! Socket accept loop, one session, and the prompt path.

use std::io::{BufReader, ErrorKind};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mancer_acp::PermissionAsk;
use mancer_lua::{InMemoryStore, MemoryStore, Runtime};
use mancer_protocol::{
    ProtocolError, ServerNotice, cap, chmod_socket, mcp_socket_path, prepare_socket_dir,
    read_frame, replace_socket,
};
use porque::turn::TurnEngine;
use tokio::runtime::Handle;

use crate::agents::{self, Roster};
use crate::jobs::JobHost;
use crate::services::{self, ServiceHost};
use crate::terminal::TerminalHost;
use crate::{DaemonError, Settings};

use super::dispatch::*;
use super::hub::*;
use super::mcp_sessions::*;
use super::turn::*;

pub(super) const READ_WAIT: Duration = Duration::from_millis(200);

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

pub(super) async fn listen(
    settings: Settings,
    stop: Arc<AtomicBool>,
    ready: &mut Option<Sender<Result<(), DaemonError>>>,
) -> Result<(), DaemonError> {
    // Bind before Porque. A slow database must not keep the window from opening.
    let listener = match bind_socket(&settings.socket) {
        Ok(listener) => listener,
        Err(error) => return Err(error),
    };
    let memory = Arc::new(InMemoryStore::default());
    let porque = crate::porque::open().await;
    let lua = match Runtime::open(
        settings.config_dir.clone(),
        Arc::clone(&memory) as Arc<dyn MemoryStore>,
    ) {
        Ok(runtime) => Arc::new(runtime),
        Err(error) => {
            let _ = std::fs::remove_file(&settings.socket);
            return Err(error.into());
        }
    };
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
    let on_permission = Arc::new({
        let lua = Arc::clone(&lua);
        let hub = Arc::clone(&hub);
        let project = project.clone();
        move |ask: PermissionAsk| decide_permission(&lua, &hub, &project, ask)
    });
    let embedded = specs.is_empty() && !from_cli;
    let specs = if embedded {
        vec![mancer_lua::AgentSpec {
            name: "harn".to_string(),
            argv: Vec::new(),
            system: String::new(),
        }]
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
        mcp,
    )));
    let launching = Arc::clone(&roster);
    tokio::spawn(async move {
        agents::launch_pending(&launching).await;
    });
    let supervisor = match services::open(&lua) {
        Ok(supervisor) => supervisor,
        Err(error) => {
            let _ = std::fs::remove_file(&settings.socket);
            agents::shutdown(&roster).await;
            return Err(error);
        }
    };
    let services = ServiceHost::new(supervisor, settings.config_dir.clone());
    let jobs = match JobHost::open(&lua, settings.config_dir.clone()) {
        Ok(host) => Arc::new(host),
        Err(error) => {
            let _ = std::fs::remove_file(&settings.socket);
            services.supervisor.shutdown().await;
            agents::shutdown(&roster).await;
            return Err(DaemonError::Message(error));
        }
    };
    let terminals = Arc::new(TerminalHost::new(Arc::clone(&hub)));
    let turn_runtime = Handle::current();
    let sessions = Arc::new(McpSessions {
        roster: Arc::clone(&roster),
        hub: Arc::clone(&hub),
        lua: Arc::clone(&lua),
        memory: Arc::clone(&memory),
        porque: porque.clone(),
        jobs: Arc::clone(&jobs),
        turn_runtime: turn_runtime.clone(),
        stop: Arc::clone(&stop),
    });
    let mcp_path = mcp_socket_path(&settings.socket);
    let mcp_thread = match crate::mcp::start(
        mcp_path.clone(),
        Arc::clone(&stop),
        crate::mcp::McpParts {
            jobs: Arc::clone(&jobs),
            services: Arc::clone(&services),
            lua: Arc::clone(&lua),
            sessions,
            project: project.clone(),
        },
    ) {
        Ok(thread) => thread,
        Err(error) => {
            let _ = std::fs::remove_file(&settings.socket);
            services.supervisor.shutdown().await;
            agents::shutdown(&roster).await;
            return Err(error);
        }
    };
    signal_ready(ready)?;
    watch_stop(Arc::clone(&stop), settings.socket.clone());
    let parts = Loop {
        hub: &hub,
        lua: &lua,
        roster: &roster,
        memory: &memory,
        porque: &porque,
        services: &services,
        jobs: &jobs,
        terminals: &terminals,
        turn_runtime: &turn_runtime,
    };
    let tick_stop = Arc::clone(&stop);
    let tick_hub = Arc::clone(&hub);
    let tick_lua = Arc::clone(&lua);
    let tick_roster = Arc::clone(&roster);
    let tick_memory = Arc::clone(&memory);
    let tick_porque = porque.clone();
    let tick_services = Arc::clone(&services);
    let tick_jobs = Arc::clone(&jobs);
    let tick_terminals = Arc::clone(&terminals);
    let tick_runtime = turn_runtime.clone();
    let ticker = std::thread::Builder::new()
        .name("mancer-tick".to_string())
        .spawn(move || {
            while !tick_stop.load(Ordering::Relaxed) {
                std::thread::sleep(READ_WAIT);
                let parts = Loop {
                    hub: &tick_hub,
                    lua: &tick_lua,
                    roster: &tick_roster,
                    memory: &tick_memory,
                    porque: &tick_porque,
                    services: &tick_services,
                    jobs: &tick_jobs,
                    terminals: &tick_terminals,
                    turn_runtime: &tick_runtime,
                };
                publish_services(&parts);
            }
        })
        .map_err(|source| DaemonError::Io {
            path: PathBuf::from("mancer-tick"),
            source,
        })?;
    accept_loop(&listener, &stop, &parts);
    terminals.shutdown_all();
    let _ = ticker.join();
    stop.store(true, Ordering::Relaxed);
    let _ = UnixStream::connect(&mcp_path);
    let _ = mcp_thread.join();
    let _ = std::fs::remove_file(&mcp_path);
    let _ = std::fs::remove_file(&settings.socket);
    services.supervisor.shutdown().await;
    agents::shutdown(&roster).await;
    Ok(())
}

pub(super) fn signal_ready(
    ready: &mut Option<Sender<Result<(), DaemonError>>>,
) -> Result<(), DaemonError> {
    if let Some(sender) = ready.take() {
        sender
            .send(Ok(()))
            .map_err(|_| DaemonError::Message("the ready channel closed".to_string()))?;
    }
    Ok(())
}

pub(super) fn watch_stop(stop: Arc<AtomicBool>, socket: PathBuf) {
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            stop.store(true, Ordering::Relaxed);
            let _ = UnixStream::connect(&socket);
        }
    });
}

pub(super) fn bind_socket(path: &Path) -> Result<UnixListener, DaemonError> {
    if let Some(parent) = path.parent() {
        let parent = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        };
        prepare_socket_dir(parent)?;
    }
    replace_socket(path)?;
    let listener = UnixListener::bind(path).map_err(|source| DaemonError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    chmod_socket(path)?;
    Ok(listener)
}

#[derive(Clone, Copy)]
pub(super) struct Loop<'a> {
    pub(super) hub: &'a Arc<Hub>,
    pub(super) lua: &'a Arc<Runtime>,
    pub(super) roster: &'a Arc<Mutex<Roster>>,
    pub(super) memory: &'a Arc<InMemoryStore>,
    pub(super) porque: &'a Option<Arc<TurnEngine>>,
    pub(super) services: &'a Arc<ServiceHost>,
    pub(super) jobs: &'a Arc<JobHost>,
    pub(super) terminals: &'a Arc<TerminalHost>,
    pub(super) turn_runtime: &'a Handle,
}

pub(super) fn accept_loop(listener: &UnixListener, stop: &AtomicBool, parts: &Loop<'_>) {
    let hub = parts.hub;
    while !stop.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, _)) => {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                serve_stream(stream, stop, parts);
                parts.terminals.shutdown_all();
                hub.deny_pending();
                hub.join_turn();
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    hub.deny_pending();
    hub.join_turn();
}

pub(super) fn serve_stream(stream: UnixStream, stop: &AtomicBool, parts: &Loop<'_>) {
    let hub = parts.hub;
    if stream.set_read_timeout(Some(READ_WAIT)).is_err() {
        return;
    }
    let Ok(reader_stream) = stream.try_clone() else {
        return;
    };
    let generation = hub.attach(stream);
    let mut reader = BufReader::new(reader_stream);
    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        match read_frame(&mut reader) {
            Ok(bytes) => dispatch(&bytes, parts),
            Err(error) if is_timeout(&error) => {}
            Err(ProtocolError::Disconnected) => break,
            Err(ProtocolError::FrameTooLarge) => hub.send_event(ServerNotice::Error {
                message: cap("the socket frame is larger than 1 MiB"),
            }),
            Err(error) => {
                hub.send_event(ServerNotice::Error {
                    message: cap(&error.to_string()),
                });
                break;
            }
        }
    }
    hub.detach(generation);
}

pub(super) fn is_timeout(error: &ProtocolError) -> bool {
    match error {
        ProtocolError::Io { source, .. } => {
            matches!(source.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock)
        }
        _ => false,
    }
}

pub(super) fn publish_services(parts: &Loop<'_>) {
    let Loop {
        hub,
        lua,
        services,
        jobs,
        ..
    } = *parts;
    match services::pump(lua, &services.supervisor) {
        Ok(notices) => {
            for notice in notices {
                if let ServerNotice::Service { name, state, .. } = &notice
                    && state == "failed"
                {
                    let _ = jobs.emit_crash(lua, name);
                }
                let notice = match notice {
                    ServerNotice::Error { message } => ServerNotice::Error {
                        message: cap(&message),
                    },
                    other => other,
                };
                hub.send_event(notice);
            }
        }
        Err(message) => hub.send_event(ServerNotice::Error {
            message: cap(&message),
        }),
    }
    match jobs.tick(lua) {
        Ok(changed) => {
            for id in changed {
                hub.send_event(ServerNotice::Job { id });
            }
        }
        Err(message) => hub.send_event(ServerNotice::Error {
            message: cap(&message),
        }),
    }
    start_queued_job(parts);
}
