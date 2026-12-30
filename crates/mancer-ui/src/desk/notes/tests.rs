use super::*;
use crate::session::{Command, Link};
use mancer_protocol::{BotConfig, BotVmMode};

fn user_record(text: &str) -> LogRecord {
    LogRecord {
        seq: 1,
        actor: "user".into(),
        kind: LogKind::User,
        text: text.into(),
        tool_id: String::new(),
        paths: Vec::new(),
        commit: String::new(),
        parent: 0,
        changes: Vec::new(),
    }
}

#[test]
fn a_reopened_tool_record_keeps_the_diff() {
    let record = LogRecord {
        seq: 4,
        actor: "cursor".into(),
        kind: LogKind::Tool,
        text: "Edit src/main.rs\n{\"path\":\"src/main.rs\"}".into(),
        tool_id: "call-9".into(),
        paths: Vec::new(),
        commit: String::new(),
        parent: 0,
        changes: vec![mancer_protocol::FileChange {
            path: "src/main.rs".into(),
            diff: "-old\n+new\n".into(),
        }],
    };
    let entries = history_entries(Vec::new(), &[record]);
    let Entry::Tool(card) = entries.first().unwrap_or_else(|| panic!("card")) else {
        panic!("the record was not a tool card");
    };
    assert_eq!(card.id, "call-9");
    assert_eq!(card.title, "Edit src/main.rs");
    assert_eq!(card.changes.len(), 1);
    assert!(card.changes[0].diff.contains("+new"));
}

#[test]
fn a_reopened_ask_user_card_keeps_the_options_and_the_answer() {
    let call = LogRecord {
        seq: 6,
        actor: "harn".into(),
        kind: LogKind::Tool,
        text: "ask_user\n{\n  \"kind\": \"select\",\n  \"options\": [\n    {\"value\": \"red\", \"label\": \"Red\"},\n    {\"value\": \"green\", \"label\": \"Green\"},\n    {\"value\": \"blue\", \"label\": \"Blue\"}\n  ],\n  \"prompt\": \"Pick a color\"\n}".into(),
        tool_id: "call-3".into(),
        paths: Vec::new(),
        commit: String::new(),
        parent: 0,
        changes: Vec::new(),
    };
    let result = LogRecord {
        seq: 7,
        text: "ask_user\n{\"ok\":true,\"kind\":\"select\",\"value\":\"green\"}".into(),
        ..call.clone()
    };
    let entries = history_entries(Vec::new(), &[call, result]);
    assert_eq!(entries.len(), 1);
    let Entry::Tool(card) = entries.first().unwrap_or_else(|| panic!("card")) else {
        panic!("the question was split");
    };
    assert_eq!(card.title, "ask_user");
    assert!(card.input.contains("\"label\": \"Green\""));
    assert!(card.output.contains("\"value\":\"green\""));
    let Some(view) = super::super::transcript::ask_user_view(card) else {
        panic!("the reopened card had no question view");
    };
    assert_eq!(view.prompt, "Pick a color");
    assert_eq!(view.answer.as_deref(), Some("Green"));
    assert_eq!(view.choices.len(), 3);
}

#[test]
fn a_tool_call_and_its_result_reopen_as_one_card() {
    let call = LogRecord {
        seq: 2,
        actor: "harn".into(),
        kind: LogKind::Tool,
        text: "Create test.txt: Write test.txt".into(),
        tool_id: "agent-abc-call-1".into(),
        paths: Vec::new(),
        commit: String::new(),
        parent: 0,
        changes: Vec::new(),
    };
    let result = LogRecord {
        seq: 3,
        text: "Create test.txt: Write test.txt\n{\"ok\":true}".into(),
        changes: vec![mancer_protocol::FileChange {
            path: "test.txt".into(),
            diff: "@@ -0,0 +1,1 @@\n+hello\n".into(),
        }],
        ..call.clone()
    };
    let entries = history_entries(Vec::new(), &[call, result]);
    assert_eq!(entries.len(), 1);
    let Entry::Tool(card) = entries.first().unwrap_or_else(|| panic!("card")) else {
        panic!("the write was split");
    };
    assert_eq!(card.id, "agent-abc-call-1");
    assert_eq!(card.changes.len(), 1);
    assert!(card.changes[0].diff.contains("+hello"));
}

