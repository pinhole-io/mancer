use super::*;

impl Hub {
    pub(crate) fn list_approvals(&self) -> ApprovalList {
        let guard = lock(&self.approvals);
        let approvals = guard
            .values()
            .map(|entry| entry.request.clone())
            .collect::<Vec<_>>();
        ApprovalList { approvals }
    }

    pub(crate) fn answer(
        &self,
        conn_id: ConnId,
        id: u64,
        session: &SessionId,
        request_id: &RequestId,
        decision: Decision,
    ) {
        if let Err((code, message)) = self.check_session(conn_id, session) {
            self.send_error(conn_id, Some(id), code, message);
            return;
        }
        let removed = {
            let mut guard = lock(&self.approvals);
            let found_seq = guard
                .iter()
                .find_map(|(&seq, entry)| (&entry.request.id == request_id).then_some(seq));
            found_seq.and_then(|seq| guard.remove(&seq))
        };
        let Some(pending) = removed else {
            self.send_error(
                conn_id,
                Some(id),
                CODE_NO_PERMISSION,
                "no permission is waiting",
            );
            return;
        };
        let effective = if decision == Decision::AllowAlways && pending.forbid_allow_always {
            Decision::Allow
        } else {
            decision
        };
        self.note_signal(crate::porque::approval_signal(&pending.request, effective));
        let _ = pending.tx.send(effective);
        self.send_result(conn_id, id, &serde_json::json!({}));
        self.send_event(ServerNotice::ApprovalResolved {
            request_id: request_id.clone(),
            decision: effective,
        });
    }

    pub(crate) async fn request_approval_async(
        self: &Arc<Self>,
        spec: ApprovalSpec,
        timeout: Option<Duration>,
        unanswered: Decision,
    ) -> Decision {
        if spec_exceeds_frame(&spec) {
            return Decision::Deny;
        }
        let ttl = timeout.unwrap_or(DEFAULT_APPROVAL_TTL);
        let effective_unanswered = if spec.forbids_allow_always() {
            Decision::Deny
        } else {
            unanswered
        };
        let expires_unix = Some(now_unix_secs().saturating_add(ttl.as_secs().max(1)));
        let Some(opened) = self.open_approval(spec, expires_unix) else {
            return Decision::Deny;
        };
        let seq = opened.seq;
        let expiry_hub = Arc::clone(self);
        let expiry_id = opened.request_id.clone();
        tokio::spawn(async move {
            tokio::time::sleep(ttl).await;
            let expired = lock(&expiry_hub.approvals).remove(&seq);
            if let Some(entry) = expired {
                let _ = entry.tx.send(effective_unanswered);
                expiry_hub.send_event(ServerNotice::ApprovalResolved {
                    request_id: expiry_id,
                    decision: effective_unanswered,
                });
                expiry_hub.note_signal(crate::porque::ignored_approval_signal(&entry.request));
                expiry_hub.push_bus(
                    "permission.expired",
                    event_payload(&entry.request.source, &entry.request.title),
                );
            }
        });

        let resolved = opened.rx.await.unwrap_or(effective_unanswered);
        lock(&self.approvals).remove(&seq);
        resolved
    }

    /// Waits until the user answers. The card has no expiry.
    ///
    /// Dropping this future removes the card and resolves it as deny.
    pub(crate) async fn request_approval_unbounded(
        self: &Arc<Self>,
        spec: ApprovalSpec,
    ) -> Decision {
        if spec_exceeds_frame(&spec) {
            return Decision::Deny;
        }
        let Some(opened) = self.open_approval(spec, None) else {
            return Decision::Deny;
        };
        let seq = opened.seq;
        let mut guard = ClearOnDrop {
            hub: Arc::clone(self),
            seq,
            live: true,
        };
        let resolved = opened.rx.await.unwrap_or(Decision::Deny);
        guard.live = false;
        lock(&self.approvals).remove(&seq);
        resolved
    }

    pub(super) fn open_approval(
        self: &Arc<Self>,
        spec: ApprovalSpec,
        expires_unix: Option<u64>,
    ) -> Option<OpenedApproval> {
        let (seq, request_id) = self.next_request_id()?;
        let forbid_allow_always = spec.forbids_allow_always();
        let request = PermissionRequest {
            id: request_id.clone(),
            source: spec.source,
            kind: spec.kind,
            title: spec.title,
            command: spec.command,
            path: spec.path,
            project: spec.project,
            resource: spec.resource,
            input: spec.input,
            expires_unix,
            requires_human: spec.requires_human,
        };
        let (tx, rx) = oneshot::channel();
        lock(&self.approvals).insert(
            seq,
            PendingApproval {
                request: request.clone(),
                tx,
                forbid_allow_always,
            },
        );
        self.send_event(ServerNotice::PermissionRequested {
            request: request.clone(),
        });
        self.push_bus(
            "permission.requested",
            event_payload(&request.source, &request.title),
        );
        Some(OpenedApproval {
            seq,
            request_id,
            rx,
        })
    }
}
