use super::*;

impl Roster {
    pub(crate) fn thread_rows(&self) -> Vec<ListedThread> {
        let mut rows = Vec::new();
        for entry in &self.entries {
            for live in &entry.threads {
                rows.push(ListedThread {
                    name: entry.spec.name.clone(),
                    id: live.id.clone(),
                    preview: live.preview.clone(),
                    updated_at: live.updated_at.clone(),
                    folder: live.folder.clone(),
                });
            }
        }
        rows
    }

    pub(crate) fn saved_thread(&self, agent: &str, id: &str) -> Option<StoredThread> {
        self.index.get(agent, id)
    }

    pub(crate) fn thread_brain(
        &self,
        requested: Option<&str>,
        thread: &str,
    ) -> Result<(String, Arc<Brain>, PathBuf), String> {
        if thread.is_empty() {
            return Err("open a thread first".to_string());
        }
        let name = self.pick(requested)?;
        let entry = self
            .entries
            .iter()
            .find(|entry| entry.spec.name == name)
            .ok_or_else(|| format!("unknown agent {name}"))?;
        let live = entry
            .threads
            .iter()
            .find(|live| live.id == thread)
            .ok_or_else(|| "that thread is not running".to_string())?;
        let folder = if live.folder.is_empty() {
            self.project.clone()
        } else {
            PathBuf::from(&live.folder)
        };
        Ok((name, Arc::clone(&live.brain), folder))
    }

    pub(crate) fn latest_brain(
        &self,
        requested: Option<&str>,
    ) -> Result<(String, String, Arc<Brain>, PathBuf), String> {
        let name = self.pick(requested)?;
        let entry = self
            .entries
            .iter()
            .find(|entry| entry.spec.name == name)
            .ok_or_else(|| format!("unknown agent {name}"))?;
        let live = entry
            .threads
            .iter()
            .max_by(|left, right| left.updated_at.cmp(&right.updated_at))
            .ok_or_else(|| "open a thread first".to_string())?;
        let folder = if live.folder.is_empty() {
            self.project.clone()
        } else {
            PathBuf::from(&live.folder)
        };
        Ok((name, live.id.clone(), Arc::clone(&live.brain), folder))
    }

    /// Finds `thread` on any agent. An unknown id is an error.
    pub(crate) fn thread_by_id(
        &self,
        thread: &str,
    ) -> Result<(String, Arc<Brain>, PathBuf), String> {
        if thread.is_empty() {
            return Err("missing thread id".to_string());
        }
        for entry in &self.entries {
            let Some(live) = entry.threads.iter().find(|live| live.id == thread) else {
                continue;
            };
            let folder = if live.folder.is_empty() {
                self.project.clone()
            } else {
                PathBuf::from(&live.folder)
            };
            return Ok((entry.spec.name.clone(), Arc::clone(&live.brain), folder));
        }
        Err(format!("unknown thread {thread}"))
    }

    pub(crate) fn touch(&mut self, name: &str, id: &str) {
        let Some(entry) = self
            .entries
            .iter_mut()
            .find(|entry| entry.spec.name == name)
        else {
            return;
        };
        let Some(live) = entry.threads.iter_mut().find(|live| live.id == id) else {
            return;
        };
        live.updated_at = utc_stamp();
    }
}

pub(crate) fn store_thread(roster: &Mutex<Roster>, thread: ThreadWrite<'_>) -> Result<(), String> {
    let ThreadWrite {
        name,
        id,
        brain,
        preview,
        updated_at,
        folder,
        lines,
    } = thread;
    if id.is_empty() {
        return Err("the thread did not open".to_string());
    }
    brain.set_thread_id(id);
    let mut roster = lock(roster);
    let detected = crate::review::worktree_id(folder).unwrap_or_default();
    let prior = roster
        .index
        .get(name, id)
        .map(|row| row.review_id)
        .filter(|value| !value.is_empty())
        .unwrap_or(detected);
    let snap = {
        let entry = roster
            .entries
            .iter_mut()
            .find(|entry| entry.spec.name == name)
            .ok_or_else(|| format!("unknown agent {name}"))?;
        if let Some(live) = entry.threads.iter_mut().find(|live| live.id == id) {
            if !preview.is_empty() {
                live.preview = preview.to_string();
            }
            if !updated_at.is_empty() {
                live.updated_at = updated_at.to_string();
            }
            if live.folder.is_empty() {
                live.folder = folder.display().to_string();
            }
            if live.review_id.is_empty() {
                live.review_id = prior.clone();
            }
            if !lines.is_empty() {
                live.lines = lines.to_vec();
            }
            Some(stored_from(name, live))
        } else {
            if entry.threads.len() >= MAX_LIVE_THREADS {
                return Err(format!("{name} already has {MAX_LIVE_THREADS} threads"));
            }
            entry.threads.push(LiveThread {
                id: id.to_string(),
                brain,
                preview: preview.to_string(),
                updated_at: if updated_at.is_empty() {
                    utc_stamp()
                } else {
                    updated_at.to_string()
                },
                folder: folder.display().to_string(),
                review_id: prior,
                lines: lines.to_vec(),
            });
            entry
                .threads
                .iter()
                .find(|live| live.id == id)
                .map(|live| stored_from(name, live))
        }
    };
    if let Some(snap) = snap {
        roster.index.upsert(snap);
    }
    Ok(())
}