#[test]
fn reopened_history_splits_post_spawn_reply_and_joins_streamed_chunks() {
    let record = |seq: u64, kind: LogKind, tool_id: &str, text: &str| LogRecord {
        seq,
        actor: "harn".into(),
        kind,
        text: text.into(),
        tool_id: tool_id.into(),
        paths: Vec::new(),
        commit: String::new(),
        parent: 0,
        changes: Vec::new(),
    };
    let records = vec![
        record(1, LogKind::Assistant, "", "Spawning the wave."),
        record(
            2,
            LogKind::Tool,
            "call-11",
            "Started swarm-fixtures, swarm-readme\n{\"action\":\"spawn\"}",
        ),
        record(3, LogKind::Tool, "agent-88", "swarm-fixtures"),
        record(4, LogKind::Tool, "agent-29", "swarm-readme"),
        record(5, LogKind::Assistant, "", "Wave two is launched"),
        record(
            6,
            LogKind::Tool,
            "agent-29-call-12",
            "swarm-readme: Read README.md\n{\"path\":\"README.md\"}",
        ),
        record(7, LogKind::Assistant, "", " — three chunks."),
        record(8, LogKind::Tool, "agent-29", "swarm-readme\nDone"),
        record(9, LogKind::Tool, "agent-88", "swarm-fixtures\nDone"),
        record(10, LogKind::Assistant, "", "Wave two returned."),
    ];
    let entries = history_entries(Vec::new(), &records);
    let replies: Vec<&str> = entries
        .iter()
        .filter_map(|entry| match entry {
            Entry::Reply(text) => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        replies,
        vec![
            "Spawning the wave.",
            "Wave two is launched — three chunks.",
            "Wave two returned.",
        ]
    );
}

#[test]
fn a_reopened_user_record_hides_the_memory_block() {
    let stored = format!(
        "{}\n## Porque reference\n\nNick\n{}\n\nhi",
        mancer_protocol::MEMORY_OPEN,
        mancer_protocol::MEMORY_CLOSE,
    );
    let records = vec![user_record(&stored)];
    let entries = history_entries(Vec::new(), &records);
    assert!(matches!(entries.as_slice(), [Entry::User(text)] if text == "hi"));
}

#[test]
fn a_reopened_user_line_hides_the_memory_block() {
    let stored = format!(
        "{}\nnote\n{}\n\nhi",
        mancer_protocol::MEMORY_OPEN,
        mancer_protocol::MEMORY_CLOSE,
    );
    let lines = vec![TranscriptLine {
        role: LineRole::User,
        text: stored,
    }];
    let entries = history_entries(lines, &[]);
    assert!(matches!(entries.as_slice(), [Entry::User(text)] if text == "hi"));
}

#[test]
fn a_delegated_prompt_is_shown_once() {
    let mut lines = vec![Entry::User("hi harn".to_string())];
    push_delegated_prompt(&mut lines, "hi harn");
    assert_eq!(lines.len(), 1);
    push_delegated_prompt(&mut lines, "  tell me one fact  ");
    assert!(matches!(lines.last(), Some(Entry::User(text)) if text == "tell me one fact"));
    lines.push(Entry::Reply("Octopuses have three hearts.".to_string()));
    push_delegated_prompt(&mut lines, "tell me one fact");
    assert_eq!(lines.len(), 4);
    push_delegated_prompt(&mut lines, "   ");
    assert_eq!(lines.len(), 4);
}

#[test]
fn a_service_notice_reloads_the_list_for_an_existing_row() {
    let (link, rx) = Link::pair();
    let mut pane = ServicePane {
        services: vec![ServiceStatus {
            id: "local/api".into(),
            name: "api".into(),
            state: "running".into(),
            port: 41000,
            on_crash: "report".into(),
            restart: mancer_protocol::ServiceRestart::OnFailure,
        }],
        service_id: Some("local/api".into()),
        service_logs: "old".into(),
    };
    apply_service(
        &mut pane,
        &link,
        "local/api".into(),
        "api".into(),
        "starting".into(),
        "report".into(),
    );
    let commands: Vec<Command> = rx.try_iter().collect();
    assert!(commands.iter().any(|cmd| matches!(cmd, Command::Services)));
    assert!(
        commands
            .iter()
            .any(|cmd| matches!(cmd, Command::ServiceLogs(id) if id == "local/api"))
    );
    assert_eq!(pane.services[0].state, "starting");
    replace_services(&mut pane, Vec::new());
    assert!(pane.service_id.is_none());
}

#[test]
fn a_review_notice_reloads_the_list_with_explicit_folder() {
    let (link, rx) = Link::pair();
    refresh_reviews(&link, "/tmp/work".to_string());
    let commands: Vec<Command> = rx.try_iter().collect();
    assert!(
        commands
            .iter()
            .any(|cmd| matches!(cmd, Command::Reviews { folder } if folder == "/tmp/work"))
    );
}

#[test]
fn a_memory_marker_does_not_replace_a_title() {
    let target = TurnSource::Agent {
        agent: "harn".into(),
        thread_id: "t".into(),
    };
    let current = vec![ThreadRow {
        target: target.clone(),
        title: "Nick says hello".into(),
        updated_at: String::new(),
        folder: None,
        busy: false,
    }];
    let incoming = vec![ThreadRow {
        target,
        title: "<!-- mancer-memory --> ## Mode".into(),
        updated_at: "now".into(),
        folder: None,
        busy: false,
    }];
    let rows = keep_titles(&current, incoming);
    assert_eq!(rows[0].title, "Nick says hello");
    assert_eq!(rows[0].updated_at, "now");
    assert!(is_marker("<!-- mancer-memory"));
    assert!(real_title("Nick says hello"));
    assert!(!real_title("New thread"));
}

#[test]
fn keep_titles_keeps_a_saved_chief_thread() {
    let incoming = vec![ThreadRow {
        target: TurnSource::Chief {
            thread_id: "main".into(),
        },
        title: "Chief".into(),
        updated_at: "2026-12-02T18:38:33Z".into(),
        folder: Some("/work".into()),
        busy: false,
    }];
    let rows = keep_titles(&[], incoming);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].title, "Chief");
    assert!(matches!(rows[0].target, TurnSource::Chief { .. }));
}

