//! Socket accept loop, one session, and the prompt path.

use std::io::{BufReader, ErrorKind};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use harn::runtime::{Session, ToolAnswer, ToolAsk, TurnTrace};
use mancer_acp::{PermissionAsk, UpdateKind};
use mancer_lua::{InMemoryStore, MemoryStore, Outcome, Reload, Runtime, UpdateEffect};
use mancer_protocol::{
    CODE_INTERNAL, CODE_NO_PERMISSION, CODE_NO_SESSION, CODE_PARAMS, CODE_SESSION_OPEN, CODE_TURN,
    ClientFrame, Decision, MemoryMarker, PermissionRequest, ProtocolError, RequestId, ServerNotice,
    SessionId, ToolKind, cap, chmod_socket, decode_client_frame, encode_error, encode_event,
    encode_result, mcp_socket_path, prepare_socket_dir, read_frame, write_frame,
};
use porque::turn::{TurnContextPacket, TurnEngine};
use tokio::runtime::Handle;

use crate::agents::{self, AgentView, Brain, Roster};
use crate::jobs::{JobDraft, JobHost, JobOp};
use crate::review::{self, ReviewOp};
use crate::services::{self, ServiceHost, ServiceOp};
use crate::{DaemonError, Settings};

const READ_WAIT: Duration = Duration::from_millis(200);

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
    let porque = crate::porque::open().await;
    let lua = Arc::new(Runtime::open(
        settings.config_dir.clone(),
        Arc::clone(&memory) as Arc<dyn MemoryStore>,
    )?);
    let (specs, from_cli) = agents::resolve_specs(&settings.agent, lua.agents()?);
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
    let roster = if embedded {
        Arc::new(Mutex::new(
            Roster::open(
                specs,
                from_cli,
                settings.config_dir.clone(),
                project,
                on_permission,
            )
            .await
            .map_err(DaemonError::Message)?,
        ))
    } else {
        let roster = Arc::new(Mutex::new(Roster::pending(
            specs,
            from_cli,
            settings.config_dir.clone(),
            project,
            on_permission,
        )));
        let launching = Arc::clone(&roster);
        tokio::spawn(async move {
            agents::launch_pending(&launching).await;
        });
        roster
    };
    let supervisor = match services::open(&lua) {
        Ok(supervisor) => supervisor,
        Err(error) => {
            agents::shutdown(&roster).await;
            return Err(error);
        }
    };
    let services = ServiceHost::new(supervisor, settings.config_dir.clone());
    let jobs = match JobHost::open(&lua, settings.config_dir.clone()) {
        Ok(host) => Arc::new(host),
        Err(error) => {
            services.supervisor.shutdown().await;
            agents::shutdown(&roster).await;
            return Err(DaemonError::Message(error));
        }
    };
    let listener = match bind_socket(&settings.socket) {
        Ok(listener) => listener,
        Err(error) => {
            services.supervisor.shutdown().await;
            agents::shutdown(&roster).await;
            return Err(error);
        }
    };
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
        turn_runtime: &turn_runtime,
    };
    accept_loop(&listener, &stop, &parts);
    stop.store(true, Ordering::Relaxed);
    let _ = UnixStream::connect(&mcp_path);
    let _ = mcp_thread.join();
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
    roster: &'a Arc<Mutex<Roster>>,
    memory: &'a Arc<InMemoryStore>,
    porque: &'a Option<Arc<TurnEngine>>,
    services: &'a Arc<ServiceHost>,
    jobs: &'a Arc<JobHost>,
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
            Err(error) if is_timeout(&error) => publish_services(parts),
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

