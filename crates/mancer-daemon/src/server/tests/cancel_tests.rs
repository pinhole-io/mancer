use super::*;

#[test]
fn missing_porque_does_not_stall_deny_expiry_or_cancel() -> TestResult {
    let rt = build_rt()?;
    let hub = Arc::new(Hub::new(
        PathBuf::from("/tmp"),
        Arc::new(crate::titles::Titles::open(None)),
    ));
    let (tx, mut rx) = mpsc::channel(16);
    let conn_id = hub.attach_conn(tx, CancellationToken::new());
    hub.start_session(conn_id, 1);
    let started = rt
        .block_on(rx.recv())
        .ok_or_else(|| "missing session".to_string())?;
    let started_json: serde_json::Value =
        serde_json::from_slice(&started).map_err(|error| error.to_string())?;
    let sid = SessionId::new(
        started_json["result"]["session_id"]
            .as_str()
            .unwrap_or("")
            .to_string(),
    )
    .map_err(|error| error.to_string())?;

    hub.note_signal(Some(crate::porque::cancelled_turn_signal(
        &TurnSource::Chief {
            thread_id: "desk".into(),
        },
    )));

    let ask_hub = Arc::clone(&hub);
    let pending = rt.spawn(async move {
        ask_hub
            .request_approval_async(
                ApprovalSpec {
                    source: RequestSource::Chief {
                        thread_id: "desk".into(),
                    },
                    kind: ToolKind::Execute,
                    title: "shell".into(),
                    command: Some("rm -rf /secret-token".into()),
                    path: None,
                    project: Some("project://desk".into()),
                    resource: None,
                    input: "SECRET_INPUT".into(),
                    requires_human: false,
                },
                Some(Duration::from_secs(5)),
                Decision::Deny,
            )
            .await
    });
    let frame = rt
        .block_on(rx.recv())
        .ok_or_else(|| "missing permission".to_string())?;
    assert!(String::from_utf8_lossy(&frame).contains("permission_requested"));
    let req_id = hub.list_approvals().approvals[0].id.clone();
    hub.answer(conn_id, 2, &sid, &req_id, Decision::Deny);
    let denied = rt.block_on(pending).map_err(|error| error.to_string())?;
    assert_eq!(denied, Decision::Deny);

    let expire_hub = Arc::clone(&hub);
    let expired = rt
        .block_on(async move {
            tokio::time::timeout(
                Duration::from_secs(2),
                expire_hub.request_approval_async(
                    ApprovalSpec {
                        source: RequestSource::Agent {
                            agent: "claude".into(),
                            thread_id: "one".into(),
                        },
                        kind: ToolKind::Read,
                        title: "read".into(),
                        command: None,
                        path: None,
                        project: None,
                        resource: Some("file://notes".into()),
                        input: String::new(),
                        requires_human: false,
                    },
                    Some(Duration::from_millis(30)),
                    Decision::Deny,
                ),
            )
            .await
        })
        .map_err(|_| "expired approval stalled".to_string())?;
    assert_eq!(expired, Decision::Deny);
    Ok(())
}
