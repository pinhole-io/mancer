use super::resume::{shown_line, slash_commands};
use super::*;

pub(super) fn map_acp_lines(lines: &[mancer_acp::AcpLine]) -> Vec<mancer_protocol::TranscriptLine> {
    lines
        .iter()
        .filter_map(|line| {
            let role = match line.role.as_str() {
                "user" => mancer_protocol::LineRole::User,
                "assistant" => mancer_protocol::LineRole::Assistant,
                "thinking" => mancer_protocol::LineRole::Thinking,
                "tool" => mancer_protocol::LineRole::Tool,
                _ => return None,
            };
            let text = shown_line(role, &line.text);
            if role == mancer_protocol::LineRole::User && text.is_empty() {
                return None;
            }
            Some(mancer_protocol::TranscriptLine { role, text })
        })
        .collect()
}

pub(in super::super) fn acp_opened_json(
    opened: &mancer_acp::AcpOpened,
    agent: &str,
    fallback_folder: &Path,
) -> serde_json::Value {
    let folder = if opened.folder.is_empty() {
        Some(fallback_folder.display().to_string())
    } else {
        Some(opened.folder.clone())
    };
    let thread = OpenedThread {
        target: TurnSource::Agent {
            agent: agent.to_string(),
            thread_id: opened.id.clone(),
        },
        folder,
        title: shown_preview(&opened.preview),
        updated_at: opened.updated_at.clone(),
        model: opened.model.clone(),
        thinking: opened.thinking.clone(),
        levels: opened.levels.clone(),
        models: opened.models.clone(),
        lines: opened
            .lines
            .iter()
            .filter_map(|line| {
                let role = line_role(&line.role)?;
                let text = shown_line(role, &line.text);
                if role == mancer_protocol::LineRole::User && text.is_empty() {
                    return None;
                }
                Some(mancer_protocol::TranscriptLine { role, text })
            })
            .collect(),
        commands: slash_commands(&opened.commands),
        plan: mancer_protocol::PlanStep::bound(opened.plan.clone()),
        plan_title: mancer_protocol::clip_plan_text(
            &opened.plan_title,
            mancer_protocol::MAX_PLAN_TITLE,
        ),
        plan_body: mancer_protocol::clip_plan_text(
            &opened.plan_body,
            mancer_protocol::MAX_PLAN_BODY,
        ),
        usage: opened
            .usage
            .or_else(|| crate::models::context_usage(&opened.model, 0)),
        records: Vec::new(),
        log_seq: 0,
    };
    serde_json::to_value(&thread).unwrap_or_else(|_| serde_json::json!({}))
}

pub(in super::super) fn line_role(role: &str) -> Option<mancer_protocol::LineRole> {
    match role {
        "user" => Some(mancer_protocol::LineRole::User),
        "assistant" => Some(mancer_protocol::LineRole::Assistant),
        "thinking" => Some(mancer_protocol::LineRole::Thinking),
        "tool" => Some(mancer_protocol::LineRole::Tool),
        _ => None,
    }
}

pub(in super::super) fn open_folder(
    project: &Path,
    thread_id: Option<&str>,
    requested: Option<&str>,
) -> Result<PathBuf, String> {
    if thread_id.is_some_and(|id| !id.is_empty()) {
        return Ok(project.to_path_buf());
    }
    let path = match requested.filter(|path| !path.is_empty()) {
        Some(path) => PathBuf::from(path),
        None => project.to_path_buf(),
    };
    let canon = path
        .canonicalize()
        .map_err(|_| "the folder is missing".to_string())?;
    if !canon.is_dir() {
        return Err("the folder is not a directory".to_string());
    }
    if canon.parent().is_none() {
        return Err("the folder cannot be the root".to_string());
    }
    Ok(canon)
}

pub(in super::super) fn project_paths(root: &Path, query: &str) -> Vec<String> {
    const SCAN: usize = 4_000;
    let needle = query.trim().to_lowercase();
    if let Some(cached) = cached_paths(root) {
        return filter_paths(&needle, &cached);
    }
    if PATH_WALK
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
        .is_err()
    {
        return filter_paths(&needle, &cached_paths(root).unwrap_or_default());
    }
    let found = walk_paths(root, SCAN);
    store_paths(root, &found);
    PATH_WALK.store(false, Ordering::Release);
    filter_paths(&needle, &found)
}

pub(in super::super) fn walk_paths(root: &Path, scan: usize) -> Vec<String> {
    let mut found = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    let mut seen = 0usize;
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            seen += 1;
            if seen > scan {
                return found;
            }
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if matches!(name, ".git" | ".harn" | "target" | "node_modules") {
                continue;
            }
            let path = entry.path();
            let Ok(relative) = path.strip_prefix(root) else {
                continue;
            };
            let text = relative.to_string_lossy().replace('\\', "/");
            if path.is_dir() {
                pending.push(path);
            }
            if !text.is_empty() {
                found.push(text);
            }
        }
    }
    found
}

pub(super) static PATH_WALK: AtomicBool = AtomicBool::new(false);

pub(in super::super) fn path_cache() -> &'static Mutex<Option<PathCache>> {
    static CACHE: Mutex<Option<PathCache>> = Mutex::new(None);
    &CACHE
}

pub(in super::super) fn cached_paths(root: &Path) -> Option<Vec<String>> {
    let cache = lock(path_cache());
    let cache = cache.as_ref()?;
    if cache.root == root && cache.at.elapsed() < Duration::from_secs(5) {
        Some(cache.paths.clone())
    } else {
        None
    }
}

pub(in super::super) fn store_paths(root: &Path, paths: &[String]) {
    *lock(path_cache()) = Some(PathCache {
        root: root.to_path_buf(),
        paths: paths.to_vec(),
        at: Instant::now(),
    });
}

pub(in super::super) fn filter_paths(needle: &str, paths: &[String]) -> Vec<String> {
    const MAX: usize = 20;
    let mut starts = Vec::new();
    let mut rest = Vec::new();
    for path in paths {
        let lower = path.to_lowercase();
        let name = lower.rsplit('/').next().unwrap_or(&lower);
        if needle.is_empty() || lower.starts_with(needle) || name.starts_with(needle) {
            starts.push(path.clone());
        } else if lower.contains(needle) {
            rest.push(path.clone());
        }
        if needle.is_empty() && starts.len() == MAX {
            break;
        }
    }
    starts.truncate(MAX);
    if starts.len() < MAX {
        let room = MAX - starts.len();
        starts.extend(rest.into_iter().take(room));
    }
    starts
}

pub(in super::super) fn config_get(
    hub: &Arc<Hub>,
    conn_id: ConnId,
    id: u64,
    session: &SessionId,
    roster: &Arc<Mutex<Roster>>,
    section: &str,
) {
    if let Err((code, message)) = hub.check_session(conn_id, session) {
        hub.send_error(conn_id, Some(id), code, message);
        return;
    }
    if section != "agents" {
        hub.send_error(conn_id, Some(id), CODE_PARAMS, "unknown section");
        return;
    }
    let worker = Arc::clone(hub);
    let roster = Arc::clone(roster);
    tokio::spawn(async move {
        wait_boot_async(&roster).await;
        let payload = agent_section(&lock(&roster));
        worker.send_result(conn_id, id, &payload);
    });
}