pub(crate) fn retarget_folder(
    roster: &Mutex<Roster>,
    name: &str,
    id: &str,
    folder: &Path,
    review_id: &str,
) {
    let mut roster = lock(roster);
    let snap = {
        let Some(entry) = roster
            .entries
            .iter_mut()
            .find(|entry| entry.spec.name == name)
        else {
            return;
        };
        let Some(live) = entry.threads.iter_mut().find(|live| live.id == id) else {
            return;
        };
        live.folder = folder.display().to_string();
        if !review_id.is_empty() {
            live.review_id = review_id.to_string();
        }
        Some(stored_from(name, live))
    };
    if let Some(snap) = snap {
        roster.index.upsert(snap);
    }
}

pub(crate) fn take_thread(
    roster: &Mutex<Roster>,
    name: &str,
    id: &str,
) -> Result<Option<Arc<Brain>>, String> {
    let mut roster = lock(roster);
    let brain = {
        let entry = roster
            .entries
            .iter_mut()
            .find(|entry| entry.spec.name == name)
            .ok_or_else(|| format!("unknown agent {name}"))?;
        match entry.threads.iter().position(|live| live.id == id) {
            Some(index) => Some(entry.threads.remove(index).brain),
            None => None,
        }
    };
    roster.index.remove(name, id);
    Ok(brain)
}

pub(super) fn stored_from(name: &str, live: &LiveThread) -> StoredThread {
    StoredThread {
        agent: name.to_string(),
        id: live.id.clone(),
        preview: live.preview.clone(),
        updated_at: live.updated_at.clone(),
        folder: live.folder.clone(),
        review_id: live.review_id.clone(),
        lines: live.lines.clone(),
    }
}

pub(crate) fn logs(roster: &Mutex<Roster>) -> ThreadLog {
    lock(roster).logs.clone()
}

pub(crate) fn thread_checkout(
    roster: &Mutex<Roster>,
    agent: &str,
    id: &str,
) -> Result<(std::path::PathBuf, String), String> {
    let roster = lock(roster);
    if let Some(entry) = roster.entries.iter().find(|entry| entry.spec.name == agent)
        && let Some(live) = entry.threads.iter().find(|live| live.id == id)
    {
        let review_id = if live.review_id.is_empty() {
            crate::review::worktree_id(std::path::Path::new(&live.folder)).unwrap_or_default()
        } else {
            live.review_id.clone()
        };
        return Ok((std::path::PathBuf::from(&live.folder), review_id));
    }
    let Some(row) = roster.index.get(agent, id) else {
        return Err("unknown thread".to_string());
    };
    let review_id = if row.review_id.is_empty() {
        crate::review::worktree_id(std::path::Path::new(&row.folder)).unwrap_or_default()
    } else {
        row.review_id.clone()
    };
    Ok((std::path::PathBuf::from(row.folder), review_id))
}

pub(crate) fn thread_for_review(
    roster: &Mutex<Roster>,
    review_id: &str,
) -> Option<(String, String)> {
    if review_id.is_empty() {
        return None;
    }
    let roster = lock(roster);
    for entry in &roster.entries {
        for live in &entry.threads {
            let found = if live.review_id.is_empty() {
                crate::review::worktree_id(std::path::Path::new(&live.folder))
            } else {
                Some(live.review_id.clone())
            };
            if found.as_deref() == Some(review_id) {
                return Some((entry.spec.name.clone(), live.id.clone()));
            }
        }
    }
    roster.index.list().into_iter().find_map(|row| {
        let found = if row.review_id.is_empty() {
            crate::review::worktree_id(std::path::Path::new(&row.folder))
        } else {
            Some(row.review_id)
        };
        (found.as_deref() == Some(review_id)).then_some((row.agent, row.id))
    })
}

pub(super) fn ensure_config_dir(roster: &Mutex<Roster>) -> Result<PathBuf, String> {
    if let Some(dir) = lock(roster).config_dir.clone() {
        return Ok(dir);
    }
    let dir = crate::titles::state_dir(None);
    std::fs::create_dir_all(&dir)
        .map_err(|error| format!("failed to create {}: {error}", dir.display()))?;
    let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    lock(roster).config_dir = Some(dir.clone());
    Ok(dir)
}
