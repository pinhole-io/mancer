use super::*;
use mancer_protocol::{LogKind, LogRecord};

#[test]
fn safe_browser_url_allows_only_clean_http_links() {
    assert_eq!(
        safe_browser_url("http://127.0.0.1:42000/view").as_deref(),
        Some("http://127.0.0.1:42000/view")
    );
    assert_eq!(
        safe_browser_url("https://localhost:8443/live").as_deref(),
        Some("https://localhost:8443/live")
    );
    assert!(safe_browser_url("--evil-flag").is_none());
    assert!(safe_browser_url("file:///etc/passwd").is_none());
    assert!(safe_browser_url("javascript:alert(1)").is_none());
    assert!(safe_browser_url("http://127.0.0.1/has space").is_none());
    assert!(safe_browser_url("").is_none());
    assert!(safe_browser_url("   ").is_none());
    assert!(safe_browser_url("data:text/html,hi").is_none());
    assert_eq!(
        safe_browser_url("  HTTPS://Example.com/a  ").as_deref(),
        Some("HTTPS://Example.com/a")
    );
}

#[test]
fn terminal_command_without_session_reports_terminal_failed() {
    let slot = Slot {
        client: Mutex::new(None),
        session: Mutex::new(None),
    };
    let (tx, rx) = std::sync::mpsc::channel();
    run_command(
        &slot,
        Command::TerminalOpen {
            folder: "/tmp".to_string(),
            cols: 80,
            rows: 24,
        },
        &tx,
    );
    assert!(matches!(rx.recv(), Ok(Note::TerminalFailed(_))));
}

fn sample_record(seq: u64, kind: LogKind, text: &str) -> LogRecord {
    LogRecord {
        seq,
        actor: if kind == LogKind::User {
            "user".to_string()
        } else {
            "harn".to_string()
        },
        kind,
        text: text.to_string(),
        tool_id: if kind == LogKind::Tool {
            format!("tool-{seq}")
        } else {
            String::new()
        },
        paths: Vec::new(),
        commit: String::new(),
        parent: 0,
        changes: Vec::new(),
    }
}

fn opened_with(records: Vec<LogRecord>, log_seq: u64) -> OpenedThread {
    OpenedThread {
        target: TurnSource::Agent {
            agent: "harn".to_string(),
            thread_id: "t-hotdog".to_string(),
        },
        folder: None,
        title: "use multiple agents and research hot dogs".to_string(),
        updated_at: String::new(),
        model: String::new(),
        thinking: String::new(),
        levels: Vec::new(),
        models: Vec::new(),
        lines: Vec::new(),
        commands: Vec::new(),
        plan: Vec::new(),
        plan_title: String::new(),
        plan_body: String::new(),
        usage: None,
        records,
        log_seq,
    }
}

#[test]
fn a_reopened_tail_loads_the_user_message_from_earlier_pages() {
    let opened = opened_with(
        vec![
            sample_record(201, LogKind::Tool, "hotdog-market"),
            sample_record(202, LogKind::Assistant, "Research is done."),
        ],
        202,
    );
    assert!(log_tail_missing_start(&opened));
    let filled = fill_opened_log_with(opened, |after, _limit| {
        let records = match after {
            0 => vec![
                sample_record(
                    1,
                    LogKind::User,
                    "use multiple agents and research hot dogs",
                ),
                sample_record(2, LogKind::Assistant, "I’ll split the research."),
            ],
            2 => vec![
                sample_record(201, LogKind::Tool, "hotdog-market"),
                sample_record(202, LogKind::Assistant, "Research is done."),
            ],
            _ => Vec::new(),
        };
        Ok(ThreadLogPage { records, head: 202 })
    });
    assert_eq!(filled.records[0].kind, LogKind::User);
    assert_eq!(
        filled.records[0].text,
        "use multiple agents and research hot dogs"
    );
    assert_eq!(filled.records.last().map(|row| row.seq), Some(202));
}

#[test]
fn a_complete_open_does_not_fetch_the_log_again() {
    let opened = opened_with(
        vec![
            sample_record(1, LogKind::User, "hi"),
            sample_record(2, LogKind::Assistant, "hello"),
        ],
        2,
    );
    let mut fetches = 0;
    let filled = fill_opened_log_with(opened, |_, _| {
        fetches += 1;
        Ok(ThreadLogPage {
            records: Vec::new(),
            head: 2,
        })
    });
    assert_eq!(fetches, 0);
    assert_eq!(filled.records[0].text, "hi");
}

#[test]
fn a_failed_log_page_keeps_the_open_tail() {
    let opened = opened_with(vec![sample_record(201, LogKind::Assistant, "later")], 201);
    let filled = fill_opened_log_with(opened, |_, _| Err("socket closed".to_string()));
    assert_eq!(filled.records.len(), 1);
    assert_eq!(filled.records[0].seq, 201);
}