#[test]
fn takeover_and_bot_changed_notices_stay_in_sync() -> Result<(), String> {
    let bot_id = BotId::new("qa-1").map_err(|err| err.to_string())?;
    let mut bots = vec![BotSummary {
        config: BotConfig {
            id: bot_id.clone(),
            name: "QA".into(),
            role_prompt: String::new(),
            vm_mode: BotVmMode::Browser,
            model: String::new(),
            thinking: String::new(),
            profile_id: None,
            credential_aliases: Vec::new(),
            project: None,
        },
        presence: BotPresence::Working,
    }];
    let mut takeovers = BTreeMap::new();

    record_takeover_requested(
        &mut bots,
        &mut takeovers,
        bot_id.clone(),
        "t-1".into(),
        "Solve SSO".into(),
        "http://127.0.0.1:42000/view".into(),
        "ws://127.0.0.1:42000/ws".into(),
    );
    assert!(takeovers.contains_key(&bot_id));
    assert!(matches!(
        bots[0].presence,
        BotPresence::HumanTakeover { .. }
    ));

    let cfg = bots[0].config.clone();
    upsert_bot(
        &mut bots,
        &mut takeovers,
        BotSummary {
            config: cfg,
            presence: BotPresence::Working,
        },
    );
    assert!(!takeovers.contains_key(&bot_id));
    assert!(matches!(bots[0].presence, BotPresence::Working));
    Ok(())
}

