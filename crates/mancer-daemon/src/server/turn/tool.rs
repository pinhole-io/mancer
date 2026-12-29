use super::*;

pub(super) const MAX_CHECKPOINTS: u32 = 32;

pub(super) fn actor_name(source: &TurnSource) -> String {
    match source {
        TurnSource::Agent { agent, .. } => agent.clone(),
        TurnSource::Bot { bot_id, .. } => format!("bot:{bot_id}"),
        TurnSource::Chief { .. } => "chief".to_string(),
    }
}

pub(super) fn append_assistant_text(stored: &mut String, text: &str, after_tool: &mut bool) {
    if *after_tool && !stored.is_empty() {
        if !stored.ends_with('\n') {
            stored.push('\n');
        }
        stored.push('\n');
    }
    *after_tool = false;
    stored.push_str(text);
}

pub(super) fn remember_assistant(
    transcript: &Mutex<String>,
    after_tool: &Mutex<bool>,
    hub: &Hub,
    source: &TurnSource,
    text: &str,
    live: bool,
) {
    let mut stored = lock(transcript);
    let mut boundary = lock(after_tool);
    append_assistant_text(&mut stored, text, &mut boundary);
    drop(boundary);
    drop(stored);
    if !live {
        return;
    }
    hub.send_event(ServerNotice::Assistant {
        source: source.clone(),
        text: clip(text, 8_000),
    });
}

pub(in super::super) fn tool_decision(
    lua: &Runtime,
    hub: &Arc<Hub>,
    handle: &Handle,
    source: RequestSource,
    project: &Path,
    ask: ToolAsk,
) -> ToolAnswer {
    if super::super::approvals::desk_owns_mcp(&ask.tool) {
        return ToolAnswer::Allow;
    }
    let Some(kind) = kind_for(&ask.tool, ask.command.as_deref()) else {
        if !hub.ask_mode().asks(ToolKind::Execute) {
            return ToolAnswer::Allow;
        }
        let permission = permission_from_tool(&ask, ToolKind::Execute);
        let spec = ApprovalSpec::from_acp(source, project, &permission);
        return match block_on_safe(handle, hub.request_approval_unbounded(spec)) {
            Decision::Allow | Decision::AllowAlways => ToolAnswer::Allow,
            Decision::Deny => ToolAnswer::Deny,
        };
    };
    let permission = permission_from_tool(&ask, kind);
    match decide_permission(lua, hub, handle, source, project, permission) {
        Decision::Allow | Decision::AllowAlways => ToolAnswer::Allow,
        Decision::Deny => ToolAnswer::Deny,
    }
}

pub(in super::super) fn permission_from_tool(ask: &ToolAsk, kind: ToolKind) -> PermissionAsk {
    PermissionAsk {
        title: permission_title(ask),
        kind,
        command: ask.command.clone(),
        paths: ask.path.clone().into_iter().collect(),
        input: String::new(),
        allow_once_id: "allow".to_string(),
        allow_always_id: "allow_always".to_string(),
        deny_id: "deny".to_string(),
    }
}

pub(in super::super) fn permission_title(ask: &ToolAsk) -> String {
    if ask.detail.is_empty() {
        ask.tool.clone()
    } else {
        format!("{}: {}", ask.tool, ask.detail)
    }
}

pub(super) async fn current_model_async(brain: &Brain) -> String {
    match brain {
        Brain::Acp { handle, .. } => handle
            .models_async()
            .await
            .map(|list| list.current)
            .unwrap_or_default(),
        Brain::Harn(session) => session
            .models()
            .await
            .map(|list| list.current)
            .unwrap_or_default(),
    }
}

pub(in super::super) fn kind_for(tool: &str, command: Option<&str>) -> Option<ToolKind> {
    if command.is_some() {
        return Some(ToolKind::Execute);
    }
    match tool {
        "read" | "ls" | "grep" => Some(ToolKind::Read),
        "write" | "apply_patch" | "delete" => Some(ToolKind::Edit),
        "fetch" => Some(ToolKind::Fetch),
        _ => None,
    }
}

pub(super) fn observe(
    lua: &Runtime,
    hub: &Hub,
    source: &TurnSource,
    scope: &HookScope,
    update: &mancer_acp::AgentUpdate,
    failed: &Mutex<Option<String>>,
) -> String {
    if lock(failed).is_some() {
        return update.text.clone();
    }
    match lua.observe_scoped(UpdateInput {
        scope: scope.clone(),
        kind: update.kind.as_str().to_string(),
        text: update.text.clone(),
        tool_id: update.tool_id.clone(),
        tool_input: update.tool_input.clone(),
        tool_output: update.tool_output.clone(),
    }) {
        Ok(effect) => {
            emit_update(hub, source, &effect);
            if let Some(message) = effect.aborted {
                *lock(failed) = Some(message);
            }
            effect.replacement.unwrap_or_else(|| update.text.clone())
        }
        Err(error) => {
            *lock(failed) = Some(error.to_string());
            update.text.clone()
        }
    }
}

