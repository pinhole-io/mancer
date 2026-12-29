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

mod acp_path;
mod agent;
mod restore;
mod resume;

pub(super) use acp_path::{acp_opened_json, config_get, open_folder, project_paths};
#[cfg(test)]
use agent::ResumeParts;
pub(super) use agent::{PathCache, agent_section, agent_section_views, open_agent_thread_async};
use agent::{
    agent_models_value, agent_set_model_value, agent_set_thinking_value, clear_agent_thread_async,
    delete_agent_thread_async,
};
pub(super) use restore::{config_set, shown_preview};
use resume::follow_slash_commands;
#[cfg(test)]
use resume::{map_harn_lines, resume_opened};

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

#[cfg(test)]
mod tests;
