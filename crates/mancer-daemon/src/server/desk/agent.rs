use super::restore::{
    abandon_fresh, apply_log, bind_workspace, create_value_async, replace_with_empty,
    restore_value_async,
};
use super::resume::resume_value_async;
use super::*;

pub(in super::super) async fn open_agent_thread_async(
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

pub(super) async fn delete_agent_thread_async(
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

pub(super) async fn clear_agent_thread_async(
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

pub(super) struct ResumeParts<'a> {
    pub(super) name: &'a str,
    pub(super) id: &'a str,
    pub(super) folder: &'a str,
    pub(super) preview: &'a str,
    pub(super) updated_at: &'a str,
    pub(super) model: &'a str,
    pub(super) thinking: &'a str,
    pub(super) models: &'a [String],
    pub(super) levels: &'a [String],
    pub(super) usage: Option<mancer_protocol::ContextUsage>,
}

pub(super) async fn agent_models_value(brain: &Brain) -> Result<serde_json::Value, String> {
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

pub(super) async fn agent_set_model_value(
    brain: &Brain,
    model: &str,
) -> Result<serde_json::Value, String> {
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

pub(super) async fn agent_set_thinking_value(
    brain: &Brain,
    level: &str,
) -> Result<serde_json::Value, String> {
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

pub(in super::super) struct PathCache {
    pub(in super::super) root: PathBuf,
    pub(in super::super) paths: Vec<String>,
    pub(in super::super) at: Instant,
}

pub(in super::super) fn agent_section(roster: &Roster) -> serde_json::Value {
    agent_section_views(roster.is_from_cli(), &roster.views())
}

pub(in super::super) fn agent_section_views(
    from_cli: bool,
    views: &[AgentView],
) -> serde_json::Value {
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
