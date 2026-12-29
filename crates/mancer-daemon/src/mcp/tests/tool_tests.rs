use super::*;

#[test]
fn the_catalog_is_four_action_tools() -> TestResult {
    assert_eq!(TOOLS.len(), 4);
    let names: Vec<&str> = TOOLS.iter().map(|tool| tool.name).collect();
    assert_eq!(
        names,
        vec!["services", "automations", "sessions", "reviews"]
    );
    for tool in TOOLS {
        assert!(!tool.actions.is_empty());
        assert!(!tool.name.contains('.'));
        assert!(tool.actions.iter().all(|action| !action.contains('.')));
    }
    let reviews = TOOLS
        .iter()
        .find(|tool| tool.name == "reviews")
        .ok_or_else(|| "missing reviews".to_string())?;
    assert_eq!(reviews.actions, ["list", "open", "diff"]);
    let sessions = TOOLS
        .iter()
        .find(|tool| tool.name == "sessions")
        .ok_or_else(|| "missing sessions".to_string())?;
    let map = schema(sessions);
    assert_eq!(map["properties"]["worktree"]["type"], "boolean");
    let services = TOOLS
        .iter()
        .find(|tool| tool.name == "services")
        .ok_or_else(|| "missing services".to_string())?;
    let map = schema(services);
    let run = map["properties"]["run"]["description"]
        .as_str()
        .ok_or_else(|| "missing run description".to_string())?;
    assert!(run.contains("${port}"));
    assert!(services.description.contains("Do not write $PORT."));
    assert!(
        services
            .description
            .contains("automations/agent/<name>.lua")
    );
    let automations = TOOLS
        .iter()
        .find(|tool| tool.name == "automations")
        .ok_or_else(|| "missing automations".to_string())?;
    let map = schema(automations);
    let agent = map["properties"]["agent"]["description"]
        .as_str()
        .ok_or_else(|| "missing agent description".to_string())?;
    let target = map["properties"]["target"]["description"]
        .as_str()
        .ok_or_else(|| "missing target description".to_string())?;
    assert!(agent.contains("Owner name"));
    assert!(target.contains("mine, chief"));
    Ok(())
}

#[test]
fn two_clients_call_a_tool_at_the_same_time() -> TestResult {
    let rt = build_rt()?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("mancer-mcp-{}-{stamp}", std::process::id()));
    let socket = dir.join("mcp.sock");
    let cancel = CancellationToken::new();
    let gate = Arc::new(Gate {
        entered: AtomicUsize::new(0),
        release: AtomicBool::new(false),
    });
    let lua = mancer_lua::Runtime::open(None, Arc::new(InMemoryStore::default()))
        .map_err(|err| err.to_string())?;
    let jobs = Arc::new(JobHost::open(&lua, None)?);
    let services = rt.block_on(async { ServiceHost::new(Supervisor::attach(), None) });
    let handle = start(
        socket.clone(),
        cancel.clone(),
        rt.handle(),
        McpParts {
            jobs,
            services,
            lua: Arc::new(lua),
            sessions: gate.clone(),
            project: PathBuf::from("/tmp"),
        },
    )
    .map_err(|err| err.to_string())?;
    let left = std::thread::spawn({
        let socket = socket.clone();
        move || call_list(&socket)
    });
    let right = std::thread::spawn({
        let socket = socket.clone();
        move || call_list(&socket)
    });
    let start_at = Instant::now();
    while gate.entered.load(Ordering::SeqCst) < 2 && start_at.elapsed() < Duration::from_secs(3) {
        std::thread::sleep(Duration::from_millis(10));
    }
    let both = gate.entered.load(Ordering::SeqCst) >= 2;
    gate.release.store(true, Ordering::SeqCst);
    let left = left.join().map_err(|_| "left panicked".to_string())??;
    let right = right.join().map_err(|_| "right panicked".to_string())??;
    cancel.cancel();
    let _ = rt.block_on(handle);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(both, "one client blocked the other");
    assert!(tool_ok(&left), "{left}");
    assert!(tool_ok(&right), "{right}");
    Ok(())
}
