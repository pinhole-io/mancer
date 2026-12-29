use super::*;

fn sample(kind: LogKind, text: &str) -> LogDraft {
    LogDraft {
        actor: "harn".to_string(),
        kind,
        text: text.to_string(),
        tool_id: String::new(),
        paths: Vec::new(),
        commit: String::new(),
        parent: 0,
        changes: Vec::new(),
    }
}

#[test]
fn a_user_record_projects_without_the_memory_block() {
    let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("temp dir: {error:?}"));
    let log = ThreadLog::open(Some(dir.path()));
    let stored = format!(
        "{}\n## Porque reference\n\nNick\n{}\n\nhi",
        mancer_protocol::MEMORY_OPEN,
        mancer_protocol::MEMORY_CLOSE,
    );
    log.append("harn", "t1", sample(LogKind::User, &stored))
        .unwrap_or_else(|error| panic!("append: {error:?}"));
    let view = log
        .tail("harn", "t1", 10)
        .unwrap_or_else(|error| panic!("tail: {error:?}"));
    assert_eq!(view.lines[0].text, "hi");
    assert_eq!(view.records[0].text, stored);
}

#[test]
fn append_then_tail_keeps_order() {
    let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("temp dir: {error:?}"));
    let log = ThreadLog::open(Some(dir.path()));
    log.append("harn", "t1", sample(LogKind::User, "hi"))
        .unwrap_or_else(|error| panic!("append: {error:?}"));
    log.append("harn", "t1", sample(LogKind::Assistant, "yo"))
        .unwrap_or_else(|error| panic!("append: {error:?}"));
    let view = log
        .tail("harn", "t1", 10)
        .unwrap_or_else(|error| panic!("tail: {error:?}"));
    assert_eq!(view.head, 2);
    assert_eq!(view.records.len(), 2);
    assert_eq!(view.lines.len(), 2);
    assert_eq!(view.lines[0].text, "hi");
    assert_eq!(view.lines[1].role, LineRole::Assistant);
}

#[test]
fn seed_runs_once() {
    let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("temp dir: {error:?}"));
    let log = ThreadLog::open(Some(dir.path()));
    let lines = vec![TranscriptLine {
        role: LineRole::User,
        text: "old".to_string(),
    }];
    log.seed("harn", "t1", &lines)
        .unwrap_or_else(|error| panic!("seed: {error:?}"));
    log.seed("harn", "t1", &lines)
        .unwrap_or_else(|error| panic!("seed again: {error:?}"));
    let view = log
        .tail("harn", "t1", 10)
        .unwrap_or_else(|error| panic!("tail: {error:?}"));
    assert_eq!(view.records.len(), 1);
    assert_eq!(view.records[0].actor, "user");
}

#[test]
fn a_torn_line_is_skipped() {
    let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("temp dir: {error:?}"));
    let log = ThreadLog::open(Some(dir.path()));
    log.append("harn", "t1", sample(LogKind::User, "ok"))
        .unwrap_or_else(|error| panic!("append: {error:?}"));
    let path = dir.path().join("logs").join("harn").join("t1.jsonl");
    let mut file = OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap_or_else(|error| panic!("open: {error:?}"));
    writeln!(file, "{{not json").unwrap_or_else(|error| panic!("tear: {error:?}"));
    let view = log
        .tail("harn", "t1", 10)
        .unwrap_or_else(|error| panic!("tail: {error:?}"));
    assert_eq!(view.records.len(), 1);
}

#[test]
fn truncate_drops_later_records() {
    let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("temp dir: {error:?}"));
    let log = ThreadLog::open(Some(dir.path()));
    log.append("harn", "t1", sample(LogKind::User, "one"))
        .unwrap_or_else(|error| panic!("one: {error:?}"));
    log.append("harn", "t1", sample(LogKind::User, "two"))
        .unwrap_or_else(|error| panic!("two: {error:?}"));
    log.truncate_after("harn", "t1", 1)
        .unwrap_or_else(|error| panic!("truncate: {error:?}"));
    let view = log
        .tail("harn", "t1", 10)
        .unwrap_or_else(|error| panic!("tail: {error:?}"));
    assert_eq!(view.head, 1);
    assert_eq!(view.records[0].text, "one");
}

#[test]
fn archive_moves_the_file_and_restore_puts_it_back() {
    let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("temp dir: {error:?}"));
    let log = ThreadLog::open(Some(dir.path()));
    log.append("harn", "t1", sample(LogKind::User, "keep"))
        .unwrap_or_else(|error| panic!("append: {error:?}"));
    log.archive("harn", "t1")
        .unwrap_or_else(|error| panic!("archive: {error:?}"));
    assert!(
        log.tail("harn", "t1", 10)
            .unwrap_or_else(|error| panic!("empty: {error:?}"))
            .records
            .is_empty()
    );
    assert!(
        dir.path()
            .join("archive")
            .join("harn")
            .join("t1.jsonl")
            .is_file()
    );
    log.restore_archive("harn", "t1")
        .unwrap_or_else(|error| panic!("restore: {error:?}"));
    assert_eq!(
        log.tail("harn", "t1", 10)
            .unwrap_or_else(|error| panic!("back: {error:?}"))
            .head,
        1
    );
}

#[test]
fn a_full_log_refuses_the_next_append() {
    let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("temp dir: {error:?}"));
    let log = ThreadLog::open(Some(dir.path()));
    let path = {
        log.append("harn", "t1", sample(LogKind::User, "x"))
            .unwrap_or_else(|error| panic!("first: {error:?}"));
        dir.path().join("logs").join("harn").join("t1.jsonl")
    };
    let fat = vec![b'a'; (MAX_LOG_BYTES as usize) - 8];
    fs::write(&path, fat).unwrap_or_else(|error| panic!("fill: {error:?}"));
    let error = log
        .append("harn", "t1", sample(LogKind::User, "more"))
        .map_or_else(|error| error, |_| panic!("full"));
    assert_eq!(error, "the thread log is full");
}

#[test]
fn a_thread_id_with_a_slash_is_refused() {
    let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("temp dir: {error:?}"));
    let log = ThreadLog::open(Some(dir.path()));
    let error = log
        .append("harn", "../x", sample(LogKind::User, "no"))
        .map_or_else(|error| error, |_| panic!("path"));
    assert_eq!(error, "invalid thread");
}
