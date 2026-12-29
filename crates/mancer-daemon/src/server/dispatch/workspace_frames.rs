use super::*;

pub(super) fn dispatch_review_frame(conn_id: ConnId, frame: ClientFrame, parts: &SharedParts) {
    let hub = &parts.hub;
    match frame {
        ClientFrame::ReviewList {
            id,
            session_id,
            folder,
        } => review_call(hub, conn_id, id, &session_id, folder, ReviewOp::List),
        ClientFrame::ReviewDiff {
            id,
            session_id,
            folder,
            review_id,
        } => {
            if reviews_off(parts) {
                hub.send_error(conn_id, Some(id), CODE_INTERNAL, "reviews are off");
            } else {
                review_call(
                    hub,
                    conn_id,
                    id,
                    &session_id,
                    folder,
                    ReviewOp::Diff(review_id),
                );
            }
        }
        ClientFrame::ReviewAccept {
            id,
            session_id,
            folder,
            review_id,
        } => {
            if reviews_off(parts) {
                hub.send_error(conn_id, Some(id), CODE_INTERNAL, "reviews are off");
            } else {
                review_call(
                    hub,
                    conn_id,
                    id,
                    &session_id,
                    folder,
                    ReviewOp::Accept(review_id),
                );
            }
        }
        ClientFrame::ReviewToss {
            id,
            session_id,
            folder,
            review_id,
        } => {
            if reviews_off(parts) {
                hub.send_error(conn_id, Some(id), CODE_INTERNAL, "reviews are off");
            } else {
                toss_review(
                    hub,
                    conn_id,
                    id,
                    &session_id,
                    &parts.roster,
                    folder,
                    review_id,
                );
            }
        }
        // `dispatch` routes only the frames above to this helper.
        _ => {}
    }
}

pub(super) fn dispatch_git_frame(conn_id: ConnId, frame: ClientFrame, parts: &SharedParts) {
    let hub = &parts.hub;
    match frame {
        ClientFrame::GitRepos {
            id,
            session_id,
            folder,
        } => git_call(hub, conn_id, id, &session_id, folder, GitOp::Repos),
        ClientFrame::GitStatus {
            id,
            session_id,
            folder,
            repo,
        } => git_call(
            hub,
            conn_id,
            id,
            &session_id,
            folder,
            GitOp::Status { repo },
        ),
        ClientFrame::GitStage {
            id,
            session_id,
            folder,
            repo,
            paths,
        } => git_call(
            hub,
            conn_id,
            id,
            &session_id,
            folder,
            GitOp::Stage { repo, paths },
        ),
        ClientFrame::GitUnstage {
            id,
            session_id,
            folder,
            repo,
            paths,
        } => git_call(
            hub,
            conn_id,
            id,
            &session_id,
            folder,
            GitOp::Unstage { repo, paths },
        ),
        ClientFrame::GitDiscard {
            id,
            session_id,
            folder,
            repo,
            paths,
        } => git_call(
            hub,
            conn_id,
            id,
            &session_id,
            folder,
            GitOp::Discard { repo, paths },
        ),
        ClientFrame::GitDiff {
            id,
            session_id,
            folder,
            repo,
            path,
            staged,
            sha,
        } => git_call(
            hub,
            conn_id,
            id,
            &session_id,
            folder,
            GitOp::Diff {
                repo,
                path,
                staged,
                sha,
            },
        ),
        ClientFrame::GitCommit {
            id,
            session_id,
            folder,
            repo,
            message,
            amend,
            stage_all,
        } => git_call(
            hub,
            conn_id,
            id,
            &session_id,
            folder,
            GitOp::Commit {
                repo,
                message,
                amend,
                stage_all,
            },
        ),
        ClientFrame::GitSync {
            id,
            session_id,
            folder,
            repo,
        } => git_call(hub, conn_id, id, &session_id, folder, GitOp::Sync { repo }),
        ClientFrame::GitFetch {
            id,
            session_id,
            folder,
            repo,
        } => git_call(hub, conn_id, id, &session_id, folder, GitOp::Fetch { repo }),
        ClientFrame::GitPull {
            id,
            session_id,
            folder,
            repo,
        } => git_call(hub, conn_id, id, &session_id, folder, GitOp::Pull { repo }),
        ClientFrame::GitPush {
            id,
            session_id,
            folder,
            repo,
        } => git_call(hub, conn_id, id, &session_id, folder, GitOp::Push { repo }),
        ClientFrame::GitBranches {
            id,
            session_id,
            folder,
            repo,
        } => git_call(
            hub,
            conn_id,
            id,
            &session_id,
            folder,
            GitOp::Branches { repo },
        ),
        ClientFrame::GitCheckout {
            id,
            session_id,
            folder,
            repo,
            name,
            create,
        } => git_call(
            hub,
            conn_id,
            id,
            &session_id,
            folder,
            GitOp::Checkout { repo, name, create },
        ),
        ClientFrame::GitGraph {
            id,
            session_id,
            folder,
            repo,
            filter,
        } => git_call(
            hub,
            conn_id,
            id,
            &session_id,
            folder,
            GitOp::Graph { repo, filter },
        ),
        ClientFrame::GitGenerateCommitMessage {
            id,
            session_id,
            folder,
            repo,
        } => git_generate_call(hub, conn_id, id, &session_id, folder, repo),
        // `dispatch` routes only the frames above to this helper.
        _ => {}
    }
}

pub(super) fn dispatch_workspace_frame(conn_id: ConnId, frame: ClientFrame, parts: &SharedParts) {
    let hub = &parts.hub;
    match frame {
        ClientFrame::FsList {
            id,
            session_id,
            folder,
            path,
        } => fs_call(hub, conn_id, id, &session_id, folder, FsOp::List(path)),
        ClientFrame::FsRead {
            id,
            session_id,
            folder,
            path,
        } => fs_call(hub, conn_id, id, &session_id, folder, FsOp::Read(path)),
        ClientFrame::FsWrite {
            id,
            session_id,
            folder,
            path,
            text,
            expected_version,
        } => fs_call(
            hub,
            conn_id,
            id,
            &session_id,
            folder,
            FsOp::Write {
                path,
                text,
                expected_version,
            },
        ),
        ClientFrame::TerminalOpen {
            id,
            session_id,
            folder,
            cols,
            rows,
        } => terminal_call(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.terminals,
            TerminalCall::Open { folder, cols, rows },
        ),
        ClientFrame::TerminalWrite {
            id,
            session_id,
            terminal_id,
            data,
        } => terminal_call(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.terminals,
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
            conn_id,
            id,
            &session_id,
            &parts.terminals,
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
            conn_id,
            id,
            &session_id,
            &parts.terminals,
            TerminalCall::Close { terminal_id },
        ),
        // `dispatch` routes only the frames above to this helper.
        _ => {}
    }
}
