use super::{
    FileChange, LogKind, LogRecord, MAX_PLAN_CONTENT, PlanStep, ServerNotice, ServiceRestart,
    ServiceStatus, SetupStatus, ThreadRow, parse_setup_key,
};

#[test]
fn a_missing_setup_flag_means_no_key() {
    let status: SetupStatus = serde_json::from_str("{}").unwrap_or_else(|error| panic!("{error}"));
    assert!(!status.key_present);
}

#[test]
fn a_long_key_is_rejected_without_the_key() {
    let key = "k".repeat(513);
    let error = match parse_setup_key("openai", &key, None) {
        Ok(_) => panic!("long key"),
        Err(error) => error,
    };
    assert_eq!(error, "the key is too long");
    assert!(!error.contains(&key));
}

#[test]
fn a_thread_row_without_busy_is_idle() {
    let raw = r#"{"target":{"kind":"agent","agent":"harn","thread_id":"t1"},"title":"Fix"}"#;
    let row: ThreadRow = serde_json::from_str(raw).unwrap_or_else(|error| panic!("{error}"));
    assert!(!row.busy);
    let busy = ThreadRow { busy: true, ..row };
    let stored = serde_json::to_string(&busy).unwrap_or_else(|error| panic!("{error}"));
    assert!(stored.contains("\"busy\":true"));
}

#[test]
fn a_tool_event_without_changes_decodes_as_empty() {
    let raw = r#"{"type":"tool","source":{"kind":"agent","agent":"harn","thread_id":"t1"},"id":"c","text":"Edit","input":"","output":""}"#;
    let notice: ServerNotice = serde_json::from_str(raw).unwrap_or_else(|error| panic!("{error}"));
    let ServerNotice::Tool { changes, .. } = notice else {
        panic!("the event was not a tool");
    };
    assert!(changes.is_empty());
}

#[test]
fn a_log_record_without_changes_decodes_as_empty() {
    let raw = r#"{"seq":1,"actor":"harn","kind":"tool","text":"Edit","tool_id":"c"}"#;
    let record: LogRecord = serde_json::from_str(raw).unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(record.kind, LogKind::Tool);
    assert!(record.changes.is_empty());
    let stored = LogRecord {
        seq: 2,
        actor: "harn".to_string(),
        kind: LogKind::Tool,
        text: "Edit".to_string(),
        tool_id: "c".to_string(),
        paths: Vec::new(),
        commit: String::new(),
        parent: 0,
        changes: vec![FileChange {
            path: "src/main.rs".to_string(),
            diff: "+ok\n".to_string(),
        }],
    };
    let again: LogRecord = serde_json::from_str(
        &serde_json::to_string(&stored).unwrap_or_else(|error| panic!("{error}")),
    )
    .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(again.changes[0].path, "src/main.rs");
}

