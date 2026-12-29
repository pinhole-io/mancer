use super::*;

#[test]
fn allow_all_allows_an_mcp_ask() -> TestResult {
    let rt = build_rt()?;
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let lua = Arc::new(
        Runtime::open(None, Arc::new(InMemoryStore::default())).map_err(|err| err.to_string())?,
    );
    let jobs = Arc::new(JobHost::open(&lua, None)?);
    let hub = Arc::new(Hub::new(
        tmp.path().to_path_buf(),
        Arc::new(crate::titles::Titles::open(None)),
    ));
    hub.set_ask_mode(AskMode::AllowAll);
    let desk = McpSessions {
        roster: Arc::new(Mutex::new(Roster::pending(
            Vec::new(),
            false,
            None,
            tmp.path().to_path_buf(),
            Arc::new(|_, _, _, _| Decision::Deny),
            Arc::new(|_, _, _, _| mancer_protocol::QuestionAnswer::Cancel),
            None,
        ))),
        hub: Arc::clone(&hub),
        lua,
        memory: Arc::new(InMemoryStore::default()),
        porque: None,
        jobs,
        turn_runtime: rt.handle().clone(),
        cancel: CancellationToken::new(),
    };
    let decision = rt
        .block_on(async {
            tokio::time::timeout(
                Duration::from_secs(1),
                desk.ask_permission(PermissionAsk {
                    title: "services.start: cargo test".to_string(),
                    kind: ToolKind::Execute,
                    command: Some("services.start: cargo test".to_string()),
                    paths: Vec::new(),
                    input: String::new(),
                    allow_once_id: "allow".to_string(),
                    allow_always_id: "allow_always".to_string(),
                    deny_id: "deny".to_string(),
                }),
            )
            .await
        })
        .map_err(|_| "allow all still asked for an MCP tool".to_string())?;
    assert_eq!(decision, Decision::Allow);
    assert!(hub.list_approvals().approvals.is_empty());
    Ok(())
}
