use super::*;

/// `session/open` returns only the tail of the thread log.
pub(super) fn log_tail_missing_start(opened: &OpenedThread) -> bool {
    opened.records.first().is_some_and(|record| record.seq > 1)
}

pub(super) fn fill_opened_log(
    client: &Client,
    session: &SessionId,
    opened: OpenedThread,
) -> OpenedThread {
    if !matches!(opened.target, TurnSource::Agent { .. }) {
        return opened;
    }
    let target = opened.target.clone();
    fill_opened_log_with(opened, |after, limit| {
        client
            .thread_log(session, &target, after, limit)
            .map_err(|error| error.to_string())
    })
}

pub(super) fn fill_opened_log_with(
    mut opened: OpenedThread,
    mut fetch: impl FnMut(u64, u32) -> Result<ThreadLogPage, String>,
) -> OpenedThread {
    if !log_tail_missing_start(&opened) {
        return opened;
    }
    let Ok(records) = read_full_log(&mut fetch, opened.log_seq) else {
        return opened;
    };
    let Some(tail_start) = opened.records.first().map(|record| record.seq) else {
        return opened;
    };
    if records
        .first()
        .is_some_and(|record| record.seq <= tail_start)
    {
        opened.records = records;
    }
    opened
}

pub(super) fn read_full_log(
    fetch: &mut impl FnMut(u64, u32) -> Result<ThreadLogPage, String>,
    head: u64,
) -> Result<Vec<LogRecord>, String> {
    const MAX_PAGES: usize = 4096;
    let mut records = Vec::new();
    let mut after = 0_u64;
    for _ in 0..MAX_PAGES {
        let page = fetch(after, MAX_LOG_PAGE as u32)?;
        let Some(last) = page.records.last() else {
            break;
        };
        let next = last.seq;
        records.extend(page.records);
        if next <= after || next >= page.head || (head > 0 && next >= head) {
            break;
        }
        after = next;
    }
    Ok(records)
}
