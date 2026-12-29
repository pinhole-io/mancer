use super::*;

fn spec(name: &str, argv: &[&str]) -> AgentSpec {
    AgentSpec::new(name, argv.iter().map(|word| (*word).to_string()).collect())
}

#[test]
fn plan_stops_a_removed_agent_and_starts_a_new_one() {
    let current = vec![
        spec("harn", &["harn", "acp"]),
        spec("claude-code", &["claude-agent-acp"]),
    ];
    let desired = vec![
        spec("harn", &["harn", "acp"]),
        spec("codex", &["codex-acp"]),
    ];
    let steps = plan(&current, &desired);
    assert_eq!(
        steps,
        vec![
            AgentStep::Stop {
                name: "claude-code".to_string(),
            },
            AgentStep::Keep {
                name: "harn".to_string(),
            },
            AgentStep::Start {
                name: "codex".to_string(),
                argv: vec!["codex-acp".to_string()],
            },
        ]
    );
}

#[test]
fn plan_restarts_when_the_env_changes_and_the_catalog_keeps_lua_fields() {
    let mut current = spec("harn", &["harn", "acp"]);
    let mut desired = spec("harn", &["harn", "acp"]);
    desired
        .env
        .push(("MANCER_EXTRA".to_string(), "1".to_string()));
    desired.model = Some("stub-model".to_string());
    desired.require_review = true;
    let steps = plan(&[current.clone()], &[desired.clone()]);
    assert!(matches!(steps[0], AgentStep::Restart { .. }));
    current.env = desired.env.clone();
    current.model = desired.model.clone();
    current.require_review = true;
    let steps = plan(&[current], &[desired.clone()]);
    assert!(matches!(steps[0], AgentStep::Keep { .. }));
    let catalog = render_catalog(&[desired]);
    assert!(catalog.contains("stub-model"));
    assert!(catalog.contains("MANCER_EXTRA"));
    assert!(catalog.contains("require_review = true"));
}

#[test]
fn plan_restarts_when_the_arguments_change() {
    let current = vec![spec("harn", &["harn", "acp"])];
    let desired = vec![spec("harn", &["harn", "acp", "--verbose"])];
    let steps = plan(&current, &desired);
    assert_eq!(
        steps,
        vec![AgentStep::Restart {
            name: "harn".to_string(),
            argv: vec![
                "harn".to_string(),
                "acp".to_string(),
                "--verbose".to_string()
            ],
        }]
    );
}

#[test]
fn a_pending_boot_waits_until_it_is_marked() {
    let boot = Boot::pending();
    let ready = boot
        .ready
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    assert!(!*ready);
    drop(ready);
    boot.notify();
    boot.wait();
}

#[test]
fn known_adapters_use_fixed_npm_packages() {
    assert_eq!(
        adapter_pin("claude-agent-acp").map(|pin| pin.package),
        Some("@agentclientprotocol/claude-agent-acp")
    );
    assert_eq!(
        adapter_pin("codex-acp").map(|pin| pin.version),
        Some("2.7.0")
    );
    assert!(adapter_pin("harn").is_none());
    assert!(adapter_pin("agent").is_none());
    assert!(adapter_pin("npm install evil").is_none());
}

#[test]
fn a_missing_program_name_does_not_resolve() {
    assert!(resolve_program("mancer-not-a-program-xyz").is_none());
}

