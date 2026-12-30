use super::*;

pub(super) fn dispatch_service_frame(conn_id: ConnId, frame: ClientFrame, parts: &SharedParts) {
    let hub = &parts.hub;
    match frame {
        ClientFrame::ServiceList { id, session_id } => service_call(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.services,
            &parts.lua,
            ServiceOp::List,
        ),
        ClientFrame::ServiceLogs {
            id,
            session_id,
            service_id,
        } => service_call(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.services,
            &parts.lua,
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
            conn_id,
            id,
            &session_id,
            &parts.services,
            &parts.lua,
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
            conn_id,
            id,
            &session_id,
            &parts.services,
            &parts.lua,
            ServiceOp::Stop(service_id),
        ),
        ClientFrame::ServiceRestart {
            id,
            session_id,
            service_id,
        } => service_call(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.services,
            &parts.lua,
            ServiceOp::Restart(service_id),
        ),
        ClientFrame::ServicePersist {
            id,
            session_id,
            service_id,
        } => service_call(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.services,
            &parts.lua,
            ServiceOp::Persist(service_id),
        ),
        ClientFrame::ServiceSet {
            id,
            session_id,
            service_id,
            restart,
        } => service_call(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.services,
            &parts.lua,
            ServiceOp::Set {
                id: service_id,
                restart,
            },
        ),
        // `dispatch` routes only the frames above to this helper.
        _ => {}
    }
}

pub(super) fn dispatch_job_frame(conn_id: ConnId, frame: ClientFrame, parts: &SharedParts) {
    let hub = &parts.hub;
    match frame {
        ClientFrame::JobList { id, session_id } => job_call(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.jobs,
            &parts.lua,
            JobOp::List,
        ),
        ClientFrame::JobRun {
            id,
            session_id,
            job_id,
        } => job_call(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.jobs,
            &parts.lua,
            JobOp::Run(job_id),
        ),
        ClientFrame::JobPause {
            id,
            session_id,
            job_id,
        } => job_call(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.jobs,
            &parts.lua,
            JobOp::Pause(job_id),
        ),
        ClientFrame::JobResume {
            id,
            session_id,
            job_id,
        } => job_call(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.jobs,
            &parts.lua,
            JobOp::Resume(job_id),
        ),
        ClientFrame::JobSave {
            id,
            session_id,
            draft,
        } => job_call(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.jobs,
            &parts.lua,
            JobOp::Save(JobDraft {
                name: draft.name,
                when: draft.when,
                catch_up: draft.catch_up,
                overlap: draft.overlap,
                rate: draft.rate,
                prompt: draft.prompt,
                project: draft.project,
                agent: draft.agent,
                worktree: draft.worktree,
                previous: draft.previous,
            }),
        ),
        ClientFrame::JobRemove {
            id,
            session_id,
            job_id,
        } => job_call(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.jobs,
            &parts.lua,
            JobOp::Remove(job_id),
        ),
        // `dispatch` routes only the frames above to this helper.
        _ => {}
    }
}

pub(super) fn dispatch_bot_frame(conn_id: ConnId, frame: ClientFrame, parts: &SharedParts) {
    let hub = &parts.hub;
    match frame {
        ClientFrame::BotList { id, session_id } => {
            bot_call(hub, conn_id, id, &session_id, &parts.bots, BotOp::List);
        }
        ClientFrame::BotSave {
            id,
            session_id,
            bot,
        } => bot_call(hub, conn_id, id, &session_id, &parts.bots, BotOp::Save(bot)),
        ClientFrame::BotDelete {
            id,
            session_id,
            bot_id,
        } => bot_call(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.bots,
            BotOp::Delete(bot_id),
        ),
        ClientFrame::BotWake {
            id,
            session_id,
            bot_id,
            prompt,
        } => bot_call(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.bots,
            BotOp::Wake { bot_id, prompt },
        ),
        ClientFrame::BotPause {
            id,
            session_id,
            bot_id,
        } => bot_call(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.bots,
            BotOp::Pause(bot_id),
        ),
        ClientFrame::BotLiveView {
            id,
            session_id,
            bot_id,
            interactive,
        } => bot_call(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.bots,
            BotOp::LiveView {
                bot_id,
                interactive,
            },
        ),
        ClientFrame::BotReleaseTakeover {
            id,
            session_id,
            bot_id,
        } => bot_call(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.bots,
            BotOp::ReleaseTakeover(bot_id),
        ),
        // `dispatch` routes only the frames above to this helper.
        _ => {}
    }
}