#[test]
fn a_plan_event_round_trips_and_a_missing_plan_is_empty() {
    let notice = ServerNotice::Plan {
        source: super::TurnSource::Agent {
            agent: "harn".to_string(),
            thread_id: "t1".to_string(),
        },
        entries: vec![PlanStep {
            content: "Add the route".to_string(),
            priority: "high".to_string(),
            status: "pending".to_string(),
        }],
        title: "Add the route".to_string(),
        body: "# Add the route\n\n## Overview\n\nShip the route.\n".to_string(),
        replace_body: false,
        replace_steps: false,
    };
    let raw = serde_json::to_string(&notice).unwrap_or_else(|error| panic!("{error}"));
    let again: ServerNotice = serde_json::from_str(&raw).unwrap_or_else(|error| panic!("{error}"));
    let ServerNotice::Plan {
        entries,
        title,
        body,
        replace_body,
        replace_steps,
        ..
    } = again
    else {
        panic!("the event was not a plan");
    };
    assert_eq!(entries[0].content, "Add the route");
    assert_eq!(entries[0].priority, "high");
    assert_eq!(title, "Add the route");
    assert!(body.contains("## Overview"));
    assert!(!replace_body);
    assert!(!replace_steps);
    let bare: ServerNotice = serde_json::from_str(
        r#"{"type":"plan","source":{"kind":"agent","agent":"harn","thread_id":"t1"},"entries":[]}"#,
    )
    .unwrap_or_else(|error| panic!("{error}"));
    let ServerNotice::Plan {
        replace_body,
        replace_steps,
        entries,
        ..
    } = bare
    else {
        panic!("the event was not a plan");
    };
    assert!(entries.is_empty());
    assert!(!replace_body);
    assert!(!replace_steps);
    let opened: super::OpenedThread = serde_json::from_str(
        r#"{"target":{"kind":"agent","agent":"harn","thread_id":"t1"},"model":"m","thinking":"none","lines":[]}"#,
    )
    .unwrap_or_else(|error| panic!("{error}"));
    assert!(opened.plan.is_empty());
    assert!(opened.plan_title.is_empty());
    assert!(opened.plan_body.is_empty());
    let bounded = PlanStep::bound([
        PlanStep {
            content: String::new(),
            priority: String::new(),
            status: String::new(),
        },
        PlanStep {
            content: "x".repeat(MAX_PLAN_CONTENT + 8),
            priority: "nope".to_string(),
            status: "skipped".to_string(),
        },
    ]);
    assert_eq!(bounded.len(), 1);
    assert_eq!(bounded[0].content.chars().count(), MAX_PLAN_CONTENT);
    assert_eq!(bounded[0].priority, "medium");
    assert_eq!(bounded[0].status, "pending");
}

#[test]
fn context_usage_notice_and_opened_thread_round_trip() -> Result<(), serde_json::Error> {
    let notice = ServerNotice::Usage {
        source: super::TurnSource::Agent {
            agent: "harn".to_string(),
            thread_id: "t1".to_string(),
        },
        used: 68_000,
        size: 200_000,
        prompt: Some(16_950),
        cached: Some(15_104),
    };
    let encoded = serde_json::to_string(&notice)?;
    let decoded: ServerNotice = serde_json::from_str(&encoded)?;
    assert_eq!(decoded, notice);

    let bare: super::OpenedThread = serde_json::from_str(
        r#"{"target":{"kind":"agent","agent":"harn","thread_id":"t1"},"model":"m","thinking":"none","lines":[]}"#,
    )?;
    assert_eq!(bare.usage, None);

    let with_usage: super::OpenedThread = serde_json::from_str(
        r#"{"target":{"kind":"agent","agent":"harn","thread_id":"t1"},"model":"m","thinking":"none","lines":[],"usage":{"used":68000,"size":200000}}"#,
    )?;
    assert_eq!(
        with_usage.usage,
        Some(super::ContextUsage {
            used: 68_000,
            size: 200_000,
            prompt: None,
            cached: None,
        })
    );

    let with_cache: super::OpenedThread = serde_json::from_str(
        r#"{"target":{"kind":"agent","agent":"harn","thread_id":"t1"},"model":"m","thinking":"none","lines":[],"usage":{"used":16950,"size":1000000,"prompt":16950,"cached":15104}}"#,
    )?;
    assert_eq!(
        with_cache.usage,
        Some(super::ContextUsage {
            used: 16_950,
            size: 1_000_000,
            prompt: Some(16_950),
            cached: Some(15_104),
        })
    );
    Ok(())
}

#[test]
fn a_service_row_without_restart_uses_on_failure() -> Result<(), serde_json::Error> {
    let row: ServiceStatus = serde_json::from_str(
        r#"{"id":"local/api","name":"api","state":"running","port":41000,"on_crash":"report"}"#,
    )?;
    assert_eq!(row.restart, ServiceRestart::OnFailure);
    assert_eq!(serde_json::to_value(&row)?["restart"], "on-failure");
    Ok(())
}
