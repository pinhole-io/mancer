use super::*;

pub(super) fn dispatch_desk_frame(conn_id: ConnId, frame: ClientFrame, parts: &SharedParts) {
    let hub = &parts.hub;
    match frame {
        ClientFrame::Threads { id, session_id } => desk(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.roster,
            &parts.bots,
            &parts.chief,
            DeskCall::Threads,
        ),
        ClientFrame::Open {
            id,
            session_id,
            target,
            folder,
            workspace,
        } => desk(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.roster,
            &parts.bots,
            &parts.chief,
            DeskCall::Open {
                target,
                folder,
                workspace,
            },
        ),
        ClientFrame::Models {
            id,
            session_id,
            target,
        } => desk(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.roster,
            &parts.bots,
            &parts.chief,
            DeskCall::Models { target },
        ),
        ClientFrame::Model {
            id,
            session_id,
            target,
            model,
        } => desk(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.roster,
            &parts.bots,
            &parts.chief,
            DeskCall::Model { target, model },
        ),
        ClientFrame::Thinking {
            id,
            session_id,
            target,
            level,
        } => desk(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.roster,
            &parts.bots,
            &parts.chief,
            DeskCall::Thinking { target, level },
        ),
        ClientFrame::Paths {
            id,
            session_id,
            folder,
            query,
        } => desk(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.roster,
            &parts.bots,
            &parts.chief,
            DeskCall::Paths { folder, query },
        ),
        ClientFrame::Delete {
            id,
            session_id,
            target,
        } => desk(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.roster,
            &parts.bots,
            &parts.chief,
            DeskCall::Delete { target },
        ),
        ClientFrame::Clear {
            id,
            session_id,
            target,
        } => desk(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.roster,
            &parts.bots,
            &parts.chief,
            DeskCall::Clear { target },
        ),
        // `dispatch` routes only the frames above to this helper.
        _ => {}
    }
}

pub(super) fn dispatch_thread_frame(conn_id: ConnId, frame: ClientFrame, parts: &SharedParts) {
    let hub = &parts.hub;
    match frame {
        ClientFrame::ThreadLog {
            id,
            session_id,
            target,
            after,
            limit,
        } => thread_call(
            ThreadCall {
                hub,
                conn_id,
                id,
                session: &session_id,
                roster: &parts.roster,
                busy: false,
            },
            crate::thread_ops::ThreadOp::Log {
                agent: agent_name(&target),
                id: target.thread_id().to_string(),
                after,
                limit: limit as usize,
            },
            target,
        ),
        ClientFrame::ThreadRewind {
            id,
            session_id,
            target,
            seq,
        } => {
            let busy = hub.is_source_busy(&target);
            thread_call(
                ThreadCall {
                    hub,
                    conn_id,
                    id,
                    session: &session_id,
                    roster: &parts.roster,
                    busy,
                },
                crate::thread_ops::ThreadOp::Rewind {
                    agent: agent_name(&target),
                    id: target.thread_id().to_string(),
                    seq,
                },
                target,
            );
        }
        ClientFrame::ThreadComment {
            id,
            session_id,
            target,
            parent,
            text,
        } => thread_call(
            ThreadCall {
                hub,
                conn_id,
                id,
                session: &session_id,
                roster: &parts.roster,
                busy: false,
            },
            crate::thread_ops::ThreadOp::Comment {
                agent: agent_name(&target),
                id: target.thread_id().to_string(),
                parent,
                text,
            },
            target,
        ),
        ClientFrame::ThreadMount {
            id,
            session_id,
            target,
        } => thread_call(
            ThreadCall {
                hub,
                conn_id,
                id,
                session: &session_id,
                roster: &parts.roster,
                busy: false,
            },
            crate::thread_ops::ThreadOp::Mount {
                agent: agent_name(&target),
                id: target.thread_id().to_string(),
            },
            target,
        ),
        // `dispatch` routes only the frames above to this helper.
        _ => {}
    }
}
