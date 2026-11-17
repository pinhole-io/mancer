//! Socket accept loop, one session, and the prompt path.

use std::io::{BufReader, ErrorKind};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use harn::runtime::{Session, ToolAnswer, ToolAsk, TurnTrace};
use mancer_acp::{AgentHandle, PermissionAsk, UpdateKind};
use mancer_lua::{InMemoryStore, MemoryStore, Outcome, Reload, Runtime, UpdateEffect};
use mancer_protocol::{
    CODE_INTERNAL, CODE_NO_PERMISSION, CODE_NO_SESSION, CODE_SESSION_OPEN, CODE_TURN, ClientFrame,
    Decision, MemoryMarker, PermissionRequest, ProtocolError, RequestId, ServerNotice, SessionId,
    ToolKind, cap, chmod_socket, decode_client_frame, encode_error, encode_event, encode_result,
    prepare_socket_dir, read_frame, write_frame,
};
use tokio::runtime::Handle;

use crate::review::{self, ReviewOp};
use crate::services::{self, ServiceHost, ServiceOp};
use crate::{AGENT_NAME, DaemonError, Settings, resolve_argv};

const READ_WAIT: Duration = Duration::from_millis(200);

enum Brain {
    Acp(AgentHandle),
    Harn(Box<Session>),
}

async fn shutdown_brain(brain: &Brain) {
    if let Brain::Harn(session) = brain {
        session.shutdown().await;
    }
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

async fn listen(
    settings: Settings,
    stop: Arc<AtomicBool>,
    ready: &mut Option<Sender<Result<(), DaemonError>>>,
) -> Result<(), DaemonError> {
    let memory = Arc::new(InMemoryStore::default());
    let lua = Arc::new(Runtime::open(
        settings.config_dir.clone(),
        Arc::clone(&memory) as Arc<dyn MemoryStore>,
    )?);
    let argv = resolve_argv(&settings.agent, lua.agent_argv()?);
    let project = settings.project.clone();
    let hub = Arc::new(Hub::new(project.clone()));
    let on_permission = {
        let lua = Arc::clone(&lua);
        let hub = Arc::clone(&hub);
        let project = project.clone();
        move |ask: PermissionAsk| decide_permission(&lua, &hub, &project, ask)
    };
    let brain = if argv.is_empty() {
        Brain::Harn(Box::new(
            Session::open(&project)
                .await
                .map_err(|error| DaemonError::Message(error.to_string()))?,
        ))
    } else {
        Brain::Acp(AgentHandle::launch(argv, project, on_permission).await?)
    };
    let brain = Arc::new(brain);
    let supervisor = match services::open(&lua) {
        Ok(supervisor) => supervisor,
        Err(error) => {
            shutdown_brain(&brain).await;
            return Err(error);
        }
    };
    let services = ServiceHost::new(supervisor, settings.config_dir.clone());
    let listener = match bind_socket(&settings.socket) {
        Ok(listener) => listener,
        Err(error) => {
            services.supervisor.shutdown().await;
            shutdown_brain(&brain).await;
            return Err(error);
        }
    };
    signal_ready(ready)?;
    watch_stop(Arc::clone(&stop), settings.socket.clone());
    let turn_runtime = Handle::current();
    let parts = Loop {
        hub: &hub,
        lua: &lua,
        brain: &brain,
        memory: &memory,
        services: &services,
        turn_runtime: &turn_runtime,
    };
    accept_loop(&listener, &stop, &parts);
    let _ = std::fs::remove_file(&settings.socket);
    services.supervisor.shutdown().await;
    shutdown_brain(&brain).await;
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

fn watch_stop(stop: Arc<AtomicBool>, socket: PathBuf) {
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            stop.store(true, Ordering::Relaxed);
            let _ = UnixStream::connect(&socket);
        }
    });
}

fn bind_socket(path: &Path) -> Result<UnixListener, DaemonError> {
    if let Some(parent) = path.parent() {
        let parent = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        };
        prepare_socket_dir(parent)?;
    }
    if path.exists() {
        std::fs::remove_file(path).map_err(|source| DaemonError::Io {
            path: path.to_path_buf(),
            source,
        })?;
    }
    let listener = UnixListener::bind(path).map_err(|source| DaemonError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    chmod_socket(path)?;
    Ok(listener)
}

#[derive(Clone, Copy)]
struct Loop<'a> {
    hub: &'a Arc<Hub>,
    lua: &'a Arc<Runtime>,
    brain: &'a Arc<Brain>,
    memory: &'a Arc<InMemoryStore>,
    services: &'a Arc<ServiceHost>,
    turn_runtime: &'a Handle,
}