#[test]
fn concurrent_turns_route_by_source_and_approvals_release_held_chunks() -> Result<(), String> {
    use mancer_protocol::{RequestSource, ToolKind};

    let agent = TurnSource::Agent {
        agent: "harn".into(),
        thread_id: "t-agent".into(),
    };
    let bot_id = BotId::new("scout").map_err(|err| err.to_string())?;
    let bot = TurnSource::Bot {
        bot_id: bot_id.clone(),
        thread_id: "t-bot".into(),
    };
    let chief = TurnSource::Chief {
        thread_id: "main".into(),
    };

    let mut thread = ThreadPane {
        default_project: Some("/tmp".into()),
        threads: Vec::new(),
        target: Some(agent.clone()),
        pending_target: None,
        chosen: true,
        keep_choice: false,
        folder: Some("/tmp".into()),
        seen: HashMap::from([(
            chief.clone(),
            SeenThread {
                title: "Chief".into(),
                model: "gpt".into(),
                thinking: "low".into(),
                folder: None,
                lines: Vec::new(),
            },
        )]),
    };
    let mut lines = Vec::new();
    let mut tools = ToolFace::new();
    let mut tool_open = None;
    let mut open_tool = None;
    let mut agent_open = None;
    let mut runs = HashMap::new();
    let mut approvals = BTreeMap::new();
    let mut deciding = HashSet::new();

    let req_id = RequestId::new("req-bot-1").map_err(|err| err.to_string())?;
    approvals.insert(
        ApprovalKey(req_id.clone()),
        PermissionRequest {
            id: req_id.clone(),
            source: RequestSource::Bot {
                bot_id,
                thread_id: "t-bot".into(),
            },
            kind: ToolKind::Execute,
            title: "Run smoke suite".into(),
            command: Some("cargo test".into()),
            path: None,
            project: None,
            resource: None,
            input: String::new(),
            expires_unix: None,
            requires_human: false,
        },
    );
    deciding.insert(req_id.clone());

    {
        let mut router = TurnRouter {
            thread: &mut thread,
            preview: "Agent chat",
            model: "claude",
            thinking: "medium",
            lines: &mut lines,
            tools: &mut tools,
            tool_open: &mut tool_open,
            open_tool: &mut open_tool,
            agent_open: &mut agent_open,
            runs: &mut runs,
            approvals: &mut approvals,
            deciding: &mut deciding,
        };
        router.on_assistant_chunk(agent.clone(), "Agent reply.");
        router.on_assistant_chunk(bot.clone(), "Held until approved.");
        router.on_assistant_chunk(chief.clone(), "Chief coordination.");
        router.on_thinking_chunk(chief.clone(), "Planning.");
    }

    // Focused Agent receives live text directly; Bot and Chief stay isolated in `runs`.
    assert_eq!(lines.len(), 1);
    assert!(matches!(&lines[0], Entry::Reply(text) if text == "Agent reply."));
    assert_eq!(runs.len(), 3);

    let bot_run = runs
        .get(&bot)
        .ok_or_else(|| "missing bot run".to_string())?;
    assert!(bot_run.lines.is_empty());
    assert_eq!(bot_run.held, "Held until approved.");

    let chief_run = runs
        .get(&chief)
        .ok_or_else(|| "missing chief run".to_string())?;
    assert_eq!(chief_run.lines.len(), 2);

    // Resolving the Bot's approval clears `deciding` + `approvals` and flushes `held`.
    {
        let mut router = TurnRouter {
            thread: &mut thread,
            preview: "Agent chat",
            model: "claude",
            thinking: "medium",
            lines: &mut lines,
            tools: &mut tools,
            tool_open: &mut tool_open,
            open_tool: &mut open_tool,
            agent_open: &mut agent_open,
            runs: &mut runs,
            approvals: &mut approvals,
            deciding: &mut deciding,
        };
        router.resolve_approval(&req_id, Decision::Allow);
        router.on_turn_ended(chief.clone());
    }

    assert!(!approvals.contains_key(&ApprovalKey(req_id.clone())));
    assert!(!deciding.contains(&req_id));
    let bot_run_after = runs
        .get(&bot)
        .ok_or_else(|| "missing bot run after resolve".to_string())?;
    assert!(bot_run_after.held.is_empty());
    assert!(
        matches!(bot_run_after.lines.first(), Some(Entry::Reply(text)) if text == "Held until approved.")
    );

    // Ending Chief removes only Chief from `runs` and caches its seeded transcript in `seen`.
    assert!(!runs.contains_key(&chief));
    assert!(runs.contains_key(&agent));
    assert!(runs.contains_key(&bot));
    let chief_seen = thread
        .seen
        .get(&chief)
        .ok_or_else(|| "missing chief seen entry".to_string())?;
    assert_eq!(chief_seen.lines.len(), 2);
    Ok(())
}
