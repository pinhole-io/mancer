//! Thread, model, path, and agent configuration calls across `Agent`, `Bot`, and `Chief`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mancer_protocol::{
    CODE_PARAMS, CODE_TURN, DeletedThread, OpenTarget, OpenedThread, PathList, SessionId,
    ThreadList, ThreadRow, TurnSource,
};

use crate::agents::{self, AgentView, Brain, Roster};
use crate::bots::BotHost;
use crate::chief::ChiefHost;

use super::hub::{ConnId, Hub, lock};

#[derive(Clone, Debug)]
pub(super) enum DeskCall {
    Threads,
    Open {
        target: OpenTarget,
        folder: Option<String>,
        workspace: Option<mancer_protocol::WorkspacePlan>,
    },
    Models {
        target: TurnSource,
    },
    Model {
        target: TurnSource,
        model: String,
    },
    Thinking {
        target: TurnSource,
        level: String,
    },
    Paths {
        folder: String,
        query: String,
    },
    Delete {
        target: TurnSource,
    },
    Clear {
        target: TurnSource,
    },
}

impl DeskCall {
    pub(super) fn sets_open_agent(&self) -> bool {
        matches!(self, DeskCall::Open { .. })
    }

    pub(super) fn blocked_target(&self) -> Option<&TurnSource> {
        match self {
            Self::Model { target, .. }
            | Self::Thinking { target, .. }
            | Self::Delete { target }
            | Self::Clear { target } => Some(target),
            Self::Threads | Self::Open { .. } | Self::Models { .. } | Self::Paths { .. } => None,
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn desk(
    hub: &Arc<Hub>,
    conn_id: ConnId,
    id: u64,
    session: &SessionId,
    roster: &Arc<Mutex<Roster>>,
    bots: &Arc<BotHost>,
    chief: &Arc<ChiefHost>,
    call: DeskCall,
) {
    if let Err((code, message)) = hub.check_session(conn_id, session) {
        hub.send_error(conn_id, Some(id), code, message);
        return;
    }
    if let Some(target) = call.blocked_target()
        && hub.is_source_busy(target)
    {
        hub.send_error(conn_id, Some(id), CODE_TURN, "a turn is already running");
        return;
    }
    let open_seq = if call.sets_open_agent() {
        Some(hub.begin_open())
    } else {
        None
    };
    let worker = Arc::clone(hub);
    let roster = Arc::clone(roster);
    let bots = Arc::clone(bots);
    let chief = Arc::clone(chief);
    tokio::spawn(async move {
        let result = run_desk_call(&worker, &roster, &bots, &chief, call, open_seq).await;
        match result {
            Ok(value) => worker.send_result(conn_id, id, &value),
            Err(message) => worker.send_error(conn_id, Some(id), CODE_TURN, &message),
        }
    });
}

pub(super) async fn run_desk_call(
    hub: &Arc<Hub>,
    roster: &Arc<Mutex<Roster>>,
    bots: &Arc<BotHost>,
    chief: &Arc<ChiefHost>,
    call: DeskCall,
    open_seq: Option<u64>,
) -> Result<serde_json::Value, String> {
    wait_boot_async(roster).await;

    match call {
        DeskCall::Threads => {
            merged_threads_async(roster, &hub.titles, Some(chief), Some(bots), |source| {
                hub.is_source_busy(source)
            })
        }
        DeskCall::Open {
            target,
            folder,
            workspace,
        } => match target {
            OpenTarget::Agent { agent, thread_id } => {
                let (name, id, folder_path, mut value) = open_agent_thread_async(
                    roster,
                    &hub.project,
                    agent.as_deref(),
                    thread_id.as_deref(),
                    folder.as_deref(),
                    workspace.as_ref(),
                )
                .await?;
                follow_slash_commands(hub, roster, &name, &id);
                if let Some(seq) = open_seq {
                    if hub.any_turn_busy() {
                        crate::titles::use_saved(&hub.titles, &name, &id, &mut value);
                    } else {
                        crate::titles::apply_async(&hub.titles, &name, &id, &mut value).await;
                    }
                    hub.finish_open(seq, name, id, folder_path);
                }
                Ok(value)
            }
            OpenTarget::Bot { bot_id, thread_id } => {
                let opened = bots
                    .open_thread(&bot_id, thread_id.as_deref(), folder.as_deref())
                    .await?;
                serde_json::to_value(&opened).map_err(|err| err.to_string())
            }
            OpenTarget::Chief { thread_id } => {
                let opened = chief
                    .open_thread_with_catalog(thread_id.as_deref(), folder.as_deref())
                    .await;
                serde_json::to_value(&opened).map_err(|err| err.to_string())
            }
        },
        DeskCall::Delete { target } => match target {
            TurnSource::Agent { agent, thread_id } => {
                delete_agent_thread_async(hub, roster, Some(&agent), &thread_id).await
            }
            TurnSource::Bot { bot_id, thread_id } => {
                let out: DeletedThread = bots.delete_thread(&bot_id, &thread_id);
                serde_json::to_value(&out).map_err(|err| err.to_string())
            }
            TurnSource::Chief { thread_id } => {
                let out: DeletedThread = chief.delete_thread(&thread_id);
                serde_json::to_value(&out).map_err(|err| err.to_string())
            }
        },
        DeskCall::Clear { target } => match target {
            TurnSource::Agent { agent, thread_id } => {
                clear_agent_thread_async(hub, roster, Some(&agent), &thread_id).await
            }
            TurnSource::Bot { bot_id, thread_id } => {
                let opened = bots.clear_thread(&bot_id, &thread_id).await?;
                serde_json::to_value(&opened).map_err(|err| err.to_string())
            }
            TurnSource::Chief { thread_id } => {
                let opened = chief.clear_thread(&thread_id);
                serde_json::to_value(&opened).map_err(|err| err.to_string())
            }
        },
        DeskCall::Models { target } => match target {
            TurnSource::Agent { agent, thread_id } => {
                let (_, brain, _) = lock(roster).thread_brain(Some(&agent), &thread_id)?;
                agent_models_value(&brain).await
            }
            TurnSource::Bot { bot_id, .. } => {
                let list = bots.models(&bot_id).await?;
                serde_json::to_value(&list).map_err(|err| err.to_string())
            }
            TurnSource::Chief { .. } => {
                let list = chief.models().await?;
                serde_json::to_value(&list).map_err(|err| err.to_string())
            }
        },
        DeskCall::Model { target, model } => match target {
            TurnSource::Agent { agent, thread_id } => {
                let (_, brain, _) = lock(roster).thread_brain(Some(&agent), &thread_id)?;
                let value = agent_set_model_value(&brain, &model).await?;
                if let Brain::Harn(session) = &*brain
                    && let Ok(view) = session.open_thread(Some(&thread_id)).await
                    && let Some(usage) = view.usage
                {
                    hub.send_event(mancer_protocol::ServerNotice::Usage {
                        source: TurnSource::Agent { agent, thread_id },
                        used: usage.used,
                        size: usage.size,
                        prompt: usage.prompt,
                        cached: usage.cached,
                    });
                }
                Ok(value)
            }
            TurnSource::Bot { bot_id, .. } => {
                let list = bots.set_model(&bot_id, &model).await?;
                serde_json::to_value(&list).map_err(|err| err.to_string())
            }
            TurnSource::Chief { .. } => {
                let list = chief.set_model(&model).await;
                serde_json::to_value(&list).map_err(|err| err.to_string())
            }
        },
        DeskCall::Thinking { target, level } => match target {
            TurnSource::Agent { agent, thread_id } => {
                let (_, brain, _) = lock(roster).thread_brain(Some(&agent), &thread_id)?;
                agent_set_thinking_value(&brain, &level).await
            }
            TurnSource::Bot { bot_id, .. } => {
                bots.set_thinking(&bot_id, &level).await?;
                Ok(serde_json::json!({}))
            }
            TurnSource::Chief { .. } => {
                chief.set_thinking(&level);
                Ok(serde_json::json!({}))
            }
        },
        DeskCall::Paths { folder, query } => {
            let root = PathBuf::from(&folder);
            let paths = tokio::task::spawn_blocking(move || project_paths(&root, &query))
                .await
                .map_err(|_| "the path search stopped".to_string())?;
            let list = PathList { paths };
            serde_json::to_value(&list).map_err(|err| err.to_string())
        }
    }
}

pub(super) async fn wait_boot_async(roster: &Arc<Mutex<Roster>>) {
    let r = Arc::clone(roster);
    let _ = tokio::task::spawn_blocking(move || agents::wait_boot(&r)).await;
}

pub(super) fn merged_threads_async(
    roster: &Mutex<Roster>,
    titles: &crate::titles::Titles,
    chief: Option<&ChiefHost>,
    bots: Option<&BotHost>,
    busy: impl Fn(&TurnSource) -> bool,
) -> Result<serde_json::Value, String> {
    let (live, saved) = {
        let roster = lock(roster);
        (roster.thread_rows(), roster.saved_rows())
    };
    let mut rows = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for listed in live.into_iter().chain(saved) {
        let key = (listed.name.clone(), listed.id.clone());
        if !seen.insert(key) {
            continue;
        }
        let title = titles
            .get(&listed.name, &listed.id)
            .unwrap_or_else(|| shown_preview(&listed.preview));
        rows.push(ThreadRow {
            target: TurnSource::Agent {
                agent: listed.name,
                thread_id: listed.id,
            },
            title,
            updated_at: listed.updated_at,
            folder: (!listed.folder.is_empty()).then_some(listed.folder),
            busy: false,
        });
    }
    if let Some(chief) = chief {
        rows.extend(chief.thread_rows());
    }
    if let Some(bots) = bots {
        rows.extend(bots.thread_rows());
    }
    for row in &mut rows {
        row.busy = busy(&row.target);
    }
    rows.sort_by(|left, right| right.updated_at.cmp(&left.updated_at));
    let list = ThreadList { threads: rows };
    serde_json::to_value(&list).map_err(|error| error.to_string())
}

pub(super) async fn open_agent_thread_async(
    roster: &Mutex<Roster>,
    project: &Path,
    agent: Option<&str>,
    thread_id: Option<&str>,
    folder: Option<&str>,
    workspace: Option<&mancer_protocol::WorkspacePlan>,
) -> Result<(String, String, PathBuf, serde_json::Value), String> {
    let name = lock(roster).pick(agent)?;
    let spec = lock(roster).spec_of(&name);
    let default_folder = if folder.is_none() && thread_id.is_none() {
        spec.default_folder.clone()
    } else {
        None
    };
    let folder = folder.or(default_folder.as_deref());
    let path = open_folder(project, thread_id, folder)?;
    let planned = {
        let path = path.clone();
        let thread_id = thread_id.map(str::to_string);
        let workspace = workspace.cloned();
        tokio::task::spawn_blocking(move || {
            crate::review::folder_for_thread_plan(thread_id.as_deref(), &path, workspace.as_ref())
        })
        .await
        .map_err(|_| "the worktree call stopped".to_string())??
    };
    let path = planned.folder.clone();
    let attached = match agents::attach(roster, &name, thread_id, &path).await {
        Ok(attached) => attached,
        Err(message) => {
            abandon_fresh(&planned);
            return Err(message);
        }
    };
    match attached {
        agents::Attach::Resume(live) => {
            let folder_path = if live.folder.is_empty() {
                path
            } else {
                PathBuf::from(&live.folder)
            };
            let id = live.id.clone();
            let mut value = resume_value_async(&name, &live).await;
            apply_log(roster, &name, &id, &mut value);
            Ok((name, id, folder_path, value))
        }
        agents::Attach::Fresh { brain } => {
            let created = match create_value_async(&brain, &name, &path).await {
                Ok(created) => created,
                Err(message) => {
                    agents::release_brain(brain).await;
                    abandon_fresh(&planned);
                    return Err(message);
                }
            };
            let (id, preview, updated, stored_folder, mut value) = created;
            if id.is_empty() {
                agents::release_brain(brain).await;
                abandon_fresh(&planned);
                return Err("the thread did not open".to_string());
            }
            let folder_path = stored_folder
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .unwrap_or(path);
            brain.set_thread_id(&id);
            if let Some(model) = spec.model.as_deref().filter(|model| !model.is_empty()) {
                let _ = agent_set_model_value(&brain, model).await;
            }
            if let Some(thinking) = spec.thinking.as_deref().filter(|level| !level.is_empty()) {
                let _ = agent_set_thinking_value(&brain, thinking).await;
            }
            if let Err(message) = agents::store_thread(
                roster,
                agents::ThreadWrite {
                    name: &name,
                    id: &id,
                    brain,
                    preview: &preview,
                    updated_at: &updated,
                    folder: &folder_path,
                    lines: &[],
                },
            ) {
                abandon_fresh(&planned);
                return Err(message);
            }
            apply_log(roster, &name, &id, &mut value);
            bind_workspace(roster, &name, &id, &planned);
            Ok((name, id, folder_path, value))
        }
        agents::Attach::Restore { brain, stored } => {
            let restored = restore_value_async(&brain, &name, &stored).await;
            let (id, preview, updated, lines, mut value) = match restored {
                Ok(opened) => opened,
                Err(message) => {
                    agents::release_brain(brain).await;
                    return Err(message);
                }
            };
            if id.is_empty() {
                agents::release_brain(brain).await;
                return Err("the thread did not open".to_string());
            }
            if id != stored.id {
                let _ = agents::take_thread(roster, &name, &stored.id);
            }
            let folder_path = if stored.folder.is_empty() {
                path
            } else {
                PathBuf::from(&stored.folder)
            };
            brain.set_thread_id(&id);
            agents::store_thread(
                roster,
                agents::ThreadWrite {
                    name: &name,
                    id: &id,
                    brain,
                    preview: &preview,
                    updated_at: &updated,
                    folder: &folder_path,
                    lines: &lines,
                },
            )?;
            apply_log(roster, &name, &id, &mut value);
            Ok((name, id, folder_path, value))
        }
    }
}

fn bind_workspace(
    _roster: &Mutex<Roster>,
    name: &str,
    id: &str,
    planned: &crate::review::FreshCheckout,
) {
    let Some(repo) = planned.repo.as_deref() else {
        return;
    };
    if let Some(plan) = planned.pending.as_ref() {
        crate::worktree::note_pending(name, id, repo, plan);
        return;
    }
    if !planned.review_id.is_empty() {
        crate::worktree::remember_thread(&planned.review_id, name, id);
    }
}

fn abandon_fresh(planned: &crate::review::FreshCheckout) {
    if !planned.created {
        return;
    }
    let Some(repo) = planned.repo.as_deref() else {
        return;
    };
    let _ = crate::review::abandon(repo, &planned.review_id);
}

fn apply_log(roster: &Mutex<Roster>, agent: &str, id: &str, value: &mut serde_json::Value) {
    let seed: Vec<mancer_protocol::TranscriptLine> = value
        .get("lines")
        .cloned()
        .and_then(|raw| serde_json::from_value(raw).ok())
        .unwrap_or_default();
    let log = agents::logs(roster);
    let _ = log.seed(agent, id, &seed);
    let Ok(view) = log.tail(agent, id, mancer_protocol::MAX_LOG_PAGE) else {
        return;
    };
    if view.records.is_empty() {
        return;
    }
    let records = shown_records(&view.records);
    let Some(obj) = value.as_object_mut() else {
        return;
    };
    if let Ok(lines) = serde_json::to_value(&view.lines) {
        obj.insert("lines".to_string(), lines);
    }
    if let Ok(records) = serde_json::to_value(&records) {
        obj.insert("records".to_string(), records);
    }
    obj.insert("log_seq".to_string(), serde_json::json!(view.head));
}

async fn delete_agent_thread_async(
    hub: &Hub,
    roster: &Arc<Mutex<Roster>>,
    agent: Option<&str>,
    thread_id: &str,
) -> Result<serde_json::Value, String> {
    let name = lock(roster).pick(agent)?;
    if let Some(brain) = agents::take_thread(roster, &name, thread_id)? {
        match brain.as_ref() {
            Brain::Acp { handle, .. } => {
                let h = handle.clone();
                let tid = thread_id.to_string();
                let _ = tokio::task::spawn_blocking(move || h.delete(&tid)).await;
            }
            Brain::Harn(session) => {
                let _ = session.delete_thread(thread_id).await;
            }
        }
        agents::release_brain(brain).await;
    }
    hub.clear_open_thread(&name, thread_id);
    let agent = name.clone();
    let thread = thread_id.to_string();
    let _ = tokio::task::spawn_blocking(move || crate::worktree::note_thread_gone(&agent, &thread))
        .await;
    Ok(serde_json::json!({ "opened": null }))
}

async fn clear_agent_thread_async(
    hub: &Hub,
    roster: &Arc<Mutex<Roster>>,
    agent: Option<&str>,
    thread_id: &str,
) -> Result<serde_json::Value, String> {
    let name = lock(roster).pick(agent)?;
    let saved = lock(roster).saved_thread(&name, thread_id);
    let folder = saved
        .as_ref()
        .map(|row| row.folder.clone())
        .filter(|folder| !folder.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            lock(roster)
                .thread_brain(Some(&name), thread_id)
                .ok()
                .map(|(_, _, folder)| folder)
        })
        .unwrap_or_else(|| hub.project.clone());
    let taken = agents::take_thread(roster, &name, thread_id)?;
    let owned = taken.is_some();
    let brain = match taken {
        Some(brain) => brain,
        None => match agents::start_fresh(roster, Some(&name), &folder).await {
            Ok((_, brain)) => brain,
            Err(message) => {
                if let Some(saved) = saved {
                    agents::remember_saved(roster, saved);
                }
                return Err(message);
            }
        },
    };
    match replace_with_empty(&brain, &name, &folder, thread_id).await {
        Ok((id, preview, updated, value)) => {
            brain.set_thread_id(&id);
            if let Err(message) = agents::store_thread(
                roster,
                agents::ThreadWrite {
                    name: &name,
                    id: &id,
                    brain: Arc::clone(&brain),
                    preview: &preview,
                    updated_at: &updated,
                    folder: &folder,
                    lines: &[],
                },
            ) {
                if owned {
                    let _ = agents::store_thread(
                        roster,
                        agents::ThreadWrite {
                            name: &name,
                            id: thread_id,
                            brain,
                            preview: saved.as_ref().map(|row| row.preview.as_str()).unwrap_or(""),
                            updated_at: saved
                                .as_ref()
                                .map(|row| row.updated_at.as_str())
                                .unwrap_or(""),
                            folder: &folder,
                            lines: saved
                                .as_ref()
                                .map(|row| row.lines.as_slice())
                                .unwrap_or(&[]),
                        },
                    );
                } else {
                    agents::release_brain(brain).await;
                    if let Some(saved) = saved {
                        agents::remember_saved(roster, saved);
                    }
                }
                return Err(message);
            }
            hub.replace_open_thread(&name, thread_id, &id, &folder);
            Ok(value)
        }
        Err(message) => {
            if owned {
                let _ = agents::store_thread(
                    roster,
                    agents::ThreadWrite {
                        name: &name,
                        id: thread_id,
                        brain,
                        preview: saved.as_ref().map(|row| row.preview.as_str()).unwrap_or(""),
                        updated_at: saved
                            .as_ref()
                            .map(|row| row.updated_at.as_str())
                            .unwrap_or(""),
                        folder: &folder,
                        lines: saved
                            .as_ref()
                            .map(|row| row.lines.as_slice())
                            .unwrap_or(&[]),
                    },
                );
            } else {
                agents::release_brain(brain).await;
                if let Some(saved) = saved {
                    agents::remember_saved(roster, saved);
                }
            }
            Err(message)
        }
    }
}

async fn replace_with_empty(
    brain: &Brain,
    name: &str,
    folder: &Path,
    old_id: &str,
) -> Result<(String, String, String, serde_json::Value), String> {
    match brain {
        Brain::Acp { handle, .. } => {
            let deleting = handle.clone();
            let previous = old_id.to_string();
            let _ = tokio::task::spawn_blocking(move || deleting.delete(&previous)).await;
            let (id, preview, updated, _, value) = create_value_async(brain, name, folder).await?;
            Ok((id, preview, updated, value))
        }
        Brain::Harn(session) => {
            let replaced = session.delete_thread(old_id).await.ok().flatten();
            let view = match replaced {
                Some(view) if view.id != old_id && view.lines.is_empty() => view,
                _ => session
                    .open_thread(None)
                    .await
                    .map_err(|error| error.to_string())?,
            };
            let (model, thinking, models, levels) = model_fields_async(brain).await;
            let lines = map_harn_lines(&view.lines);
            let value = serde_json::to_value(resume_opened(
                ResumeParts {
                    name,
                    id: &view.id,
                    folder: &folder.display().to_string(),
                    preview: &view.preview,
                    updated_at: &view.updated_at,
                    model: &model,
                    thinking: &thinking,
                    models: &models,
                    levels: &levels,
                    usage: view.usage.map(map_harn_usage),
                },
                lines,
                Vec::new(),
                Vec::new(),
                "",
                "",
            ))
            .unwrap_or_else(|_| serde_json::json!({}));
            Ok((view.id, view.preview, view.updated_at, value))
        }
    }
}

async fn restore_value_async(
    brain: &Brain,
    name: &str,
    stored: &agents::StoredThread,
) -> Result<
    (
        String,
        String,
        String,
        Vec<mancer_protocol::TranscriptLine>,
        serde_json::Value,
    ),
    String,
> {
    let folder = if stored.folder.is_empty() {
        PathBuf::from(".")
    } else {
        PathBuf::from(&stored.folder)
    };
    let (id, preview, updated_at, lines, commands, plan, plan_title, plan_body, usage) = match brain
    {
        Brain::Acp { handle, .. } => {
            let opened = handle
                .open_async(Some(&stored.id), &folder)
                .await
                .map_err(|error| error.to_string())?;
            let loaded = map_acp_lines(&opened.lines);
            let lines = if loaded.is_empty() {
                stored.lines.clone()
            } else {
                loaded
            };
            let preview = if opened.preview.is_empty() {
                stored.preview.clone()
            } else {
                opened.preview
            };
            let updated_at = if opened.updated_at.is_empty() {
                stored.updated_at.clone()
            } else {
                opened.updated_at
            };
            (
                opened.id,
                preview,
                updated_at,
                lines,
                slash_commands(&opened.commands),
                opened.plan,
                opened.plan_title,
                opened.plan_body,
                opened.usage,
            )
        }
        Brain::Harn(session) => {
            let view = session
                .open_thread(Some(&stored.id))
                .await
                .map_err(|error| error.to_string())?;
            let loaded = map_harn_lines(&view.lines);
            let lines = if loaded.is_empty() {
                stored.lines.clone()
            } else {
                loaded
            };
            let preview = if view.preview.is_empty() {
                stored.preview.clone()
            } else {
                view.preview
            };
            let updated_at = if view.updated_at.is_empty() {
                stored.updated_at.clone()
            } else {
                view.updated_at
            };
            (
                view.id,
                preview,
                updated_at,
                lines,
                Vec::new(),
                Vec::new(),
                String::new(),
                String::new(),
                view.usage.map(map_harn_usage),
            )
        }
    };
    let (model, thinking, models, levels) = model_fields_async(brain).await;
    let value = serde_json::to_value(resume_opened(
        ResumeParts {
            name,
            id: &id,
            folder: &stored.folder,
            preview: &preview,
            updated_at: &updated_at,
            model: &model,
            thinking: &thinking,
            models: &models,
            levels: &levels,
            usage,
        },
        lines.clone(),
        commands,
        plan,
        &plan_title,
        &plan_body,
    ))
    .unwrap_or_else(|_| serde_json::json!({}));
    Ok((id, preview, updated_at, lines, value))
}

fn map_acp_lines(lines: &[mancer_acp::AcpLine]) -> Vec<mancer_protocol::TranscriptLine> {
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

async fn resume_value_async(name: &str, live: &agents::LiveRef) -> serde_json::Value {
    let (model, thinking, models, levels) = model_fields_async(&live.brain).await;
    let (preview, updated_at, lines, usage) = transcript_for_resume(live).await;
    let commands = match &*live.brain {
        Brain::Acp { handle, .. } => slash_commands(&handle.commands()),
        Brain::Harn(_) => Vec::new(),
    };
    serde_json::to_value(resume_opened(
        ResumeParts {
            name,
            id: &live.id,
            folder: &live.folder,
            preview: &preview,
            updated_at: &updated_at,
            model: &model,
            thinking: &thinking,
            models: &models,
            levels: &levels,
            usage,
        },
        lines,
        commands,
        Vec::new(),
        "",
        "",
    ))
    .unwrap_or_else(|_| serde_json::json!({}))
}

async fn transcript_for_resume(
    live: &agents::LiveRef,
) -> (
    String,
    String,
    Vec<mancer_protocol::TranscriptLine>,
    Option<mancer_protocol::ContextUsage>,
) {
    match &*live.brain {
        Brain::Harn(session) => match session.open_thread(Some(&live.id)).await {
            Ok(view) => {
                let preview = if live.preview.is_empty() {
                    view.preview
                } else {
                    live.preview.clone()
                };
                let updated_at = if live.updated_at.is_empty() {
                    view.updated_at
                } else {
                    live.updated_at.clone()
                };
                (
                    preview,
                    updated_at,
                    map_harn_lines(&view.lines),
                    view.usage.map(map_harn_usage),
                )
            }
            Err(_) => (
                live.preview.clone(),
                live.updated_at.clone(),
                Vec::new(),
                None,
            ),
        },
        Brain::Acp { .. } => (
            live.preview.clone(),
            live.updated_at.clone(),
            live.lines.clone(),
            None,
        ),
    }
}

fn map_harn_usage(usage: harn::runtime::ContextUsage) -> mancer_protocol::ContextUsage {
    mancer_protocol::ContextUsage {
        used: usage.used,
        size: usage.size,
        prompt: usage.prompt,
        cached: usage.cached,
    }
}

fn map_harn_lines(lines: &[harn::runtime::ThreadLine]) -> Vec<mancer_protocol::TranscriptLine> {
    lines
        .iter()
        .filter_map(|line| {
            let role = match line.kind {
                harn::runtime::LineKind::User => mancer_protocol::LineRole::User,
                harn::runtime::LineKind::Assistant => mancer_protocol::LineRole::Assistant,
                harn::runtime::LineKind::Thinking => mancer_protocol::LineRole::Thinking,
                harn::runtime::LineKind::Tool => mancer_protocol::LineRole::Tool,
            };
            let text = shown_line(role, &line.text);
            if role == mancer_protocol::LineRole::User && text.is_empty() {
                return None;
            }
            Some(mancer_protocol::TranscriptLine { role, text })
        })
        .collect()
}

/// A user line is the typed text. A memory block or a system block stays off the desk.
fn shown_line(role: mancer_protocol::LineRole, text: &str) -> String {
    if role == mancer_protocol::LineRole::User {
        mancer_protocol::visible_user_text(text)
    } else {
        text.to_string()
    }
}

fn shown_records(records: &[mancer_protocol::LogRecord]) -> Vec<mancer_protocol::LogRecord> {
    records
        .iter()
        .map(|record| {
            let mut record = record.clone();
            if record.kind == mancer_protocol::LogKind::User {
                record.text = mancer_protocol::visible_user_text(&record.text);
            }
            record
        })
        .collect()
}

struct ResumeParts<'a> {
    name: &'a str,
    id: &'a str,
    folder: &'a str,
    preview: &'a str,
    updated_at: &'a str,
    model: &'a str,
    thinking: &'a str,
    models: &'a [String],
    levels: &'a [String],
    usage: Option<mancer_protocol::ContextUsage>,
}

fn follow_slash_commands(hub: &Arc<Hub>, roster: &Mutex<Roster>, name: &str, id: &str) {
    let brain = {
        let roster = lock(roster);
        let Ok((_, brain, _)) = roster.thread_brain(Some(name), id) else {
            return;
        };
        brain
    };
    let Brain::Acp {
        handle,
        thread_slot,
    } = &*brain
    else {
        return;
    };
    let hub = Arc::clone(hub);
    let name = name.to_string();
    let thread_slot = Arc::clone(thread_slot);
    handle.watch_commands(move |commands| {
        if commands.is_empty() {
            return;
        }
        let id = thread_slot
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone();
        if id.is_empty() {
            return;
        }
        hub.send_event(mancer_protocol::ServerNotice::Commands {
            source: TurnSource::Agent {
                agent: name.clone(),
                thread_id: id,
            },
            commands: slash_commands(&commands),
        });
    });
}

fn slash_commands(commands: &[mancer_acp::AcpCommand]) -> Vec<mancer_protocol::SlashCommand> {
    commands
        .iter()
        .map(|command| mancer_protocol::SlashCommand {
            name: command.name.clone(),
            description: command.description.clone(),
            hint: command.hint.clone(),
        })
        .collect()
}

fn resume_opened(
    parts: ResumeParts<'_>,
    lines: Vec<mancer_protocol::TranscriptLine>,
    commands: Vec<mancer_protocol::SlashCommand>,
    plan: Vec<mancer_protocol::PlanStep>,
    plan_title: &str,
    plan_body: &str,
) -> OpenedThread {
    OpenedThread {
        target: TurnSource::Agent {
            agent: parts.name.to_string(),
            thread_id: parts.id.to_string(),
        },
        folder: (!parts.folder.is_empty()).then(|| parts.folder.to_string()),
        title: shown_preview(parts.preview),
        updated_at: parts.updated_at.to_string(),
        model: parts.model.to_string(),
        thinking: parts.thinking.to_string(),
        levels: parts.levels.to_vec(),
        models: parts.models.to_vec(),
        lines,
        commands,
        plan: mancer_protocol::PlanStep::bound(plan),
        plan_title: mancer_protocol::clip_plan_text(plan_title, mancer_protocol::MAX_PLAN_TITLE),
        plan_body: mancer_protocol::clip_plan_text(plan_body, mancer_protocol::MAX_PLAN_BODY),
        usage: parts
            .usage
            .or_else(|| crate::models::context_usage(parts.model, 0)),
        records: Vec::new(),
        log_seq: 0,
    }
}

async fn create_value_async(
    brain: &Brain,
    name: &str,
    folder: &Path,
) -> Result<(String, String, String, Option<String>, serde_json::Value), String> {
    match brain {
        Brain::Acp { handle, .. } => {
            let opened = handle
                .open_async(None, folder)
                .await
                .map_err(|error| error.to_string())?;
            let id = opened.id.clone();
            let preview = opened.preview.clone();
            let updated = opened.updated_at.clone();
            let stored_folder = (!opened.folder.is_empty()).then(|| opened.folder.clone());
            let val = acp_opened_json(&opened, name, folder);
            Ok((id, preview, updated, stored_folder, val))
        }
        Brain::Harn(session) => {
            let id = session
                .ensure_thread()
                .await
                .map_err(|error| error.to_string())?;
            let (model, thinking, models, levels) = model_fields_async(brain).await;
            let folder_str = folder.display().to_string();
            let usage = crate::models::context_usage(&model, 0);
            let thread = OpenedThread {
                target: TurnSource::Agent {
                    agent: name.to_string(),
                    thread_id: id.clone(),
                },
                folder: Some(folder_str.clone()),
                title: String::new(),
                updated_at: String::new(),
                model,
                thinking,
                levels,
                models,
                lines: Vec::new(),
                commands: Vec::new(),
                plan: Vec::new(),
                plan_title: String::new(),
                plan_body: String::new(),
                usage,
                records: Vec::new(),
                log_seq: 0,
            };
            let val = serde_json::to_value(&thread).unwrap_or_else(|_| serde_json::json!({}));
            Ok((id, String::new(), String::new(), Some(folder_str), val))
        }
    }
}

async fn model_fields_async(brain: &Brain) -> (String, String, Vec<String>, Vec<String>) {
    match brain {
        Brain::Acp { handle, .. } => match handle.models_async().await {
            Ok(list) => (list.current, list.thinking, list.models, list.levels),
            Err(_) => (String::new(), String::new(), Vec::new(), Vec::new()),
        },
        Brain::Harn(session) => match session.models().await {
            Ok(choices) => (
                choices.current,
                choices.thinking,
                choices.models,
                choices.levels,
            ),
            Err(_) => (String::new(), String::new(), Vec::new(), Vec::new()),
        },
    }
}

async fn agent_models_value(brain: &Brain) -> Result<serde_json::Value, String> {
    match brain {
        Brain::Acp { handle, .. } => {
            let list = handle
                .models_async()
                .await
                .map_err(|error| error.to_string())?;
            serde_json::to_value(crate::models::attach_catalog_levels(
                list.current,
                list.thinking,
                list.models,
                list.levels,
            ))
            .map_err(|err| err.to_string())
        }
        Brain::Harn(session) => {
            let choices = session.models().await.map_err(|error| error.to_string())?;
            serde_json::to_value(crate::models::attach_catalog_levels(
                choices.current,
                choices.thinking,
                choices.models,
                choices.levels,
            ))
            .map_err(|err| err.to_string())
        }
    }
}

async fn agent_set_model_value(brain: &Brain, model: &str) -> Result<serde_json::Value, String> {
    match brain {
        Brain::Acp { handle, .. } => {
            let h = handle.clone();
            let m = model.to_string();
            let list = tokio::task::spawn_blocking(move || h.set_model(&m))
                .await
                .map_err(|_| "the model call stopped".to_string())?
                .map_err(|error| error.to_string())?;
            serde_json::to_value(crate::models::attach_catalog_levels(
                list.current,
                list.thinking,
                list.models,
                list.levels,
            ))
            .map_err(|err| err.to_string())
        }
        Brain::Harn(session) => {
            let levels = session
                .set_model(model)
                .await
                .map_err(|error| error.to_string())?;
            let choices = session.models().await.map_err(|error| error.to_string())?;
            serde_json::to_value(crate::models::attach_catalog_levels(
                choices.current,
                choices.thinking,
                choices.models,
                levels,
            ))
            .map_err(|err| err.to_string())
        }
    }
}

async fn agent_set_thinking_value(brain: &Brain, level: &str) -> Result<serde_json::Value, String> {
    match brain {
        Brain::Acp { handle, .. } => {
            let h = handle.clone();
            let lvl = level.to_string();
            tokio::task::spawn_blocking(move || h.set_thinking(&lvl))
                .await
                .map_err(|_| "the thinking call stopped".to_string())?
                .map_err(|error| error.to_string())?;
            Ok(serde_json::json!({}))
        }
        Brain::Harn(session) => {
            session
                .set_thinking(level)
                .await
                .map_err(|error| error.to_string())?;
            Ok(serde_json::json!({}))
        }
    }
}

pub(super) fn acp_opened_json(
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

pub(super) fn line_role(role: &str) -> Option<mancer_protocol::LineRole> {
    match role {
        "user" => Some(mancer_protocol::LineRole::User),
        "assistant" => Some(mancer_protocol::LineRole::Assistant),
        "thinking" => Some(mancer_protocol::LineRole::Thinking),
        "tool" => Some(mancer_protocol::LineRole::Tool),
        _ => None,
    }
}

pub(super) fn open_folder(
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

pub(super) fn project_paths(root: &Path, query: &str) -> Vec<String> {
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

pub(super) fn walk_paths(root: &Path, scan: usize) -> Vec<String> {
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

static PATH_WALK: AtomicBool = AtomicBool::new(false);

pub(super) struct PathCache {
    pub(super) root: PathBuf,
    pub(super) paths: Vec<String>,
    pub(super) at: Instant,
}

pub(super) fn path_cache() -> &'static Mutex<Option<PathCache>> {
    static CACHE: Mutex<Option<PathCache>> = Mutex::new(None);
    &CACHE
}

pub(super) fn cached_paths(root: &Path) -> Option<Vec<String>> {
    let cache = lock(path_cache());
    let cache = cache.as_ref()?;
    if cache.root == root && cache.at.elapsed() < Duration::from_secs(5) {
        Some(cache.paths.clone())
    } else {
        None
    }
}

pub(super) fn store_paths(root: &Path, paths: &[String]) {
    *lock(path_cache()) = Some(PathCache {
        root: root.to_path_buf(),
        paths: paths.to_vec(),
        at: Instant::now(),
    });
}

pub(super) fn filter_paths(needle: &str, paths: &[String]) -> Vec<String> {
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

pub(super) fn config_get(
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

pub(super) fn config_set(
    hub: &Arc<Hub>,
    conn_id: ConnId,
    id: u64,
    session: &SessionId,
    roster: &Arc<Mutex<Roster>>,
    section: &str,
    agents: Vec<mancer_protocol::AgentConfig>,
) {
    if let Err((code, message)) = hub.check_session(conn_id, session) {
        hub.send_error(conn_id, Some(id), code, message);
        return;
    }
    if hub.any_turn_busy() {
        hub.send_error(conn_id, Some(id), CODE_TURN, "a turn is already running");
        return;
    }
    if section != "agents" {
        hub.send_error(conn_id, Some(id), CODE_PARAMS, "unknown section");
        return;
    }
    let specs = {
        let guard = lock(roster);
        agents
            .into_iter()
            .map(|agent| {
                let mut kept = guard.spec_of(&agent.name);
                kept.name = agent.name;
                kept.argv = agent.argv;
                kept
            })
            .collect::<Vec<_>>()
    };
    let roster = Arc::clone(roster);
    let worker = Arc::clone(hub);
    tokio::spawn(async move {
        let r_for_install = Arc::clone(&roster);
        let specs_for_install = specs.clone();
        let install_errors = tokio::task::spawn_blocking(move || {
            agents::install_missing(&r_for_install, &specs_for_install)
        })
        .await
        .unwrap_or_default();

        match agents::save(&roster, specs, install_errors).await {
            Ok(views) => {
                let from_cli = lock(&roster).is_from_cli();
                worker.send_result(conn_id, id, &agent_section_views(from_cli, &views));
            }
            Err(message) => worker.send_error(conn_id, Some(id), CODE_TURN, &message),
        }
    });
}

pub(super) fn agent_section(roster: &Roster) -> serde_json::Value {
    agent_section_views(roster.is_from_cli(), &roster.views())
}

pub(super) fn agent_section_views(from_cli: bool, views: &[AgentView]) -> serde_json::Value {
    let section = mancer_protocol::AgentSection {
        section: "agents".to_string(),
        from_cli,
        agents: views
            .iter()
            .map(|view| mancer_protocol::AgentConfig {
                name: view.name.clone(),
                argv: view.argv.clone(),
                state: view.state.clone(),
                error: view.error.clone(),
            })
            .collect(),
    };
    serde_json::to_value(&section).unwrap_or_else(|_| serde_json::json!({}))
}

pub(super) fn shown_preview(preview: &str) -> String {
    let preview = mancer_acp::strip_memory(&mancer_acp::strip_system(preview));
    if preview.is_empty() {
        "New thread".to_string()
    } else {
        preview
    }
}

#[cfg(test)]
mod tests {
    use harn::runtime::{LineKind, ThreadLine};
    use mancer_protocol::{LineRole, SlashCommand, TranscriptLine};

    use super::*;

    #[test]
    fn a_reopened_harn_user_line_hides_the_memory_block() {
        let stored = format!(
            "{}\n## Porque reference\n\nNick\n{}\n\nhi",
            mancer_protocol::MEMORY_OPEN,
            mancer_protocol::MEMORY_CLOSE,
        );
        let lines = map_harn_lines(&[ThreadLine {
            kind: LineKind::User,
            text: stored,
        }]);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].role, LineRole::User);
        assert_eq!(lines[0].text, "hi");
    }

    #[test]
    fn resume_opened_keeps_harn_lines_from_a_delegated_turn() {
        let lines = map_harn_lines(&[
            ThreadLine {
                kind: LineKind::User,
                text: "Hi What can I help you with?".to_string(),
            },
            ThreadLine {
                kind: LineKind::Thinking,
                text: "Reply to the greeting.".to_string(),
            },
            ThreadLine {
                kind: LineKind::Assistant,
                text: "Hi! What can I help you with?".to_string(),
            },
            ThreadLine {
                kind: LineKind::Tool,
                text: "sessions_list".to_string(),
            },
        ]);
        let models = ["openai:gpt-6-luna".to_string()];
        let levels = ["low".to_string()];
        let opened = resume_opened(
            ResumeParts {
                name: "harn",
                id: "18ed40ab850becdc4",
                folder: "/home/nick/Projects/root/projects",
                preview: "",
                updated_at: "2026-12-01T22:04:37Z",
                model: "openai:gpt-6-luna",
                thinking: "low",
                models: &models,
                levels: &levels,
                usage: Some(mancer_protocol::ContextUsage {
                    used: 12_345,
                    size: 128_000,
                    prompt: None,
                    cached: None,
                }),
            },
            lines,
            Vec::new(),
            Vec::new(),
            "",
            "",
        );
        assert_eq!(opened.title, "New thread");
        assert_eq!(
            opened.usage,
            Some(mancer_protocol::ContextUsage {
                used: 12_345,
                size: 128_000,
                prompt: None,
                cached: None,
            })
        );
        assert_eq!(opened.lines.len(), 4);
        assert_eq!(opened.lines[0].role, LineRole::User);
        assert_eq!(opened.lines[0].text, "Hi What can I help you with?");
        assert_eq!(opened.lines[1].role, LineRole::Thinking);
        assert_eq!(opened.lines[2].role, LineRole::Assistant);
        assert_eq!(opened.lines[2].text, "Hi! What can I help you with?");
        assert_eq!(opened.lines[3].role, LineRole::Tool);
    }

    #[test]
    fn resume_opened_keeps_cached_acp_lines() {
        let opened = resume_opened(
            ResumeParts {
                name: "cursor",
                id: "thread-1",
                folder: "/tmp/project",
                preview: "A Friendly Hello",
                updated_at: "2026-12-01T22:04:37Z",
                model: "gpt-6-luna",
                thinking: "low",
                models: &[],
                levels: &[],
                usage: None,
            },
            vec![
                TranscriptLine {
                    role: LineRole::User,
                    text: "hi".to_string(),
                },
                TranscriptLine {
                    role: LineRole::Assistant,
                    text: "Hello.".to_string(),
                },
            ],
            vec![SlashCommand {
                name: "compact".to_string(),
                description: "Summarize this conversation".to_string(),
                hint: String::new(),
            }],
            Vec::new(),
            "",
            "",
        );
        assert_eq!(opened.title, "A Friendly Hello");
        assert_eq!(opened.target.thread_id(), "thread-1");
        assert_eq!(opened.lines.len(), 2);
        assert_eq!(opened.lines[1].text, "Hello.");
        assert_eq!(opened.folder.as_deref(), Some("/tmp/project"));
        assert_eq!(opened.commands.len(), 1);
        assert_eq!(opened.commands[0].name, "compact");
        assert!(opened.usage.is_some_and(|u| u.used == 0 && u.size > 0));
    }
}