#[test]
fn the_mcp_binary_beside_the_daemon_wins() -> Result<(), String> {
    let dir = std::env::temp_dir().join(format!("mancer-bin-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let exe = dir.join("mancerd");
    let sibling = dir.join("mancer-mcp");
    std::fs::write(&exe, b"").map_err(|error| error.to_string())?;
    std::fs::write(&sibling, b"").map_err(|error| error.to_string())?;
    let found = locate_mancer_mcp(Some(&exe), |_| Some(PathBuf::from("/usr/bin/other")));
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(found, Some(sibling));
    assert!(locate_mancer_mcp(None, |_| None).is_none());
    Ok(())
}

#[test]
fn unix_epoch_formats_as_utc() {
    assert_eq!(format_unix(0), "1970-01-01T00:00:00Z");
    assert_eq!(format_unix(1_700_000_000), "2023-11-14T22:13:20Z");
}

#[test]
fn a_saved_agent_is_ready_before_any_thread_starts() {
    let decide: Decide = Arc::new(|_, _, _, _| Decision::Deny);
    let mut roster = Roster::pending(
        Vec::new(),
        false,
        None,
        PathBuf::from("/tmp"),
        decide,
        Arc::new(|_, _, _, _| QuestionAnswer::Cancel),
        None,
    );
    roster.applying = false;
    roster.entries.push(record(spec("harn", &[])));
    roster
        .entries
        .push(record(spec("cursor", &["mancer-not-a-program-xyz"])));
    let views = roster.views();
    assert_eq!(views[0].state, "running");
    assert!(views[0].error.is_empty());
    assert_eq!(views[1].state, "failed");
    assert!(views[1].error.contains("not installed"));
    assert!(roster.thread_rows().is_empty());
    assert_eq!(roster.pick(Some("harn")).as_deref(), Ok("harn"));
    assert!(roster.pick(Some("cursor")).is_err());
    assert!(matches!(
        roster.thread_by_id("18ec87abab4ea211"),
        Err(error) if error.contains("unknown thread")
    ));
}

#[test]
fn model_credentials_stay_out_of_the_command_line() {
    let argv = command_argv(
        Some("mancerd"),
        Some("/usr/bin/mancerd"),
        &["harn".to_string(), "acp".to_string()],
        None,
        |_| Err(std::env::VarError::NotPresent),
    );
    assert_eq!(
        argv,
        vec![
            "/usr/bin/mancerd".to_string(),
            "--clean-env".to_string(),
            "--".to_string(),
            "harn".to_string(),
            "acp".to_string(),
        ]
    );
    let copied = agent_environment(|key| match key {
        "OPENAI_API_KEY" => Ok("sk-test".to_string()),
        "SUPERGLUE_GATEWAY_KEY" => Ok("gw-test".to_string()),
        "UNRELATED_TOKEN" => Ok("nope".to_string()),
        "HOME" => Ok(String::new()),
        "PATH" => Ok("a\0b".to_string()),
        _ => Err(std::env::VarError::NotPresent),
    });
    assert!(
        copied
            .iter()
            .any(|(key, value)| key == "OPENAI_API_KEY" && value == "sk-test")
    );
    assert!(
        copied
            .iter()
            .any(|(key, value)| key == "SUPERGLUE_GATEWAY_KEY" && value == "gw-test")
    );
    assert!(
        !copied
            .iter()
            .any(|(key, _)| { key == "UNRELATED_TOKEN" || key == "HOME" || key == "PATH" })
    );
}

#[test]
fn a_test_binary_still_clears_the_environment() {
    let argv = command_argv(
        Some("mancer-daemon"),
        Some("/tmp/test"),
        &["stub".to_string()],
        None,
        |_| Err(std::env::VarError::NotPresent),
    );
    assert_eq!(argv[0], "/usr/bin/env");
    assert_eq!(argv[1], "-i");
    assert_eq!(argv.last().map(String::as_str), Some("stub"));
    assert!(!argv.iter().any(|arg| arg.starts_with("OPENAI_API_KEY=")));
}

#[test]
fn a_quote_in_an_argument_stays_inside_the_lua_string() {
    let text = render_catalog(&[spec("harn", &["harn", "a\"b\\c"])]);
    assert!(text.contains(r#""a\"b\\c""#), "{text}");
}

#[test]
fn a_completed_turn_is_kept_for_the_next_resume() {
    let mut lines = Vec::new();
    let mut preview = String::new();
    let mut updated_at = String::new();
    push_completed_turn(
        &mut lines,
        &mut preview,
        &mut updated_at,
        "Hi What can I help you with?",
        "Hi! What can I help you with?",
    );
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0].role, LineRole::User);
    assert_eq!(lines[0].text, "Hi What can I help you with?");
    assert_eq!(lines[1].role, LineRole::Assistant);
    assert_eq!(preview, "Hi What can I help you with?");
    assert!(!updated_at.is_empty());

    let kept_preview = preview.clone();
    push_completed_turn(&mut lines, &mut preview, &mut updated_at, "second", "reply");
    assert_eq!(lines.len(), 4);
    assert_eq!(preview, kept_preview);

    let mut bulky = Vec::new();
    let mut bulky_preview = String::new();
    let mut bulky_updated = String::new();
    let wide = "x".repeat(MAX_STORED_LINE_CHARS);
    for _ in 0..MAX_STORED_LINES {
        push_completed_turn(
            &mut bulky,
            &mut bulky_preview,
            &mut bulky_updated,
            &wide,
            &wide,
        );
    }
    assert!(bulky.len() <= MAX_STORED_LINES);
    assert!(bulky.iter().map(|line| line.text.len()).sum::<usize>() <= MAX_STORED_BYTES);
    assert_eq!(
        bulky.last().map(|line| line.role),
        Some(LineRole::Assistant)
    );
}

#[test]
fn saved_threads_return_after_the_roster_reopens() {
    let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("temp dir: {error:?}"));
    let index = crate::thread_index::ThreadIndex::open(Some(dir.path()));
    index.upsert(StoredThread {
        agent: "harn".to_string(),
        id: "t1".to_string(),
        preview: "hi".to_string(),
        updated_at: "2026-12-02T18:00:00Z".to_string(),
        folder: dir.path().display().to_string(),
        review_id: String::new(),
        lines: vec![TranscriptLine {
            role: LineRole::User,
            text: "hi".to_string(),
        }],
    });
    drop(index);
    let decide: Decide = Arc::new(|_, _, _, _| Decision::Allow);
    let roster = Roster::pending(
        Vec::new(),
        false,
        Some(dir.path().to_path_buf()),
        dir.path().to_path_buf(),
        decide,
        Arc::new(|_, _, _, _| QuestionAnswer::Cancel),
        None,
    );
    let rows = roster.saved_rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].name, "harn");
    assert_eq!(rows[0].id, "t1");
    let full = roster
        .saved_thread("harn", "t1")
        .unwrap_or_else(|| panic!("saved thread"));
    assert_eq!(full.lines[0].text, "hi");
}