pub(super) fn hook_fields(exec: &TurnExec, job: bool) -> (String, bool, String) {
    match exec {
        TurnExec::Agent {
            folder, thread_id, ..
        } => (folder.display().to_string(), job, thread_id.clone()),
        TurnExec::Bot {
            folder,
            unattended,
            thread_id,
            ..
        } => (
            folder
                .as_ref()
                .map(|path| path.display().to_string())
                .unwrap_or_default(),
            *unattended,
            thread_id.clone(),
        ),
        TurnExec::Chief {
            folder,
            unattended,
            thread_id,
            ..
        } => (
            folder
                .as_ref()
                .map(|path| path.display().to_string())
                .unwrap_or_default(),
            *unattended,
            thread_id.clone(),
        ),
    }
}

pub(super) fn source_name(source: &TurnSource) -> String {
    match source {
        TurnSource::Agent { .. } => "agent".to_string(),
        TurnSource::Bot { .. } => "bot".to_string(),
        TurnSource::Chief { .. } => "chief".to_string(),
    }
}

pub(super) fn emit_notes(hub: &Hub, source: &TurnSource, notes: &[mancer_lua::HookNote]) {
    for note in notes {
        hub.send_event(ServerNotice::Error {
            source: Some(source.clone()),
            message: cap(&note.message),
        });
    }
}

pub(super) fn emit_update(hub: &Hub, source: &TurnSource, effect: &UpdateEffect) {
    emit_notes(hub, source, &effect.notes);
}

pub(in super::super) async fn open_job_thread_async(
    brain: &Brain,
    folder: &Path,
) -> Result<String, String> {
    match brain {
        Brain::Acp { handle, .. } => handle
            .open_async(None, folder)
            .await
            .map(|opened| opened.id)
            .map_err(|error| error.to_string()),
        Brain::Harn(session) => session
            .ensure_thread()
            .await
            .map_err(|error| error.to_string()),
    }
}

pub(in super::super) fn note_answer(
    jobs: &JobHost,
    hub: &Hub,
    source: &TurnSource,
    run: u64,
    body: &str,
) {
    if let Err(error) = jobs.answer(run, body) {
        hub.send_event(ServerNotice::Error {
            source: Some(source.clone()),
            message: cap(&error),
        });
    }
}

pub(super) const MAX_PLACED_CHANGES: usize = 32;

/// Keep a change whose path stays inside `folder`.
///
/// An absolute path must sit under `folder`. A `..` segment is dropped.
pub(in super::super) fn placed_changes(folder: &Path, changes: &[FileChange]) -> Vec<FileChange> {
    changes
        .iter()
        .filter_map(|change| place_one(folder, change))
        .take(MAX_PLACED_CHANGES)
        .collect()
}

pub(super) fn place_one(folder: &Path, change: &FileChange) -> Option<FileChange> {
    let path = workspace_relative(folder, &change.path)?;
    if path.is_empty() || !valid_workspace_path(&path) {
        return None;
    }
    Some(FileChange {
        path,
        diff: clip_diff(&change.diff),
    })
}

pub(super) fn workspace_relative(folder: &Path, raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() || raw.contains(['\0', '\n', '\r']) {
        return None;
    }
    let path = Path::new(raw);
    let relative = if path.is_absolute() {
        let folder = lexical_normal(folder);
        let file = lexical_normal(path);
        file.strip_prefix(&folder).ok()?.to_path_buf()
    } else {
        lexical_normal(path)
    };
    let text = relative_text(&relative);
    if text.is_empty() { None } else { Some(text) }
}

pub(super) fn relative_text(path: &Path) -> String {
    path.components()
        .filter(|component| !matches!(component, Component::RootDir | Component::Prefix(_)))
        .map(|component| component.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

pub(super) fn lexical_normal(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => match out.components().next_back() {
                Some(Component::Normal(_)) => {
                    out.pop();
                }
                Some(Component::ParentDir) | None => out.push(".."),
                Some(Component::RootDir) | Some(Component::Prefix(_)) | Some(Component::CurDir) => {
                }
            },
            other => out.push(other.as_os_str()),
        }
    }
    out
}

pub(super) fn clip_diff(text: &str) -> String {
    text.chars().take(MAX_LOG_TEXT).collect()
}
