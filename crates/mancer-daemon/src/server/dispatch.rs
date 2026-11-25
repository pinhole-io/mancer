//! Socket accept loop, one session, and the prompt path.

use std::sync::Arc;

use mancer_lua::Runtime;
use mancer_protocol::{
    CODE_INTERNAL, CODE_TURN, ClientFrame, ServerNotice, SessionId, cap, decode_client_frame,
};

use crate::agents::{self};
use crate::fs::{self, FsOp};
use crate::jobs::{JobDraft, JobHost, JobOp};
use crate::review::{self, ReviewOp};
use crate::services::{self, ServiceHost, ServiceOp};
use crate::terminal::TerminalHost;

use super::desk::*;
use super::hub::*;
use super::socket::*;
use super::turn::*;

pub(super) fn start_queued_job(parts: &Loop<'_>) {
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
    let hub = Arc::clone(parts.hub);
    let roster = Arc::clone(parts.roster);
    let lua = Arc::clone(parts.lua);
    let memory = Arc::clone(parts.memory);
    let porque = parts.porque.clone();
    let jobs = Arc::clone(parts.jobs);
    let turn_runtime = parts.turn_runtime.clone();
    let project = parts.hub.project.clone();
    let prompt = ask.prompt;
    let run = ask.run;
    let worktree = ask.worktree;
    let spawned = std::thread::Builder::new()
        .name("mancer-job-agent".to_string())
        .spawn(move || {
            agents::wait_boot(&roster);
            let folder = if worktree {
                match crate::review::open(&project) {
                    Ok(row) => {
                        hub.send_event(ServerNotice::Review { id: row.id });
                        std::path::PathBuf::from(row.path)
                    }
                    Err(message) => {
                        hub.end_turn();
                        note_answer(&jobs, &hub, run, &message);
                        hub.send_event(ServerNotice::Job { id: name });
                        hub.send_event(ServerNotice::Error {
                            message: cap(&message),
                        });
                        hub.send_event(ServerNotice::TurnEnded);
                        return;
                    }
                }
            } else {
                project.clone()
            };
            let looked = turn_runtime.block_on(agents::start_fresh(&roster, None, &folder));
            let (agent, brain) = match looked {
                Ok(pair) => pair,
                Err(message) => {
                    hub.end_turn();
                    note_answer(&jobs, &hub, run, &message);
                    hub.send_event(ServerNotice::Job { id: name });
                    hub.send_event(ServerNotice::Error {
                        message: cap(&message),
                    });
                    hub.send_event(ServerNotice::TurnEnded);
                    return;
                }
            };
            hub.launch_turn(TurnJob {
                id: 0,
                session,
                text: prompt,
                lua,
                brain,
                agent_name: agent,
                memory,
                porque,
                turn_runtime,
                job_run: Some(run),
                job_name: Some(name),
                jobs,
                fresh: false,
                roster,
                folder,
            });
        });
    if spawned.is_err() {
        parts.hub.end_turn();
        note_answer(parts.jobs, &parts.hub, ask.run, "the job did not start");
        parts.hub.send_event(ServerNotice::Job { id: ask.name });
        parts.hub.send_event(ServerNotice::Error {
            message: "the job did not start".to_string(),
        });
        parts.hub.send_event(ServerNotice::TurnEnded);
    }
}

pub(super) fn dispatch(bytes: &[u8], parts: &Loop<'_>) {
    let Loop {
        hub,
        lua,
        roster,
        memory,
        porque,
        services,
        jobs,
        terminals,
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
            let thread = hub.open_thread();
            agents::wait_boot(roster);
            let (agent, brain) = match lock(roster).thread_brain(requested.as_deref(), &thread) {
                Ok(pair) => pair,
                Err(message) => {
                    hub.send_error(Some(id), CODE_TURN, &message);
                    return;
                }
            };
            lock(roster).touch(&agent, &thread);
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
                roster: Arc::clone(roster),
                folder: hub.project.clone(),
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
        ClientFrame::FsList {
            id,
            session_id,
            path,
        } => {
            fs_call(hub, id, &session_id, FsOp::List(path));
        }
        ClientFrame::FsRead {
            id,
            session_id,
            path,
        } => {
            fs_call(hub, id, &session_id, FsOp::Read(path));
        }
        ClientFrame::FsWrite {
            id,
            session_id,
            path,
            text,
            expected_version,
        } => fs_call(
            hub,
            id,
            &session_id,
            FsOp::Write {
                path,
                text,
                expected_version,
            },
        ),
        ClientFrame::TerminalOpen {
            id,
            session_id,
            cols,
            rows,
        } => terminal_call(
            hub,
            id,
            &session_id,
            terminals,
            TerminalCall::Open { cols, rows },
        ),
        ClientFrame::TerminalWrite {
            id,
            session_id,
            terminal_id,
            data,
        } => terminal_call(
            hub,
            id,
            &session_id,
            terminals,
            TerminalCall::Write { terminal_id, data },
        ),
        ClientFrame::TerminalResize {
            id,
            session_id,
            terminal_id,
            cols,
            rows,
        } => terminal_call(
            hub,
            id,
            &session_id,
            terminals,
            TerminalCall::Resize {
                terminal_id,
                cols,
                rows,
            },
        ),
        ClientFrame::TerminalClose {
            id,
            session_id,
            terminal_id,
        } => terminal_call(
            hub,
            id,
            &session_id,
            terminals,
            TerminalCall::Close { terminal_id },
        ),
        ClientFrame::Reject { id, code, message } => hub.send_error(id, code, &message),
    }
}

enum TerminalCall {
    Open {
        cols: u16,
        rows: u16,
    },
    Write {
        terminal_id: String,
        data: Vec<u8>,
    },
    Resize {
        terminal_id: String,
        cols: u16,
        rows: u16,
    },
    Close {
        terminal_id: String,
    },
}

fn fs_call(hub: &Arc<Hub>, id: u64, session: &SessionId, op: FsOp) {
    if let Err((code, message)) = hub.ready(session, false) {
        hub.send_error(Some(id), code, message);
        return;
    }
    let root = hub.workspace_root();
    let worker = Arc::clone(hub);
    let spawned = std::thread::Builder::new()
        .name("mancer-fs".to_string())
        .spawn(move || match fs::run(&root, op) {
            Ok(value) => worker.send_result(id, &value),
            Err(message) => worker.send_error(Some(id), CODE_INTERNAL, &message),
        });
    if spawned.is_err() {
        hub.send_error(Some(id), CODE_TURN, "the file call failed");
    }
}

fn terminal_call(
    hub: &Arc<Hub>,
    id: u64,
    session: &SessionId,
    terminals: &Arc<TerminalHost>,
    call: TerminalCall,
) {
    if let Err((code, message)) = hub.ready(session, false) {
        hub.send_error(Some(id), code, message);
        return;
    }
    let root = hub.workspace_root();
    let result = match call {
        TerminalCall::Open { cols, rows } => terminals.open(&root, cols, rows),
        TerminalCall::Write { terminal_id, data } => terminals.write(&terminal_id, &data),
        TerminalCall::Resize {
            terminal_id,
            cols,
            rows,
        } => terminals.resize(&terminal_id, cols, rows),
        TerminalCall::Close { terminal_id } => terminals.close(&terminal_id),
    };
    match result {
        Ok(value) => hub.send_result(id, &value),
        Err(message) => hub.send_error(Some(id), CODE_INTERNAL, &message),
    }
}

pub(super) fn job_call(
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

pub(super) fn review_call(hub: &Arc<Hub>, id: u64, session: &SessionId, op: ReviewOp) {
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

pub(super) fn service_call(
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
