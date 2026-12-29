use super::*;

fn row(title: &str, busy: bool) -> ThreadRow {
    ThreadRow {
        target: TurnSource::Agent {
            agent: "harn".to_string(),
            thread_id: "t1".to_string(),
        },
        title: title.to_string(),
        updated_at: String::new(),
        folder: None,
        busy,
    }
}

#[test]
fn a_busy_thread_is_listed_as_working() {
    let rows = vec![row("Fix the tray", true), row("Idle note", false)];
    let snapshot = Snapshot::from_lists(&rows, &[]);
    assert_eq!(snapshot.working, vec!["harn: Fix the tray".to_string()]);
    assert_eq!(snapshot.idle, 1);
    assert!(snapshot.connected);
    assert_eq!(snapshot.tooltip(), "harn: Fix the tray");
}

#[test]
fn an_underscore_in_a_title_is_escaped() {
    assert_eq!(menu_text("fix_tray"), "fix__tray");
}

#[test]
fn the_menu_ends_with_reset_and_exit() {
    let tray = MancerTray {
        snapshot: Snapshot::down(),
        icons: Vec::new(),
        theme: String::new(),
    };
    let labels: Vec<String> = ksni::Tray::menu(&tray)
        .into_iter()
        .filter_map(|item| match item {
            MenuItem::Standard(item) => Some(item.label),
            _ => None,
        })
        .collect();
    assert!(labels.iter().any(|label| label == "Open Mancer"));
    let tail: Vec<&str> = labels.iter().rev().take(2).map(String::as_str).collect();
    assert_eq!(tail, ["Exit", "Reset daemon"]);
}

#[test]
fn a_disconnected_snapshot_says_the_daemon_is_down() {
    assert_eq!(Snapshot::down().tooltip(), "The daemon is not running");
}

#[test]
fn a_replaced_binary_path_points_at_the_new_file() {
    let dir = std::env::temp_dir().join(format!("mancer-bin-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap_or_else(|error| panic!("{error:?}"));
    let bin = dir.join("mancer");
    std::fs::write(&bin, b"x").unwrap_or_else(|error| panic!("{error:?}"));
    let deleted = PathBuf::from(format!("{} (deleted)", bin.display()));
    assert_eq!(restored_bin(&deleted).as_deref(), Some(bin.as_path()));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn tray_skips_notification_while_window_lock_is_held() {
    let dir = std::env::temp_dir().join(format!("mancer-tray-lock-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap_or_else(|error| panic!("{error:?}"));
    let lock_path = dir.join("window.lock");
    let lock_file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .unwrap_or_else(|error| panic!("{error:?}"));
    lock_file
        .try_lock()
        .unwrap_or_else(|error| panic!("{error:?}"));

    let sample = SystemNotice {
        id: "finished:agent:harn:t1".to_string(),
        title: "Turn finished".to_string(),
        body: "harn: Fix the tray".to_string(),
        target: None,
    };
    let mut posted = Vec::new();
    let sent = post_if_window_closed_with(&lock_path, sample.clone(), |notice| {
        posted.push(notice);
    });
    assert!(!sent);
    assert!(posted.is_empty());

    drop(lock_file);
    let sent = post_if_window_closed_with(&lock_path, sample.clone(), |notice| {
        posted.push(notice);
    });
    assert!(sent);
    assert_eq!(posted, vec![sample]);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn tray_suppresses_turn_ended_after_error_for_same_thread() {
    let mut state = TrayState::new();
    let source = TurnSource::Agent {
        agent: "harn".to_string(),
        thread_id: "t1".to_string(),
    };
    state.threads = vec![row("Fix the tray", true)];

    let failed = state.on_notice(ServerNotice::Error {
        source: Some(source.clone()),
        message: "boom".to_string(),
    });
    assert_eq!(
        failed.as_ref().map(|item| item.title.as_str()),
        Some("Turn failed")
    );
    assert_eq!(
        failed.as_ref().map(|item| item.body.as_str()),
        Some("harn: Fix the tray")
    );

    let trailing_end = state.on_notice(ServerNotice::TurnEnded {
        source: source.clone(),
    });
    assert!(trailing_end.is_none());

    let next_end = state.on_notice(ServerNotice::TurnEnded { source });
    assert_eq!(
        next_end.as_ref().map(|item| item.title.as_str()),
        Some("Turn finished")
    );
}

#[test]
fn tray_builds_notices_for_approval_and_takeover() {
    use mancer_protocol::{BotId, QuestionRequest, RequestId, RequestSource, ToolKind};

    let mut state = TrayState::new();
    state.threads = vec![row("Fix the tray", true)];

    let approval = state.on_notice(ServerNotice::PermissionRequested {
        request: PermissionRequest {
            id: RequestId::new("req-1").unwrap_or_else(|error| panic!("{error:?}")),
            source: RequestSource::Agent {
                agent: "harn".to_string(),
                thread_id: "t1".to_string(),
            },
            kind: ToolKind::Execute,
            title: "Run cargo test".to_string(),
            command: Some("cargo test".to_string()),
            path: None,
            project: None,
            resource: None,
            input: String::new(),
            expires_unix: None,
            requires_human: false,
        },
    });
    assert_eq!(
        approval.as_ref().map(|item| item.title.as_str()),
        Some("Approval needed")
    );

    let question = state.on_notice(ServerNotice::QuestionRequested {
        request: QuestionRequest {
            id: RequestId::new("q-1").unwrap_or_else(|error| panic!("{error:?}")),
            source: RequestSource::Agent {
                agent: "harn".to_string(),
                thread_id: "t1".to_string(),
            },
            prompt: "secret prompt".to_string(),
            choices: Vec::new(),
        },
    });
    assert_eq!(
        question.as_ref().map(|item| item.title.as_str()),
        Some("Question waiting")
    );
    assert_eq!(
        question.as_ref().map(|item| item.body.as_str()),
        Some("harn: Fix the tray")
    );
    assert_eq!(
        approval.as_ref().map(|item| item.body.as_str()),
        Some("harn: Fix the tray")
    );

    let bot_id = BotId::new("qa-bot").unwrap_or_else(|error| panic!("{error:?}"));
    let takeover = state.on_notice(ServerNotice::TakeoverRequested {
        bot_id,
        thread_id: "main".to_string(),
        reason: "Captcha".to_string(),
        view_url: "https://example.test".to_string(),
        ws_url: String::new(),
    });
    assert_eq!(
        takeover.as_ref().map(|item| item.title.as_str()),
        Some("Takeover needed")
    );
    assert_eq!(
        takeover.as_ref().map(|item| item.body.as_str()),
        Some("bot:qa-bot needs takeover")
    );
}
