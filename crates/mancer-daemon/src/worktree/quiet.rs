use super::branch::{dirty, has_commits, merged_pr, remove_worktree};
use super::repo::now_secs;
use super::*;

/// Remove trees that match the cleanup rules.
///
/// Returns an error when every cleanup rule is off.
pub(crate) fn cleanup(busy: impl Fn(&str) -> bool) -> Result<usize, String> {
    let config = settings();
    if !config.cleanup_enabled() {
        return Err("cleanup is off".to_string());
    }
    Ok(cleanup_with(&config, &busy))
}

pub(crate) fn cleanup_quiet(busy: impl Fn(&str) -> bool) -> usize {
    let config = settings();
    if !config.cleanup_enabled() {
        return 0;
    }
    cleanup_with(&config, &busy)
}

pub(super) fn cleanup_with(config: &WorktreeConfig, busy: &impl Fn(&str) -> bool) -> usize {
    let now = now_secs();
    let mut file = load();
    let mut removed = 0;
    let mut keep = Vec::new();
    for row in file.records.drain(..) {
        if row.threads.iter().any(|thread| busy(thread)) {
            keep.push(row);
            continue;
        }
        let path = PathBuf::from(&row.path);
        if config.keep_dirty && dirty(&path) {
            keep.push(row);
            continue;
        }
        let idle = config.idle_days > 0
            && row.last_active > 0
            && now.saturating_sub(row.last_active) >= u64::from(config.idle_days) * 86_400;
        let settled = config.settle_days > 0
            && row.settled_at > 0
            && now.saturating_sub(row.settled_at) >= u64::from(config.settle_days) * 86_400;
        let unchanged = config.delete_unchanged && !has_commits(&path, &row.base_ref, &row.branch);
        let merged = config.delete_merged && merged_pr(&path, &row.pr_url);
        let orphan = config.delete_with_thread && row.threads.is_empty();
        if idle || settled || unchanged || merged || orphan {
            let _ = remove_worktree(Path::new(&row.repo), &path, &row.branch);
            removed += 1;
        } else {
            keep.push(row);
        }
    }
    file.records = keep;
    let _ = save(&file);
    removed
}