#[test]
fn a_saved_conversation_returns_the_newest_lines() {
    let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("temp dir: {error:?}"));
    let index = crate::thread_index::ThreadIndex::open(Some(dir.path()));
    let mut lines = Vec::new();
    for n in 0..30 {
        lines.push(TranscriptLine {
            role: LineRole::User,
            text: format!("user {n} {}", "x".repeat(1_000)),
        });
        lines.push(TranscriptLine {
            role: LineRole::Assistant,
            text: format!("assistant {n}"),
        });
    }
    index.upsert(StoredThread {
        agent: "harn".to_string(),
        id: "t1".to_string(),
        preview: "New thread".to_string(),
        updated_at: "2026-12-07T03:47:59Z".to_string(),
        folder: dir.path().display().to_string(),
        review_id: String::new(),
        lines,
    });
    index.upsert(StoredThread {
        agent: "claude-code".to_string(),
        id: "t1".to_string(),
        preview: "other".to_string(),
        updated_at: "2026-12-07T03:48:00Z".to_string(),
        folder: dir.path().display().to_string(),
        review_id: String::new(),
        lines: vec![TranscriptLine {
            role: LineRole::User,
            text: "other project".to_string(),
        }],
    });
    drop(index);
    let decide: Decide = Arc::new(|_, _, _, _| Decision::Allow);
    let roster = Roster::pending(
        Vec::new(),
        false,
        Some(dir.path().to_path_buf()),
        dir.path().to_path_buf(),
        decide,
        Arc::new(|_, _, _, _| QuestionAnswer::Cancel),
        None,
    );
    assert_eq!(
        roster
            .conversation(None, "missing")
            .map_or_else(|error| error, |_| panic!("missing thread")),
        "unknown thread"
    );
    let ambiguous = roster
        .conversation(None, "t1")
        .map_or_else(|error| error, |_| panic!("two agents share the id"));
    assert!(
        ambiguous.contains("claude-code") && ambiguous.contains("harn"),
        "{ambiguous}"
    );
    let value = roster
        .conversation(Some("harn"), "t1")
        .unwrap_or_else(|error| panic!("harn thread: {error:?}"));
    assert_eq!(value["agent"], "harn");
    assert_eq!(value["thread_id"], "t1");
    assert_eq!(value["title"], "New thread");
    assert!(value["omitted"].as_u64().unwrap_or(0) > 0);
    let shown = value["lines"].as_array().unwrap_or_else(|| panic!("lines"));
    let last = shown.last().unwrap_or_else(|| panic!("newest line"));
    assert_eq!(last["role"], "assistant");
    assert_eq!(last["text"], "assistant 29");
    assert!(
        shown
            .iter()
            .all(|line| !line["text"].as_str().unwrap_or("").starts_with("user 0 "))
    );
    let chars: usize = shown
        .iter()
        .map(|line| line["text"].as_str().unwrap_or("").chars().count())
        .sum();
    assert!(chars <= READ_CHAR_BUDGET);
}