fn accept_loop(listener: &UnixListener, stop: &AtomicBool, parts: &Loop<'_>) {
    let hub = parts.hub;
    while !stop.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, _)) => {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                serve_stream(stream, stop, parts);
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

fn serve_stream(stream: UnixStream, stop: &AtomicBool, parts: &Loop<'_>) {
    let Loop {
        hub, lua, services, ..
    } = *parts;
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
            Err(error) if is_timeout(&error) => publish_services(hub, lua, services),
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

fn is_timeout(error: &ProtocolError) -> bool {
    match error {
        ProtocolError::Io { source, .. } => {
            matches!(source.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock)
        }
        _ => false,
    }
}

fn publish_services(hub: &Hub, lua: &Runtime, services: &ServiceHost) {
    match services::pump(lua, &services.supervisor) {
        Ok(notices) => {
            for notice in notices {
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
}

fn dispatch(bytes: &[u8], parts: &Loop<'_>) {
    let Loop {
        hub,
        lua,
        brain,
        memory,
        services,
        turn_runtime,
    } = *parts;
    match decode_client_frame(bytes) {
        ClientFrame::Start { id } => hub.start_session(id),
        ClientFrame::Prompt {
            id,
            session_id,
            text,
        } => {
            hub.spawn_turn(TurnJob {
                id,
                session: session_id,
                text,
                lua: Arc::clone(lua),
                brain: Arc::clone(brain),
                memory: Arc::clone(memory),
                turn_runtime: turn_runtime.clone(),
            });
        }
        ClientFrame::Decide {
            id,
            session_id,
            request_id,
            decision,
        } => hub.answer(id, &session_id, &request_id, decision),
        ClientFrame::Threads { id, session_id } => {
            desk(hub, id, &session_id, brain, turn_runtime, DeskCall::Threads);
        }
        ClientFrame::Open {
            id,
            session_id,
            thread_id,
        } => desk(
            hub,
            id,
            &session_id,
            brain,
            turn_runtime,
            DeskCall::Open(thread_id),
        ),
        ClientFrame::Models { id, session_id } => {
            desk(hub, id, &session_id, brain, turn_runtime, DeskCall::Models);
        }
        ClientFrame::Model {
            id,
            session_id,
            model,
        } => desk(
            hub,
            id,
            &session_id,
            brain,
            turn_runtime,
            DeskCall::Model(model),
        ),
        ClientFrame::Thinking {
            id,
            session_id,
            level,
        } => desk(
            hub,
            id,
            &session_id,
            brain,
            turn_runtime,
            DeskCall::Thinking(level),
        ),
        ClientFrame::Paths {
            id,
            session_id,
            query,
        } => desk(
            hub,
            id,
            &session_id,
            brain,
            turn_runtime,
            DeskCall::Paths(query),
        ),
        ClientFrame::Delete {
            id,
            session_id,
            thread_id,
        } => desk(
            hub,
            id,
            &session_id,
            brain,
            turn_runtime,
            DeskCall::Delete(thread_id),
        ),
        ClientFrame::ServiceList { id, session_id } => {
            service_call(hub, id, &session_id, services, lua, ServiceOp::List);
        }
        ClientFrame::ServiceLogs {
            id,
            session_id,
            service_id,
        } => service_call(
            hub,
            id,
            &session_id,
            services,
            lua,
            ServiceOp::Logs(service_id),
        ),
        ClientFrame::ServiceStart {
            id,
            session_id,
            name,
            project,
            run,
        } => service_call(
            hub,
            id,
            &session_id,
            services,
            lua,
            ServiceOp::Start {
                session_id: session_id.as_str().to_string(),
                name,
                project,
                run,
            },
        ),
        ClientFrame::ServiceStop {
            id,
            session_id,
            service_id,
        } => service_call(
            hub,
            id,
            &session_id,
            services,
            lua,
            ServiceOp::Stop(service_id),
        ),
        ClientFrame::ServiceRestart {
            id,
            session_id,
            service_id,
        } => service_call(
            hub,
            id,
            &session_id,
            services,
            lua,
            ServiceOp::Restart(service_id),
        ),
        ClientFrame::ServicePersist {
            id,
            session_id,
            service_id,
        } => service_call(
            hub,
            id,
            &session_id,
            services,
            lua,
            ServiceOp::Persist(service_id),
        ),
        ClientFrame::ReviewList { id, session_id } => {
            review_call(hub, id, &session_id, ReviewOp::List);
        }
        ClientFrame::ReviewDiff {
            id,
            session_id,
            review_id,
        } => review_call(hub, id, &session_id, ReviewOp::Diff(review_id)),
        ClientFrame::ReviewAccept {
            id,
            session_id,
            review_id,
        } => review_call(hub, id, &session_id, ReviewOp::Accept(review_id)),
        ClientFrame::ReviewToss {
            id,
            session_id,
            review_id,
        } => review_call(hub, id, &session_id, ReviewOp::Toss(review_id)),
        ClientFrame::Reject { id, code, message } => hub.send_error(id, code, &message),
    }
}

fn review_call(hub: &Arc<Hub>, id: u64, session: &SessionId, op: ReviewOp) {
    if let Err((code, message)) = hub.ready(session, false) {
        hub.send_error(Some(id), code, message);
        return;
    }
    let worker = Arc::clone(hub);
    let project = worker.project.clone();
    let spawned = std::thread::Builder::new()
        .name("mancer-desk".to_string())
        .spawn(move || match review::run(&project, op) {
            Ok(value) => worker.send_result(id, &value),
            Err(message) => worker.send_error(Some(id), CODE_INTERNAL, &message),
        });
    if spawned.is_err() {
        hub.send_error(Some(id), CODE_TURN, "the review call failed");
    }
}

fn service_call(
    hub: &Arc<Hub>,
    id: u64,
    session: &SessionId,
    services: &Arc<ServiceHost>,
    lua: &Arc<Runtime>,
    op: ServiceOp,
) {
    if let Err((code, message)) = hub.ready(session, false) {
        hub.send_error(Some(id), code, message);
        return;
    }
    let worker = Arc::clone(hub);
    let services = Arc::clone(services);
    let lua = Arc::clone(lua);
    let spawned = std::thread::Builder::new()
        .name("mancer-desk".to_string())
        .spawn(move || match services::run(&services, &lua, op) {
            Ok(value) => worker.send_result(id, &value),
            Err(message) => worker.send_error(Some(id), CODE_INTERNAL, &message),
        });
    if spawned.is_err() {
        hub.send_error(Some(id), CODE_TURN, "the service call failed");
    }
}

enum DeskCall {
    Threads,
    Open(Option<String>),
    Models,
    Model(String),
    Thinking(String),
    Paths(String),
    Delete(String),
}

impl DeskCall {
    fn blocks(&self) -> bool {
        matches!(
            self,
            Self::Open(_) | Self::Model(_) | Self::Thinking(_) | Self::Delete(_)
        )
    }
}

fn desk(
    hub: &Arc<Hub>,
    id: u64,
    session: &SessionId,
    brain: &Arc<Brain>,
    turn_runtime: &Handle,
    call: DeskCall,
) {
    if let Err((code, message)) = hub.ready(session, call.blocks()) {
        hub.send_error(Some(id), code, message);
        return;
    }
    if let Brain::Acp(agent) = brain.as_ref() {
        acp_desk(hub, id, agent, call);
        return;
    }
    let hub = Arc::clone(hub);
    let worker = Arc::clone(&hub);
    let brain = Arc::clone(brain);
    let turn_runtime = turn_runtime.clone();
    let spawned = std::thread::Builder::new()
        .name("mancer-desk".to_string())
        .spawn(move || {
            let result = turn_runtime.block_on(run_desk(&brain, call));
            match result {
                Ok(value) => worker.send_result(id, &value),
                Err(message) => worker.send_error(Some(id), CODE_TURN, &message),
            }
        });
    if spawned.is_err() {
        hub.send_error(Some(id), CODE_TURN, "the desk call failed");
    }
}

async fn run_desk(brain: &Brain, call: DeskCall) -> Result<serde_json::Value, String> {
    let Brain::Harn(session) = brain else {
        return Err("this agent has no threads".to_string());
    };
    match call {
        DeskCall::Threads => {
            let rows = session.threads().await.map_err(|error| error.to_string())?;
            let threads = rows
                .into_iter()
                .map(|row| {
                    serde_json::json!({
                        "id": row.id,
                        "preview": shown_preview(&row.preview),
                        "updated_at": row.updated_at,
                    })
                })
                .collect::<Vec<_>>();
            Ok(serde_json::json!({ "threads": threads }))
        }
        DeskCall::Open(thread_id) => {
            let view = session
                .open_thread(thread_id.as_deref())
                .await
                .map_err(|error| error.to_string())?;
            Ok(opened_json(view))
        }
        DeskCall::Delete(thread_id) => {
            let opened = session
                .delete_thread(&thread_id)
                .await
                .map_err(|error| error.to_string())?;
            Ok(serde_json::json!({
                "opened": opened.map(opened_json),
            }))
        }
        DeskCall::Models => {
            let choices = session.models().await.map_err(|error| error.to_string())?;
            Ok(serde_json::json!({
                "current": choices.current,
                "thinking": choices.thinking,
                "models": choices.models,
                "levels": choices.levels,
            }))
        }
        DeskCall::Model(model) => {
            let levels = session
                .set_model(&model)
                .await
                .map_err(|error| error.to_string())?;
            Ok(serde_json::json!({ "levels": levels }))
        }
        DeskCall::Thinking(level) => {
            session
                .set_thinking(&level)
                .await
                .map_err(|error| error.to_string())?;
            Ok(serde_json::json!({}))
        }
        DeskCall::Paths(query) => {
            let paths = session
                .paths(&query)
                .await
                .map_err(|error| error.to_string())?;
            Ok(serde_json::json!({ "paths": paths }))
        }
    }
}

fn acp_desk(hub: &Arc<Hub>, id: u64, agent: &mancer_acp::AgentHandle, call: DeskCall) {
    let agent = agent.clone();
    let project = hub.project.clone();
    let worker = Arc::clone(hub);
    let spawned = std::thread::Builder::new()
        .name("mancer-desk".to_string())
        .spawn(move || {
            let result = match call {
                DeskCall::Threads => agent.threads().map(|threads| {
                    serde_json::json!({
                        "threads": threads
                            .into_iter()
                            .map(|row| serde_json::json!({
                                "id": row.id,
                                "preview": row.preview,
                                "updated_at": row.updated_at,
                            }))
                            .collect::<Vec<_>>()
                    })
                }),
                DeskCall::Open(thread_id) => agent
                    .open(thread_id.as_deref())
                    .map(|opened| acp_opened_json(&opened)),
                DeskCall::Models => agent.models().map(|list| {
                    serde_json::json!({
                        "current": list.current,
                        "thinking": list.thinking,
                        "models": list.models,
                        "levels": list.levels,
                    })
                }),
                DeskCall::Model(model) => agent
                    .set_model(&model)
                    .map(|levels| serde_json::json!({ "levels": levels })),
                DeskCall::Thinking(level) => {
                    agent.set_thinking(&level).map(|()| serde_json::json!({}))
                }
                DeskCall::Paths(query) => Ok(serde_json::json!({
                    "paths": project_paths(&project, &query)
                })),
                DeskCall::Delete(thread_id) => agent.delete(&thread_id).map(|opened| {
                    serde_json::json!({
                        "opened": opened.as_ref().map(acp_opened_json),
                    })
                }),
            };
            match result {
                Ok(value) => worker.send_result(id, &value),
                Err(error) => worker.send_error(Some(id), CODE_TURN, &error.to_string()),
            }
        });
    if spawned.is_err() {
        hub.send_error(Some(id), CODE_TURN, "the desk call failed");
    }
}

fn acp_opened_json(opened: &mancer_acp::AcpOpened) -> serde_json::Value {
    serde_json::json!({
        "id": opened.id,
        "preview": opened.preview,
        "updated_at": opened.updated_at,
        "model": opened.model,
        "thinking": opened.thinking,
        "levels": opened.levels,
        "lines": opened.lines.iter().map(|line| serde_json::json!({
            "role": line.role,
            "text": line.text,
        })).collect::<Vec<_>>(),
    })
}

fn project_paths(root: &Path, query: &str) -> Vec<String> {
    const SCAN: usize = 4_000;
    let needle = query.trim().to_lowercase();
    let mut found = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    let mut seen = 0usize;
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            seen += 1;
            if seen > SCAN {
                return filter_paths(&needle, &found);
            }
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if matches!(name, ".git" | ".harn" | "target" | "node_modules") {
                continue;
            }
            let path = entry.path();
            let Ok(relative) = path.strip_prefix(root) else {
                continue;
            };
            let text = relative.to_string_lossy().replace('\\', "/");
            if path.is_dir() {
                pending.push(path);
            }
            if !text.is_empty() {
                found.push(text);
            }
        }
    }
    filter_paths(&needle, &found)
}

fn filter_paths(needle: &str, paths: &[String]) -> Vec<String> {
    const MAX: usize = 20;
    let mut starts = Vec::new();
    let mut rest = Vec::new();
    for path in paths {
        let lower = path.to_lowercase();
        let name = lower.rsplit('/').next().unwrap_or(&lower);
        if needle.is_empty() || lower.starts_with(needle) || name.starts_with(needle) {
            starts.push(path.clone());
        } else if lower.contains(needle) {
            rest.push(path.clone());
        }
        if needle.is_empty() && starts.len() == MAX {
            break;
        }
    }
    starts.truncate(MAX);
    if starts.len() < MAX {
        let room = MAX - starts.len();
        starts.extend(rest.into_iter().take(room));
    }
    starts
}

fn opened_json(view: harn::runtime::ThreadView) -> serde_json::Value {
    let lines = view
        .lines
        .into_iter()
        .map(|line| {
            serde_json::json!({
                "role": match line.kind {
                    harn::runtime::LineKind::User => "user",
                    harn::runtime::LineKind::Assistant => "assistant",
                    harn::runtime::LineKind::Thinking => "thinking",
                    harn::runtime::LineKind::Tool => "tool",
                },
                "text": line.text,
            })
        })
        .collect::<Vec<_>>();
    serde_json::json!({
        "id": view.id,
        "preview": shown_preview(&view.preview),
        "updated_at": view.updated_at,
        "model": view.model,
        "thinking": view.thinking,
        "levels": harn::runtime::thinking_levels(&view.model),
        "lines": lines,
    })
}

fn shown_preview(preview: &str) -> String {
    if preview.is_empty() {
        "New thread".to_string()
    } else {
        preview.to_string()
    }
}

fn decide_permission(lua: &Runtime, hub: &Hub, project: &Path, ask: PermissionAsk) -> Decision {
    if let Ok(Reload::Failed(message)) = lua.reload_if_changed() {
        hub.send_event(ServerNotice::Error {
            message: cap(&message),
        });
    }
    let path = ask.path.as_deref().map(Path::new);
    let outcome = lua.decide(ask.kind, ask.command.as_deref(), path, project);
    match outcome {
        Ok(Outcome::Allow) => Decision::Allow,
        Ok(Outcome::Deny) => Decision::Deny,
        Ok(Outcome::Ask) => ask_user(lua, hub, ask),
        Err(error) => {
            hub.send_event(ServerNotice::Error {
                message: cap(&error.to_string()),
            });
            Decision::Deny
        }
    }
}

fn ask_user(lua: &Runtime, hub: &Hub, ask: PermissionAsk) -> Decision {
    let unanswered = lua
        .permission_wait()
        .map(|(_, decision)| decision)
        .unwrap_or(Decision::Deny);
    let Some(pending) = hub.begin_permission(&ask) else {
        return Decision::Deny;
    };
    hub.send_event(ServerNotice::PermissionRequested {
        request: pending.request,
    });
    // The window stays on this ask until Allow, Deny, or the client leaves.
    let decision = pending.rx.recv().unwrap_or(unanswered);
    hub.clear_permission(&pending.id);
    decision
}

struct TurnJob {
    id: u64,
    session: SessionId,
    text: String,
    lua: Arc<Runtime>,
    brain: Arc<Brain>,
    memory: Arc<InMemoryStore>,
    turn_runtime: Handle,
}

fn run_turn(hub: Arc<Hub>, job: TurnJob) {
    let TurnJob {
        id,
        session,
        text,
        lua,
        brain,
        memory,
        turn_runtime,
    } = job;
    let _guard = TurnGuard { hub: &hub };
    let native = matches!(brain.as_ref(), Brain::Harn(_));
    if let Ok(Reload::Failed(message)) = lua.reload_if_changed() {
        hub.send_event(ServerNotice::Error {
            message: cap(&message),
        });
    }
    let effect = match lua.prepare_prompt(session.as_str(), &text, AGENT_NAME, native) {
        Ok(effect) => effect,
        Err(error) => {
            finish_error(&hub, id, &error.to_string());
            return;
        }
    };
    emit_notes(&hub, &effect.notes);
    if let Some(message) = effect.aborted {
        finish_error(&hub, id, &message);
        return;
    }
    if effect.injected {
        hub.send_event(ServerNotice::Memory {
            marker: MemoryMarker::Injected,
            text: "memory injected".to_string(),
        });
    }
    let failed = Arc::new(Mutex::new(None));
    let transcript = Arc::new(Mutex::new(String::new()));
    let body = match brain.as_ref() {
        Brain::Acp(agent) => {
            let output = agent.prompt(&effect.text, {
                let failed = Arc::clone(&failed);
                let transcript = Arc::clone(&transcript);
                let hub = Arc::clone(&hub);
                let lua = Arc::clone(&lua);
                let session = session.clone();
                move |update| {
                    match update.kind {
                        UpdateKind::Assistant if !update.text.is_empty() => {
                            remember_assistant(&transcript, &hub, &update.text);
                        }
                        UpdateKind::ToolCall
                            if !update.text.is_empty()
                                || !update.tool_input.is_empty()
                                || !update.tool_output.is_empty() =>
                        {
                            hub.send_event(ServerNotice::Tool {
                                id: update.tool_id.clone(),
                                text: clip(&update.text, 500),
                                input: update.tool_input.clone(),
                                output: update.tool_output.clone(),
                            });
                        }
                        UpdateKind::Thinking if !update.text.is_empty() => {
                            hub.send_event(ServerNotice::Thinking {
                                text: clip(&update.text, 8_000),
                            });
                        }
                        UpdateKind::Assistant
                        | UpdateKind::ToolCall
                        | UpdateKind::Thinking
                        | UpdateKind::Plan
                        | UpdateKind::User
                        | UpdateKind::Other => {}
                    }
                    observe(&lua, &hub, &session, &update, &failed);
                }
            });
            if let Some(message) = lock(&failed).clone() {
                let _ = output;
                finish_error(&hub, id, &message);
                return;
            }
            match output {
                Ok(output) => {
                    let assistant = lock(&transcript).clone();
                    if assistant.is_empty() {
                        output.assistant
                    } else {
                        assistant
                    }
                }
                Err(error) => {
                    finish_error(&hub, id, &error.to_string());
                    return;
                }
            }
        }
        Brain::Harn(runtime) => {
            let ask_lua = Arc::clone(&lua);
            let ask_hub = Arc::clone(&hub);
            let project = hub.project.clone();
            let reply = turn_runtime.block_on(runtime.prompt(
                &effect.text,
                {
                    let failed = Arc::clone(&failed);
                    let transcript = Arc::clone(&transcript);
                    let hub = Arc::clone(&hub);
                    let lua = Arc::clone(&lua);
                    let session = session.clone();
                    move |trace| match trace {
                        TurnTrace::Text(text) => {
                            if text.is_empty() {
                                return;
                            }
                            remember_assistant(&transcript, &hub, &text);
                            let update = mancer_acp::AgentUpdate::text(UpdateKind::Assistant, text);
                            observe(&lua, &hub, &session, &update, &failed);
                        }
                        TurnTrace::Thinking(text) => {
                            if text.is_empty() {
                                return;
                            }
                            hub.send_event(ServerNotice::Thinking {
                                text: clip(&text, 8_000),
                            });
                        }
                        TurnTrace::Tool(text) => {
                            if text.is_empty() {
                                return;
                            }
                            hub.send_event(ServerNotice::Tool {
                                id: String::new(),
                                text: clip(&text, 500),
                                input: String::new(),
                                output: String::new(),
                            });
                            let update = mancer_acp::AgentUpdate::text(UpdateKind::ToolCall, text);
                            observe(&lua, &hub, &session, &update, &failed);
                        }
                    }
                },
                move |ask| tool_decision(&ask_lua, &ask_hub, &project, ask),
            ));
            if let Some(message) = lock(&failed).clone() {
                let _ = reply;
                finish_error(&hub, id, &message);
                return;
            }
            match reply {
                Ok(reply) => {
                    if !reply.streamed && !reply.text.is_empty() {
                        remember_assistant(&transcript, &hub, &reply.text);
                    }
                    reply.text
                }
                Err(error) => {
                    finish_error(&hub, id, &error.to_string());
                    return;
                }
            }
        }
    };
    let record = format!("{text}\n{body}");
    let before = memory.writes();
    match lua.finish_turn(session.as_str(), AGENT_NAME, &record, native) {
        Ok(effect) => {
            emit_update(&hub, &effect);
            if memory.writes() != before {
                hub.send_event(ServerNotice::Memory {
                    marker: MemoryMarker::Saved,
                    text: "memory saved".to_string(),
                });
            }
            if let Some(message) = effect.aborted {
                finish_error(&hub, id, &message);
                return;
            }
        }
        Err(error) => {
            finish_error(&hub, id, &error.to_string());
            return;
        }
    }
    hub.send_event(ServerNotice::TurnEnded);
    hub.send_result(id, &serde_json::json!({}));
}

fn remember_assistant(transcript: &Mutex<String>, hub: &Hub, text: &str) {
    let mut stored = transcript
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    stored.push_str(text);
    drop(stored);
    hub.send_event(ServerNotice::Assistant {
        text: clip(text, 8_000),
    });
}

fn tool_decision(lua: &Runtime, hub: &Hub, project: &Path, ask: ToolAsk) -> ToolAnswer {
    let permission = PermissionAsk {
        title: permission_title(&ask),
        kind: kind_for(&ask.tool),
        command: ask.command.clone(),
        path: ask.path.clone(),
        allow_id: "allow".to_string(),
        deny_id: "deny".to_string(),
    };
    match decide_permission(lua, hub, project, permission) {
        Decision::Allow => ToolAnswer::Allow,
        Decision::Deny => ToolAnswer::Deny,
    }
}

fn permission_title(ask: &ToolAsk) -> String {
    if ask.detail.is_empty() {
        ask.tool.clone()
    } else {
        format!("{}: {}", ask.tool, ask.detail)
    }
}

fn kind_for(tool: &str) -> ToolKind {
    match tool {
        "read" | "ls" | "grep" => ToolKind::Read,
        "write" | "apply_patch" | "delete" => ToolKind::Edit,
        "fetch" => ToolKind::Fetch,
        _ => ToolKind::Execute,
    }
}

fn observe(
    lua: &Runtime,
    hub: &Hub,
    session: &SessionId,
    update: &mancer_acp::AgentUpdate,
    failed: &Mutex<Option<String>>,
) {
    if failed
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .is_some()
    {
        return;
    }
    match lua.observe_update(
        session.as_str(),
        AGENT_NAME,
        update.kind.as_str(),
        &update.text,
    ) {
        Ok(effect) => {
            emit_update(hub, &effect);
            if let Some(message) = effect.aborted {
                *failed.lock().unwrap_or_else(|poison| poison.into_inner()) = Some(message);
            }
        }
        Err(error) => {
            *failed.lock().unwrap_or_else(|poison| poison.into_inner()) = Some(error.to_string());
        }
    }
}

fn emit_notes(hub: &Hub, notes: &[mancer_lua::HookNote]) {
    for note in notes {
        hub.send_event(ServerNotice::Error {
            message: cap(&note.message),
        });
    }
}

fn emit_update(hub: &Hub, effect: &UpdateEffect) {
    emit_notes(hub, &effect.notes);
}

fn finish_error(hub: &Hub, id: u64, message: &str) {
    hub.send_event(ServerNotice::Error {
        message: cap(message),
    });
    hub.send_event(ServerNotice::TurnEnded);
    hub.send_error(Some(id), CODE_TURN, "the turn failed");
}

struct TurnGuard<'a> {
    hub: &'a Hub,
}

impl Drop for TurnGuard<'_> {
    fn drop(&mut self) {
        self.hub.end_turn();
    }
}

struct PendingPermission {
    id: RequestId,
    request: PermissionRequest,
    rx: Receiver<Decision>,
}

struct LivePermission {
    id: RequestId,
    tx: Sender<Decision>,
}

struct State {
    session: Option<SessionId>,
    turn_open: bool,
    pending: Option<LivePermission>,
}

struct Writer {
    generation: u64,
    stream: UnixStream,
}

struct Hub {
    writer: Mutex<Option<Writer>>,
    state: Mutex<State>,
    turn: Mutex<Option<JoinHandle<()>>>,
    next_id: AtomicU64,
    generation: AtomicU64,
    project: PathBuf,
}

impl Hub {
    fn new(project: PathBuf) -> Self {
        Self {
            writer: Mutex::new(None),
            state: Mutex::new(State {
                session: None,
                turn_open: false,
                pending: None,
            }),
            turn: Mutex::new(None),
            next_id: AtomicU64::new(1),
            generation: AtomicU64::new(1),
            project,
        }
    }

    fn attach(&self, stream: UnixStream) -> u64 {
        let generation = self.generation.fetch_add(1, Ordering::Relaxed);
        *lock(&self.writer) = Some(Writer { generation, stream });
        generation
    }

    fn detach(&self, generation: u64) {
        let mut writer = lock(&self.writer);
        if writer
            .as_ref()
            .is_some_and(|current| current.generation == generation)
        {
            *writer = None;
        }
    }

    fn ready(&self, session: &SessionId, block: bool) -> Result<(), (i64, &'static str)> {
        let state = lock(&self.state);
        if state.session.as_ref() != Some(session) {
            return Err((CODE_NO_SESSION, "the session id does not match"));
        }
        if block && (state.turn_open || state.pending.is_some()) {
            return Err((CODE_TURN, "a turn is already running"));
        }
        Ok(())
    }

    fn start_session(&self, id: u64) {
        let mut state = lock(&self.state);
        if state.session.is_some() {
            drop(state);
            self.send_error(Some(id), CODE_SESSION_OPEN, "a session is already open");
            return;
        }
        let session =
            match SessionId::new(format!("s{}", self.next_id.fetch_add(1, Ordering::Relaxed))) {
                Ok(session) => session,
                Err(error) => {
                    drop(state);
                    self.send_error(Some(id), error.code(), &error.to_string());
                    return;
                }
            };
        state.session = Some(session.clone());
        drop(state);
        self.send_result(id, &serde_json::json!({ "session_id": session.as_str() }));
    }

    fn answer(&self, id: u64, session: &SessionId, request: &RequestId, decision: Decision) {
        let mut state = lock(&self.state);
        if state.session.as_ref() != Some(session) {
            drop(state);
            self.send_error(Some(id), CODE_NO_SESSION, "the session id does not match");
            return;
        }
        let pending = state.pending.take();
        let Some(pending) = pending else {
            drop(state);
            self.send_error(Some(id), CODE_NO_PERMISSION, "no permission is waiting");
            return;
        };
        if pending.id != *request {
            state.pending = Some(pending);
            drop(state);
            self.send_error(Some(id), CODE_NO_PERMISSION, "no permission is waiting");
            return;
        }
        drop(state);
        let _ = pending.tx.send(decision);
        self.send_result(id, &serde_json::json!({}));
    }

    fn spawn_turn(self: &Arc<Self>, job: TurnJob) {
        {
            let mut state = lock(&self.state);
            if state.session.as_ref() != Some(&job.session) {
                drop(state);
                self.send_error(
                    Some(job.id),
                    CODE_NO_SESSION,
                    "the session id does not match",
                );
                return;
            }
            if state.turn_open {
                drop(state);
                self.send_error(Some(job.id), CODE_TURN, "a turn is already running");
                return;
            }
            state.turn_open = true;
        }
        let previous = lock(&self.turn).take();
        if let Some(handle) = previous {
            let _ = handle.join();
        }
        let hub = Arc::clone(self);
        let id = job.id;
        match std::thread::Builder::new()
            .name("mancer-turn".to_string())
            .spawn(move || {
                run_turn(hub, job);
            }) {
            Ok(handle) => *lock(&self.turn) = Some(handle),
            Err(error) => {
                self.end_turn();
                self.send_event(ServerNotice::Error {
                    message: cap(&error.to_string()),
                });
                self.send_error(Some(id), CODE_TURN, "the turn failed");
            }
        }
    }

    fn end_turn(&self) {
        lock(&self.state).turn_open = false;
    }

    fn join_turn(&self) {
        let handle = lock(&self.turn).take();
        if let Some(handle) = handle {
            let _ = handle.join();
        }
    }

    fn begin_permission(&self, ask: &PermissionAsk) -> Option<PendingPermission> {
        let id =
            RequestId::new(format!("r{}", self.next_id.fetch_add(1, Ordering::Relaxed))).ok()?;
        let (tx, rx) = mpsc::channel();
        let mut state = lock(&self.state);
        if state.pending.is_some() {
            return None;
        }
        state.pending = Some(LivePermission { id: id.clone(), tx });
        Some(PendingPermission {
            id: id.clone(),
            request: PermissionRequest {
                id,
                kind: ask.kind,
                title: clip(&ask.title, 200),
                command: ask.command.as_deref().map(|command| clip(command, 200)),
                path: ask.path.as_deref().map(|path| clip(path, 200)),
            },
            rx,
        })
    }

    fn clear_permission(&self, id: &RequestId) {
        let mut state = lock(&self.state);
        if state
            .pending
            .as_ref()
            .is_some_and(|pending| pending.id == *id)
        {
            state.pending = None;
        }
    }

    fn deny_pending(&self) {
        if let Some(pending) = lock(&self.state).pending.take() {
            let _ = pending.tx.send(Decision::Deny);
        }
    }

    fn send_result(&self, id: u64, result: &serde_json::Value) {
        match encode_result(id, result) {
            Ok(bytes) => self.write(&bytes),
            Err(error) => self.send_event(ServerNotice::Error {
                message: cap(&error.to_string()),
            }),
        }
    }

    fn send_error(&self, id: Option<u64>, code: i64, message: &str) {
        if let Ok(bytes) = encode_error(id, code, message) {
            self.write(&bytes);
        }
    }

    fn send_event(&self, notice: ServerNotice) {
        if let Ok(bytes) = encode_event(&notice) {
            self.write(&bytes);
        }
    }

    fn write(&self, bytes: &[u8]) {
        let mut writer = lock(&self.writer);
        let Some(current) = writer.as_mut() else {
            return;
        };
        if write_frame(&mut current.stream, bytes).is_err() {
            *writer = None;
        }
    }
}

fn clip(text: &str, max: usize) -> String {
    let mut out = String::new();
    for ch in text.chars().take(max) {
        out.push(ch);
    }
    out
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

#[cfg(test)]
mod tests {
    use super::permission_title;
    use harn::runtime::ToolAsk;

    #[test]
    fn a_permission_names_the_tool() -> Result<(), String> {
        let title = permission_title(&ToolAsk {
            tool: "dispatch".to_string(),
            detail: "This tool is not in the default read-only set.".to_string(),
            command: None,
            path: None,
        });
        if title != "dispatch: This tool is not in the default read-only set." {
            return Err(title);
        }
        Ok(())
    }
}