fn publish_services(parts: &Loop<'_>) {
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

fn start_queued_job(parts: &Loop<'_>) {
    if parts.hub.turn_busy() {
        return;
    }
    let Some(ask) = parts.jobs.take_ask() else {
        return;
    };
    let Some(session) = parts.hub.session_id() else {
        parts.jobs.restore_ask(ask);
        return;
    };
    if !parts.hub.claim_turn() {
        parts.jobs.restore_ask(ask);
        return;
    }
    let name = ask.name.clone();
    agents::wait_boot(parts.roster);
    let looked = lock(parts.roster).brain_for(None);
    let (agent, brain) = match looked {
        Ok(pair) => pair,
        Err(message) => {
            parts.hub.end_turn();
            let _ = parts.jobs.answer(ask.run, &message);
            parts.hub.send_event(ServerNotice::Job { id: name });
            parts.hub.send_event(ServerNotice::Error {
                message: cap(&message),
            });
            parts.hub.send_event(ServerNotice::TurnEnded);
            return;
        }
    };
    parts.hub.launch_turn(TurnJob {
        id: 0,
        session,
        text: ask.prompt,
        lua: Arc::clone(parts.lua),
        brain,
        agent_name: agent,
        memory: Arc::clone(parts.memory),
        porque: parts.porque.clone(),
        turn_runtime: parts.turn_runtime.clone(),
        job_run: Some(ask.run),
        job_name: Some(name),
        jobs: Arc::clone(parts.jobs),
        fresh: false,
    });
}

fn dispatch(bytes: &[u8], parts: &Loop<'_>) {
    let Loop {
        hub,
        lua,
        roster,
        memory,
        porque,
        services,
        jobs,
        turn_runtime,
    } = *parts;
    match decode_client_frame(bytes) {
        ClientFrame::Start { id } => hub.start_session(id),
        ClientFrame::Prompt {
            id,
            session_id,
            text,
        } => {
            let open = hub.open_agent();
            let requested = if open.is_empty() { None } else { Some(open) };
            agents::wait_boot(roster);
            let (agent, brain) = match lock(roster).brain_for(requested.as_deref()) {
                Ok(pair) => pair,
                Err(message) => {
                    hub.send_error(Some(id), CODE_TURN, &message);
                    return;
                }
            };
            hub.spawn_turn(TurnJob {
                id,
                session: session_id,
                text,
                lua: Arc::clone(lua),
                brain,
                agent_name: agent,
                memory: Arc::clone(memory),
                porque: porque.clone(),
                turn_runtime: turn_runtime.clone(),
                job_run: None,
                job_name: None,
                jobs: Arc::clone(jobs),
                fresh: false,
            });
        }
        ClientFrame::Decide {
            id,
            session_id,
            request_id,
            decision,
        } => hub.answer(id, &session_id, &request_id, decision),
        ClientFrame::Threads { id, session_id } => {
            desk(
                hub,
                id,
                &session_id,
                roster,
                turn_runtime,
                DeskCall::Threads,
            );
        }
        ClientFrame::Open {
            id,
            session_id,
            agent,
            thread_id,
            folder,
        } => desk(
            hub,
            id,
            &session_id,
            roster,
            turn_runtime,
            DeskCall::Open {
                agent,
                thread_id,
                folder,
            },
        ),
        ClientFrame::Models { id, session_id } => {
            desk(hub, id, &session_id, roster, turn_runtime, DeskCall::Models);
        }
        ClientFrame::Model {
            id,
            session_id,
            model,
        } => desk(
            hub,
            id,
            &session_id,
            roster,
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
            roster,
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
            roster,
            turn_runtime,
            DeskCall::Paths(query),
        ),
        ClientFrame::Delete {
            id,
            session_id,
            agent,
            thread_id,
        } => desk(
            hub,
            id,
            &session_id,
            roster,
            turn_runtime,
            DeskCall::Delete { agent, thread_id },
        ),
        ClientFrame::ConfigGet {
            id,
            session_id,
            section,
        } => config_get(hub, id, &session_id, roster, &section),
        ClientFrame::ConfigSet {
            id,
            session_id,
            section,
            agents,
        } => config_set(hub, id, &session_id, roster, turn_runtime, &section, agents),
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
        ClientFrame::JobList { id, session_id } => {
            job_call(hub, id, &session_id, jobs, lua, JobOp::List);
        }
        ClientFrame::JobRun {
            id,
            session_id,
            job_id,
        } => job_call(hub, id, &session_id, jobs, lua, JobOp::Run(job_id)),
        ClientFrame::JobPause {
            id,
            session_id,
            job_id,
        } => job_call(hub, id, &session_id, jobs, lua, JobOp::Pause(job_id)),
        ClientFrame::JobResume {
            id,
            session_id,
            job_id,
        } => job_call(hub, id, &session_id, jobs, lua, JobOp::Resume(job_id)),
        ClientFrame::JobSave {
            id,
            session_id,
            draft,
        } => job_call(
            hub,
            id,
            &session_id,
            jobs,
            lua,
            JobOp::Save(JobDraft {
                name: draft.name,
                when: draft.when,
                catch_up: draft.catch_up,
                overlap: draft.overlap,
                rate: draft.rate,
                prompt: draft.prompt,
                project: draft.project,
                previous: draft.previous,
            }),
        ),
        ClientFrame::JobRemove {
            id,
            session_id,
            job_id,
        } => job_call(hub, id, &session_id, jobs, lua, JobOp::Remove(job_id)),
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

fn job_call(
    hub: &Arc<Hub>,
    id: u64,
    session: &SessionId,
    jobs: &Arc<JobHost>,
    lua: &Arc<Runtime>,
    op: JobOp,
) {
    if let Err((code, message)) = hub.ready(session, false) {
        hub.send_error(Some(id), code, message);
        return;
    }
    let worker = Arc::clone(hub);
    let jobs = Arc::clone(jobs);
    let lua = Arc::clone(lua);
    let spawned = std::thread::Builder::new()
        .name("mancer-desk".to_string())
        .spawn(move || match jobs.run(&lua, op) {
            Ok(value) => worker.send_result(id, &value),
            Err(message) => worker.send_error(Some(id), CODE_INTERNAL, &message),
        });
    if spawned.is_err() {
        hub.send_error(Some(id), CODE_TURN, "the job call failed");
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
    Open {
        agent: Option<String>,
        thread_id: Option<String>,
        folder: Option<String>,
    },
    Models,
    Model(String),
    Thinking(String),
    Paths(String),
    Delete {
        agent: Option<String>,
        thread_id: String,
    },
}

impl DeskCall {
    fn sets_open_agent(&self) -> bool {
        matches!(self, DeskCall::Open { .. })
    }

    fn blocks(&self) -> bool {
        matches!(
            self,
            Self::Model(_) | Self::Thinking(_) | Self::Delete { .. }
        )
    }
}

fn desk(
    hub: &Arc<Hub>,
    id: u64,
    session: &SessionId,
    roster: &Arc<Mutex<Roster>>,
    turn_runtime: &Handle,
    call: DeskCall,
) {
    if let Err((code, message)) = hub.ready(session, call.blocks()) {
        hub.send_error(Some(id), code, message);
        return;
    }
    let open_seq = if call.sets_open_agent() {
        Some(hub.begin_open())
    } else {
        None
    };
    let hub = Arc::clone(hub);
    let worker = Arc::clone(&hub);
    let roster = Arc::clone(roster);
    let turn_runtime = turn_runtime.clone();
    let spawned = std::thread::Builder::new()
        .name("mancer-desk".to_string())
        .spawn(move || {
            let result = run_desk_call(&worker, &roster, &turn_runtime, call, open_seq);
            match result {
                Ok(value) => worker.send_result(id, &value),
                Err(message) => worker.send_error(Some(id), CODE_TURN, &message),
            }
        });
    if spawned.is_err() {
        hub.send_error(Some(id), CODE_TURN, "the desk call failed");
    }
}

fn run_desk_call(
    hub: &Hub,
    roster: &Mutex<Roster>,
    turn_runtime: &Handle,
    call: DeskCall,
    open_seq: Option<u64>,
) -> Result<serde_json::Value, String> {
    agents::wait_boot(roster);
    if matches!(call, DeskCall::Threads) {
        return merged_threads(roster, turn_runtime, &hub.titles);
    }
    let requested = match &call {
        DeskCall::Open { agent, .. } | DeskCall::Delete { agent, .. } => agent.clone(),
        DeskCall::Models | DeskCall::Model(_) | DeskCall::Thinking(_) | DeskCall::Paths(_) => {
            let open = hub.open_agent();
            if open.is_empty() { None } else { Some(open) }
        }
        DeskCall::Threads => None,
    };
    let (name, brain) = lock(roster).brain_for(requested.as_deref())?;
    let mut value = match brain.as_ref() {
        Brain::Acp(agent) => acp_value(agent, &hub.project, &name, call)?,
        Brain::Harn(_) => turn_runtime.block_on(harn_value(&brain, &hub.project, &name, call))?,
    };
    if let Some(seq) = open_seq {
        if hub.turn_busy() {
            crate::titles::use_saved(&hub.titles, &name, &mut value);
        } else {
            crate::titles::apply(&hub.titles, turn_runtime, &name, &mut value);
        }
        hub.finish_open(seq, name);
    }
    Ok(value)
}

fn merged_threads(
    roster: &Mutex<Roster>,
    turn_runtime: &Handle,
    titles: &crate::titles::Titles,
) -> Result<serde_json::Value, String> {
    let running = lock(roster).running();
    let mut rows = Vec::new();
    for (name, brain) in running {
        let listed = match brain.as_ref() {
            Brain::Acp(agent) => match agent.threads() {
                Ok(rows) => rows
                    .into_iter()
                    .map(|row| {
                        (
                            row.id,
                            shown_preview(&row.preview),
                            row.updated_at,
                            row.folder,
                        )
                    })
                    .collect::<Vec<_>>(),
                Err(_) => continue,
            },
            Brain::Harn(session) => match turn_runtime.block_on(session.threads()) {
                Ok(rows) => rows
                    .into_iter()
                    .map(|row| {
                        (
                            row.id,
                            shown_preview(&row.preview),
                            row.updated_at,
                            row.folder,
                        )
                    })
                    .collect(),
                Err(_) => continue,
            },
        };
        for (id, preview, updated_at, folder) in listed {
            let preview = titles.get(&name, &id).unwrap_or(preview);
            rows.push(serde_json::json!({
                "id": id,
                "preview": preview,
                "updated_at": updated_at,
                "agent": name.clone(),
                "folder": folder,
            }));
        }
    }
    rows.sort_by(|left, right| {
        right["updated_at"]
            .as_str()
            .unwrap_or("")
            .cmp(left["updated_at"].as_str().unwrap_or(""))
    });
    Ok(serde_json::json!({ "threads": rows }))
}

fn acp_value(
    agent: &mancer_acp::AgentHandle,
    project: &Path,
    name: &str,
    call: DeskCall,
) -> Result<serde_json::Value, String> {
    match call {
        DeskCall::Threads => Err("the thread list is collected once".to_string()),
        DeskCall::Open {
            thread_id, folder, ..
        } => {
            let path = open_folder(project, thread_id.as_deref(), folder.as_deref())?;
            agent
                .open(thread_id.as_deref(), &path)
                .map(|opened| acp_opened_json(&opened, name))
                .map_err(|error| error.to_string())
        }
        DeskCall::Models => agent
            .models()
            .map(|list| {
                serde_json::json!({
                    "current": list.current,
                    "thinking": list.thinking,
                    "models": list.models,
                    "levels": list.levels,
                })
            })
            .map_err(|error| error.to_string()),
        DeskCall::Model(model) => agent
            .set_model(&model)
            .map(|list| {
                serde_json::json!({
                    "current": list.current,
                    "thinking": list.thinking,
                    "models": list.models,
                    "levels": list.levels,
                })
            })
            .map_err(|error| error.to_string()),
        DeskCall::Thinking(level) => agent
            .set_thinking(&level)
            .map(|()| serde_json::json!({}))
            .map_err(|error| error.to_string()),
        DeskCall::Paths(query) => Ok(serde_json::json!({
            "paths": project_paths(project, &query)
        })),
        DeskCall::Delete { thread_id, .. } => agent
            .delete(&thread_id)
            .map(|opened| {
                serde_json::json!({
                    "opened": opened.as_ref().map(|opened| acp_opened_json(opened, name)),
                })
            })
            .map_err(|error| error.to_string()),
    }
}

async fn harn_value(
    brain: &Brain,
    project: &Path,
    name: &str,
    call: DeskCall,
) -> Result<serde_json::Value, String> {
    let Brain::Harn(session) = brain else {
        return Err("this agent has no threads".to_string());
    };
    match call {
        DeskCall::Threads => Err("the thread list is collected once".to_string()),
        DeskCall::Open {
            thread_id, folder, ..
        } => {
            let path = open_folder(project, thread_id.as_deref(), folder.as_deref())?;
            let view = session
                .open_in(thread_id.as_deref(), Some(&path))
                .await
                .map_err(|error| error.to_string())?;
            let mut value = opened_json(view, name);
            if let Ok(choices) = session.models().await {
                value["models"] = serde_json::json!(choices.models);
            }
            Ok(value)
        }
        DeskCall::Delete { thread_id, .. } => {
            let opened = session
                .delete_thread(&thread_id)
                .await
                .map_err(|error| error.to_string())?;
            Ok(serde_json::json!({
                "opened": opened.map(|view| opened_json(view, name)),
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
            let choices = session.models().await.map_err(|error| error.to_string())?;
            Ok(serde_json::json!({
                "current": choices.current,
                "thinking": choices.thinking,
                "models": choices.models,
                "levels": levels,
            }))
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

fn acp_opened_json(opened: &mancer_acp::AcpOpened, agent: &str) -> serde_json::Value {
    serde_json::json!({
        "id": opened.id,
        "preview": opened.preview,
        "updated_at": opened.updated_at,
        "model": opened.model,
        "thinking": opened.thinking,
        "levels": opened.levels,
        "models": opened.models,
        "folder": opened.folder,
        "agent": agent,
        "lines": opened.lines.iter().map(|line| serde_json::json!({
            "role": line.role,
            "text": line.text,
        })).collect::<Vec<_>>(),
    })
}

fn open_folder(
    project: &Path,
    thread_id: Option<&str>,
    requested: Option<&str>,
) -> Result<PathBuf, String> {
    if thread_id.is_some_and(|id| !id.is_empty()) {
        return Ok(project.to_path_buf());
    }
    let path = match requested.filter(|path| !path.is_empty()) {
        Some(path) => PathBuf::from(path),
        None => project.to_path_buf(),
    };
    let canon = path
        .canonicalize()
        .map_err(|_| "the folder is missing".to_string())?;
    if !canon.is_dir() {
        return Err("the folder is not a directory".to_string());
    }
    if canon.parent().is_none() {
        return Err("the folder cannot be the root".to_string());
    }
    Ok(canon)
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

fn opened_json(view: harn::runtime::ThreadView, agent: &str) -> serde_json::Value {
    let lines = view
        .lines
        .into_iter()
        .map(|line| {
            let role = match line.kind {
                harn::runtime::LineKind::User => "user",
                harn::runtime::LineKind::Assistant => "assistant",
                harn::runtime::LineKind::Thinking => "thinking",
                harn::runtime::LineKind::Tool => "tool",
            };
            let text = if role == "user" {
                mancer_acp::strip_memory(&line.text)
            } else {
                line.text
            };
            serde_json::json!({
                "role": role,
                "text": text,
            })
        })
        .collect::<Vec<_>>();
    serde_json::json!({
        "id": view.id,
        "preview": shown_preview(&view.preview),
        "updated_at": view.updated_at,
        "model": view.model,
        "thinking": view.thinking,
        "folder": view.folder,
        "levels": harn::runtime::thinking_levels(&view.model),
        "lines": lines,
        "agent": agent,
    })
}

fn config_get(hub: &Hub, id: u64, session: &SessionId, roster: &Mutex<Roster>, section: &str) {
    if let Err((code, message)) = hub.ready(session, false) {
        hub.send_error(Some(id), code, message);
        return;
    }
    if section != "agents" {
        hub.send_error(Some(id), CODE_PARAMS, "unknown section");
        return;
    }
    agents::wait_boot(roster);
    hub.send_result(id, &agent_section(&lock(roster)));
}

fn config_set(
    hub: &Arc<Hub>,
    id: u64,
    session: &SessionId,
    roster: &Arc<Mutex<Roster>>,
    turn_runtime: &Handle,
    section: &str,
    agents: Vec<mancer_protocol::AgentConfig>,
) {
    if let Err((code, message)) = hub.ready(session, true) {
        hub.send_error(Some(id), code, message);
        return;
    }
    if section != "agents" {
        hub.send_error(Some(id), CODE_PARAMS, "unknown section");
        return;
    }
    let specs = agents
        .into_iter()
        .map(|agent| mancer_lua::AgentSpec {
            name: agent.name,
            argv: agent.argv,
        })
        .collect::<Vec<_>>();
    let roster = Arc::clone(roster);
    let worker = Arc::clone(hub);
    let turn_runtime = turn_runtime.clone();
    let spawned = std::thread::Builder::new()
        .name("mancer-config".to_string())
        .spawn(move || {
            let install_errors = agents::install_missing(&roster, &specs);
            let (tx, rx) = std::sync::mpsc::channel();
            let saving = Arc::clone(&roster);
            turn_runtime.spawn(async move {
                let result = agents::save(&saving, specs, install_errors).await;
                let _ = tx.send(result);
            });
            let result = rx
                .recv()
                .unwrap_or_else(|_| Err("the agent update stopped".to_string()));
            match result {
                Ok(views) => {
                    let from_cli = lock(&roster).from_cli();
                    worker.send_result(id, &agent_section_views(from_cli, &views));
                }
                Err(message) => worker.send_error(Some(id), CODE_TURN, &message),
            }
        });
    if spawned.is_err() {
        hub.send_error(Some(id), CODE_TURN, "the config call failed");
    }
}

fn agent_section(roster: &Roster) -> serde_json::Value {
    agent_section_views(roster.from_cli(), &roster.views())
}

fn agent_section_views(from_cli: bool, views: &[AgentView]) -> serde_json::Value {
    serde_json::json!({
        "section": "agents",
        "from_cli": from_cli,
        "agents": views.iter().map(|view| serde_json::json!({
            "name": view.name,
            "argv": view.argv,
            "state": view.state,
            "error": view.error,
        })).collect::<Vec<_>>(),
    })
}

fn shown_preview(preview: &str) -> String {
    let preview = mancer_acp::strip_memory(preview);
    if preview.is_empty() {
        "New thread".to_string()
    } else {
        preview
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
    agent_name: String,
    memory: Arc<InMemoryStore>,
    porque: Option<Arc<TurnEngine>>,
    turn_runtime: Handle,
    job_run: Option<u64>,
    job_name: Option<String>,
    jobs: Arc<JobHost>,
    fresh: bool,
}

const DYNAMIC_PROMPT_BYTES: usize = 64 * 1024;

fn choose_context(
    engine: &Option<Arc<TurnEngine>>,
    runtime: &Handle,
    memory: &InMemoryStore,
    window: &str,
    thread: &str,
    text: &str,
    native: bool,
) -> Option<TurnContextPacket> {
    if native {
        return None;
    }
    let engine = engine.as_ref()?;
    let packet = runtime.block_on(crate::porque::choose(engine, thread, text))?;
    if let Some(markdown) = dynamic_context(&packet.dynamic_prompt_md) {
        memory.prime(window, &markdown);
    }
    Some(packet)
}

fn dynamic_context(markdown: &str) -> Option<String> {
    let trimmed = markdown.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(memory_preamble(&clip_bytes(trimmed, DYNAMIC_PROMPT_BYTES)))
}

fn memory_preamble(markdown: &str) -> String {
    format!(
        "{}\n{markdown}\n{}",
        mancer_acp::MEMORY_OPEN,
        mancer_acp::MEMORY_CLOSE
    )
}

fn keep_context(
    engine: &Option<Arc<TurnEngine>>,
    runtime: &Handle,
    session: &str,
    input: &str,
    response: &str,
    context: Option<&TurnContextPacket>,
) {
    let (Some(engine), Some(context)) = (engine.as_ref(), context) else {
        return;
    };
    let _ = runtime.block_on(crate::porque::store(
        engine, session, input, response, context,
    ));
}

fn run_turn(hub: Arc<Hub>, job: TurnJob) {
    let TurnJob {
        id,
        session,
        text,
        lua,
        brain,
        agent_name,
        memory,
        porque,
        turn_runtime,
        job_run,
        job_name,
        jobs,
        fresh,
    } = job;
    let _guard = TurnGuard { hub: &hub };
    let live = job_run.is_none() && !fresh;
    // Mancer owns memory for every agent it runs, including Harn.
    let native = false;
    let mut thread = None;
    if fresh {
        match open_job_thread(&brain, &turn_runtime, &hub.project) {
            Ok(id) => {
                hub.note_reply_thread(id.clone());
                thread = Some(id);
            }
            Err(error) => {
                stop_turn(&hub, id, &jobs, job_run, job_name.as_deref(), &error);
                return;
            }
        }
    }
    if let Some(run) = job_run {
        match open_job_thread(&brain, &turn_runtime, &hub.project) {
            Ok(opened) => {
                let _ = jobs.bind_thread(run, &opened);
                if let Some(name) = job_name.as_deref() {
                    hub.send_event(ServerNotice::Job {
                        id: name.to_string(),
                    });
                }
                thread = Some(opened);
            }
            Err(error) => {
                stop_turn(&hub, id, &jobs, job_run, job_name.as_deref(), &error);
                return;
            }
        }
    }
    let thread = match thread {
        Some(thread) => thread,
        None => match ensure_open_thread(&brain, &turn_runtime) {
            Ok(thread) => thread,
            Err(error) => {
                stop_turn(&hub, id, &jobs, job_run, job_name.as_deref(), &error);
                return;
            }
        },
    };
    let chosen = choose_context(
        &porque,
        &turn_runtime,
        &memory,
        session.as_str(),
        &thread,
        &text,
        native,
    );
    if let Ok(Reload::Failed(message)) = lua.reload_if_changed() {
        hub.send_event(ServerNotice::Error {
            message: cap(&message),
        });
    }
    let effect = match lua.prepare_prompt(session.as_str(), &text, &agent_name, native) {
        Ok(effect) => effect,
        Err(error) => {
            stop_turn(
                &hub,
                id,
                &jobs,
                job_run,
                job_name.as_deref(),
                &error.to_string(),
            );
            return;
        }
    };
    emit_notes(&hub, &effect.notes);
    if let Some(message) = effect.aborted {
        stop_turn(&hub, id, &jobs, job_run, job_name.as_deref(), &message);
        return;
    }
    if effect.injected && live {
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
                let named = agent_name.clone();
                move |update| {
                    match update.kind {
                        UpdateKind::Assistant if !update.text.is_empty() => {
                            remember_assistant(&transcript, &hub, &update.text, live);
                        }
                        UpdateKind::ToolCall
                            if live
                                && (!update.text.is_empty()
                                    || !update.tool_input.is_empty()
                                    || !update.tool_output.is_empty()) =>
                        {
                            hub.send_event(ServerNotice::Tool {
                                id: update.tool_id.clone(),
                                text: clip(&update.text, 500),
                                input: update.tool_input.clone(),
                                output: update.tool_output.clone(),
                            });
                        }
                        UpdateKind::Thinking if live && !update.text.is_empty() => {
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
                    observe(&lua, &hub, &session, &named, &update, &failed);
                }
            });
            if let Some(message) = lock(&failed).clone() {
                let _ = output;
                stop_turn(&hub, id, &jobs, job_run, job_name.as_deref(), &message);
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
                    stop_turn(
                        &hub,
                        id,
                        &jobs,
                        job_run,
                        job_name.as_deref(),
                        &error.to_string(),
                    );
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
                    let named = agent_name.clone();
                    move |trace| match trace {
                        TurnTrace::Text(text) => {
                            if text.is_empty() {
                                return;
                            }
                            remember_assistant(&transcript, &hub, &text, live);
                            let update = mancer_acp::AgentUpdate::text(UpdateKind::Assistant, text);
                            observe(&lua, &hub, &session, &named, &update, &failed);
                        }
                        TurnTrace::Thinking(text) => {
                            if !live || text.is_empty() {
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
                            if live {
                                hub.send_event(ServerNotice::Tool {
                                    id: String::new(),
                                    text: clip(&text, 500),
                                    input: String::new(),
                                    output: String::new(),
                                });
                            }
                            let update = mancer_acp::AgentUpdate::text(UpdateKind::ToolCall, text);
                            observe(&lua, &hub, &session, &named, &update, &failed);
                        }
                    }
                },
                move |ask| tool_decision(&ask_lua, &ask_hub, &project, ask),
            ));
            if let Some(message) = lock(&failed).clone() {
                let _ = reply;
                stop_turn(&hub, id, &jobs, job_run, job_name.as_deref(), &message);
                return;
            }
            match reply {
                Ok(reply) => {
                    if !reply.streamed && !reply.text.is_empty() {
                        remember_assistant(&transcript, &hub, &reply.text, live);
                    }
                    reply.text
                }
                Err(error) => {
                    stop_turn(
                        &hub,
                        id,
                        &jobs,
                        job_run,
                        job_name.as_deref(),
                        &error.to_string(),
                    );
                    return;
                }
            }
        }
    };
    keep_context(
        &porque,
        &turn_runtime,
        &thread,
        &text,
        &body,
        chosen.as_ref(),
    );
    let record = format!("{text}\n{body}");
    let before = memory.writes();
    match lua.finish_turn(session.as_str(), &agent_name, &record, native) {
        Ok(effect) => {
            emit_update(&hub, &effect);
            if memory.writes() != before {
                hub.send_event(ServerNotice::Memory {
                    marker: MemoryMarker::Saved,
                    text: "memory saved".to_string(),
                });
            }
            if let Some(message) = effect.aborted {
                stop_turn(&hub, id, &jobs, job_run, job_name.as_deref(), &message);
                return;
            }
        }
        Err(error) => {
            stop_turn(
                &hub,
                id,
                &jobs,
                job_run,
                job_name.as_deref(),
                &error.to_string(),
            );
            return;
        }
    }
    if hub.titles.get(&agent_name, &thread).is_none() {
        let model = current_model(&brain, &turn_runtime);
        if let Some(title) = turn_runtime.block_on(crate::titles::name_message(&model, &text)) {
            hub.titles.remember(&agent_name, &thread, &title);
        }
    }
    let reply_text: String = body.chars().take(4_000).collect();
    hub.finish_reply(Ok(TurnReply {
        thread: hub.take_reply_thread(),
        text: reply_text,
    }));
    if let (Some(run), Some(name)) = (job_run, job_name.as_deref()) {
        let _ = jobs.answer(run, &body);
        hub.send_event(ServerNotice::Job {
            id: name.to_string(),
        });
    } else {
        hub.send_result(id, &serde_json::json!({}));
    }
    hub.send_event(ServerNotice::TurnEnded);
}

fn remember_assistant(transcript: &Mutex<String>, hub: &Hub, text: &str, live: bool) {
    let mut stored = transcript
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    stored.push_str(text);
    drop(stored);
    if !live {
        return;
    }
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

fn current_model(brain: &Brain, runtime: &Handle) -> String {
    match brain {
        Brain::Acp(agent) => agent.models().map(|list| list.current).unwrap_or_default(),
        Brain::Harn(session) => runtime
            .block_on(session.models())
            .map(|list| list.current)
            .unwrap_or_default(),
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
    agent: &str,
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
    match lua.observe_update(session.as_str(), agent, update.kind.as_str(), &update.text) {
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

fn ensure_open_thread(brain: &Brain, turn_runtime: &Handle) -> Result<String, String> {
    match brain {
        Brain::Acp(agent) => agent.ensure_thread().map_err(|error| error.to_string()),
        Brain::Harn(session) => turn_runtime
            .block_on(session.ensure_thread())
            .map_err(|error| error.to_string()),
    }
}

fn open_job_thread(brain: &Brain, turn_runtime: &Handle, folder: &Path) -> Result<String, String> {
    match brain {
        Brain::Acp(agent) => agent
            .open(None, folder)
            .map(|opened| opened.id)
            .map_err(|error| error.to_string()),
        Brain::Harn(session) => turn_runtime
            .block_on(session.open_thread(None))
            .map(|view| view.id)
            .map_err(|error| error.to_string()),
    }
}

fn stop_turn(
    hub: &Hub,
    id: u64,
    jobs: &JobHost,
    run: Option<u64>,
    name: Option<&str>,
    message: &str,
) {
    hub.finish_reply(Err(message.to_string()));
    if let (Some(run), Some(name)) = (run, name) {
        let _ = jobs.answer(run, message);
        hub.send_event(ServerNotice::Job {
            id: name.to_string(),
        });
        hub.send_event(ServerNotice::Error {
            message: cap(message),
        });
        hub.send_event(ServerNotice::TurnEnded);
        return;
    }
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

struct TurnReply {
    thread: String,
    text: String,
}

struct State {
    session: Option<SessionId>,
    turn_open: bool,
    pending: Option<LivePermission>,
    reply: Option<Sender<Result<TurnReply, String>>>,
    reply_thread: String,
    open_agent: String,
    open_seq: u64,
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
    titles: Arc<crate::titles::Titles>,
}

impl Hub {
    fn new(project: PathBuf, titles: Arc<crate::titles::Titles>) -> Self {
        Self {
            writer: Mutex::new(None),
            state: Mutex::new(State {
                session: None,
                turn_open: false,
                pending: None,
                reply: None,
                reply_thread: String::new(),
                open_agent: String::new(),
                open_seq: 0,
            }),
            titles,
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
        self.launch_turn(job);
    }

    fn claim_turn(&self) -> bool {
        let mut state = lock(&self.state);
        if state.turn_open {
            return false;
        }
        state.turn_open = true;
        true
    }

    fn turn_busy(&self) -> bool {
        lock(&self.state).turn_open
    }

    fn session_id(&self) -> Option<SessionId> {
        lock(&self.state).session.clone()
    }

    fn launch_turn(self: &Arc<Self>, job: TurnJob) {
        let previous = lock(&self.turn).take();
        if let Some(handle) = previous {
            let _ = handle.join();
        }
        let hub = Arc::clone(self);
        let id = job.id;
        let job_run = job.job_run;
        let job_name = job.job_name.clone();
        let jobs = Arc::clone(&job.jobs);
        match std::thread::Builder::new()
            .name("mancer-turn".to_string())
            .spawn(move || {
                run_turn(hub, job);
            }) {
            Ok(handle) => *lock(&self.turn) = Some(handle),
            Err(error) => {
                self.end_turn();
                let message = error.to_string();
                self.finish_reply(Err(message.clone()));
                if let Some(run) = job_run {
                    let _ = jobs.answer(run, &message);
                    if let Some(name) = job_name {
                        self.send_event(ServerNotice::Job { id: name });
                    }
                    self.send_event(ServerNotice::TurnEnded);
                } else {
                    self.send_error(Some(id), CODE_TURN, "the turn failed");
                }
                self.send_event(ServerNotice::Error {
                    message: cap(&message),
                });
            }
        }
    }

    fn end_turn(&self) {
        lock(&self.state).turn_open = false;
    }

    fn next_turn_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    fn arm_reply(&self, sender: Sender<Result<TurnReply, String>>) {
        lock(&self.state).reply = Some(sender);
    }

    fn note_reply_thread(&self, thread: String) {
        lock(&self.state).reply_thread = thread;
    }

    fn begin_open(&self) -> u64 {
        let mut state = lock(&self.state);
        state.open_seq = state.open_seq.wrapping_add(1);
        state.open_seq
    }

    fn finish_open(&self, seq: u64, agent: String) {
        let mut state = lock(&self.state);
        if state.open_seq == seq {
            state.open_agent = agent;
        }
    }

    fn open_agent(&self) -> String {
        lock(&self.state).open_agent.clone()
    }

    fn take_reply_thread(&self) -> String {
        std::mem::take(&mut lock(&self.state).reply_thread)
    }

    fn finish_reply(&self, result: Result<TurnReply, String>) {
        if let Some(sender) = lock(&self.state).reply.take() {
            let _ = sender.send(result);
        }
    }

    fn drop_reply(&self) {
        lock(&self.state).reply.take();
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

fn clip_bytes(text: &str, max: usize) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        if out.len().saturating_add(ch.len_utf8()) > max {
            break;
        }
        out.push(ch);
    }
    out
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

struct McpSessions {
    roster: Arc<Mutex<Roster>>,
    hub: Arc<Hub>,
    lua: Arc<Runtime>,
    memory: Arc<InMemoryStore>,
    porque: Option<Arc<TurnEngine>>,
    jobs: Arc<JobHost>,
    turn_runtime: Handle,
    stop: Arc<AtomicBool>,
}

impl crate::mcp::SessionDesk for McpSessions {
    fn list_threads(&self) -> Result<serde_json::Value, String> {
        merged_threads(&self.roster, &self.turn_runtime, &self.hub.titles)
    }

    fn open_thread(&self, id: Option<String>) -> Result<serde_json::Value, String> {
        agents::wait_boot(&self.roster);
        let (name, brain) = lock(&self.roster).brain_for(None)?;
        let mut value = match brain.as_ref() {
            Brain::Harn(_) => {
                let view = harn_call(brain, self.turn_runtime.clone(), move |session, runtime| {
                    runtime
                        .block_on(session.open_thread(id.as_deref()))
                        .map_err(|error| error.to_string())
                })?;
                Ok(opened_json(view, &name))
            }
            Brain::Acp(agent) => agent
                .open(id.as_deref(), &self.hub.project)
                .map(|opened| acp_opened_json(&opened, &name))
                .map_err(|error| error.to_string()),
        }?;
        crate::titles::apply(&self.hub.titles, &self.turn_runtime, &name, &mut value);
        Ok(value)
    }

    fn prompt(&self, text: &str, fresh: bool) -> Result<serde_json::Value, String> {
        run_mcp_prompt(self, text, fresh)
    }
}

fn harn_call<T, F>(brain: Arc<Brain>, runtime: Handle, call: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&Session, &Handle) -> Result<T, String> + Send + 'static,
{
    let (sender, receiver) = mpsc::channel();
    std::thread::Builder::new()
        .name("mancer-mcp-desk".to_string())
        .spawn(move || {
            let result = match brain.as_ref() {
                Brain::Harn(session) => call(session, &runtime),
                Brain::Acp(_) => Err("this agent has no threads".to_string()),
            };
            let _ = sender.send(result);
        })
        .map_err(|error| error.to_string())?;
    receiver
        .recv()
        .map_err(|_| "the desk call failed".to_string())?
}

fn run_mcp_prompt(
    desk: &McpSessions,
    text: &str,
    fresh: bool,
) -> Result<serde_json::Value, String> {
    if desk.jobs.paused_all() {
        return Err("everything is paused".to_string());
    }
    if text.is_empty() || text.len() > 4_096 || text.contains('\0') {
        return Err("invalid prompt".to_string());
    }
    if !desk.hub.claim_turn() {
        return Err("a turn is already running".to_string());
    }
    let (sender, receiver) = mpsc::channel();
    desk.hub.arm_reply(sender);
    let session = match desk.hub.session_id() {
        Some(session) => session,
        None => match SessionId::new("mcp") {
            Ok(session) => session,
            Err(error) => {
                desk.hub.end_turn();
                desk.hub.drop_reply();
                return Err(error.to_string());
            }
        },
    };
    agents::wait_boot(&desk.roster);
    let (agent_name, brain) = lock(&desk.roster).brain_for(None)?;
    desk.hub.launch_turn(TurnJob {
        id: desk.hub.next_turn_id(),
        session,
        text: text.to_string(),
        lua: Arc::clone(&desk.lua),
        brain,
        agent_name,
        memory: Arc::clone(&desk.memory),
        porque: desk.porque.clone(),
        turn_runtime: desk.turn_runtime.clone(),
        job_run: None,
        job_name: None,
        jobs: Arc::clone(&desk.jobs),
        fresh,
    });
    let deadline = Instant::now() + Duration::from_secs(600);
    loop {
        if desk.stop.load(Ordering::Relaxed) {
            desk.hub.drop_reply();
            return Err("the daemon is stopping".to_string());
        }
        if Instant::now() >= deadline {
            desk.hub.drop_reply();
            return Err("the turn timed out".to_string());
        }
        match receiver.recv_timeout(Duration::from_millis(200)) {
            Ok(Ok(reply)) => {
                return Ok(serde_json::json!({
                    "thread": reply.thread,
                    "text": reply.text,
                }));
            }
            Ok(Err(message)) => return Err(message),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err("the turn stopped".to_string());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use super::{
        DYNAMIC_PROMPT_BYTES, DeskCall, Hub, choose_context, dynamic_context, memory_preamble,
        open_folder, permission_title, shown_preview,
    };
    use harn::runtime::ToolAsk;
    use mancer_lua::{InMemoryStore, MemoryStore};

    #[test]
    fn an_empty_dynamic_prompt_is_not_primed() {
        assert!(dynamic_context("").is_none());
        assert!(dynamic_context("   \n").is_none());
    }

    #[test]
    fn a_dynamic_prompt_is_capped_and_wraps_the_typed_text() {
        let primed = dynamic_context(&"x".repeat(70_000)).expect("a prompt");
        assert!(primed.starts_with(mancer_acp::MEMORY_OPEN));
        assert!(primed.ends_with(mancer_acp::MEMORY_CLOSE));
        let inner = primed
            .trim_start_matches(mancer_acp::MEMORY_OPEN)
            .trim_end_matches(mancer_acp::MEMORY_CLOSE)
            .trim();
        assert!(inner.len() <= DYNAMIC_PROMPT_BYTES);
        let prompt = format!("{primed}\n\nWhats my name?\nline two");
        assert_eq!(
            mancer_acp::strip_memory(&prompt),
            "Whats my name?\nline two"
        );
    }

    #[test]
    fn an_empty_engine_primes_nothing() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("runtime");
        let memory = InMemoryStore::default();
        let chosen = choose_context(
            &None,
            runtime.handle(),
            &memory,
            "window",
            "thread-a",
            "hi",
            false,
        );
        assert!(chosen.is_none());
        assert_eq!(memory.recall("window", "hi"), "");
        let skipped = choose_context(
            &None,
            runtime.handle(),
            &memory,
            "window",
            "thread-a",
            "hi",
            true,
        );
        assert!(skipped.is_none());
    }

    #[test]
    fn a_memory_preamble_round_trips_to_the_typed_text() {
        let block = memory_preamble("Nick");
        let prompt = format!("{block}\n\nWhats my name?\nline two");
        assert_eq!(
            mancer_acp::strip_memory(&prompt),
            "Whats my name?\nline two"
        );
        assert_eq!(shown_preview(&prompt), "Whats my name?\nline two");
        assert_eq!(shown_preview(""), "New thread");
    }

    #[test]
    fn a_new_thread_uses_a_directory_and_rejects_the_root() {
        let project = std::env::temp_dir();
        let opened = open_folder(&project, None, None).expect("project");
        assert!(opened.is_dir());
        let kept = open_folder(&project, Some("t1"), Some("/missing")).expect("existing");
        assert_eq!(kept, project);
        assert!(open_folder(&project, None, Some("/")).is_err());
        assert!(open_folder(&project, None, Some("/no/such/mancer-folder")).is_err());
    }

    #[test]
    fn a_delete_keeps_the_open_agent() {
        let open = DeskCall::Open {
            agent: Some("claude-code".to_string()),
            thread_id: None,
            folder: None,
        };
        let delete = DeskCall::Delete {
            agent: Some("harn".to_string()),
            thread_id: "h1".to_string(),
        };
        assert!(open.sets_open_agent());
        assert!(!delete.sets_open_agent());
    }

    #[test]
    fn an_older_open_does_not_replace_the_agent() {
        let hub = Hub::new(
            PathBuf::from("/tmp"),
            Arc::new(crate::titles::Titles::open(None)),
        );
        let first = hub.begin_open();
        let second = hub.begin_open();
        hub.finish_open(first, "harn".to_string());
        assert!(hub.open_agent().is_empty());
        hub.finish_open(second, "claude-code".to_string());
        assert_eq!(hub.open_agent(), "claude-code");
        hub.finish_open(first, "harn".to_string());
        assert_eq!(hub.open_agent(), "claude-code");
    }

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
