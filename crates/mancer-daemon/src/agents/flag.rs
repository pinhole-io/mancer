use super::catalog::write_catalog;
use super::install_launch::release;
use super::thread_store::ensure_config_dir;
use super::*;

impl Roster {
    /// A roster whose programs start after the socket is open.
    pub(crate) fn pending(
        specs: Vec<AgentSpec>,
        from_cli: bool,
        config_dir: Option<PathBuf>,
        project: PathBuf,
        decide: Decide,
        ask: AskText,
        mcp: Option<McpCommand>,
    ) -> Self {
        Self {
            entries: Vec::new(),
            pending: specs,
            from_cli,
            applying: true,
            config_dir: config_dir.clone(),
            project,
            decide,
            ask,
            boot: Boot::pending(),
            mcp,
            index: ThreadIndex::open(config_dir.as_deref()),
            logs: ThreadLog::open(config_dir.as_deref()),
        }
    }

    pub(crate) fn is_from_cli(&self) -> bool {
        self.from_cli
    }

    pub(crate) fn spec_of(&self, name: &str) -> AgentSpec {
        self.entries
            .iter()
            .map(|entry| &entry.spec)
            .chain(self.pending.iter())
            .find(|spec| spec.name == name)
            .cloned()
            .unwrap_or_else(|| AgentSpec::new(name, Vec::new()))
    }

    pub(crate) fn views(&self) -> Vec<AgentView> {
        self.entries
            .iter()
            .map(|entry| AgentView {
                name: entry.spec.name.clone(),
                argv: entry.spec.argv.clone(),
                state: if entry.error.is_empty() {
                    "running".to_string()
                } else {
                    "failed".to_string()
                },
                error: entry.error.clone(),
            })
            .collect()
    }
}

pub(crate) async fn save(
    roster: &Mutex<Roster>,
    desired: Vec<AgentSpec>,
    install_errors: Vec<(String, String)>,
) -> Result<Vec<AgentView>, String> {
    let (from_cli, current) = {
        let roster = lock(roster);
        if roster.applying {
            return Err("agents are updating".to_string());
        }
        (
            roster.from_cli,
            roster
                .entries
                .iter()
                .map(|entry| entry.spec.clone())
                .collect::<Vec<_>>(),
        )
    };
    if from_cli {
        return Err("stop mancerd and start it without --agent".to_string());
    }
    let dir = ensure_config_dir(roster)?;
    write_catalog(&dir, &desired)?;
    lock(roster).applying = true;
    let guard = ApplyFlag(roster);
    let steps = plan(&current, &desired);
    let mut kept = Vec::new();
    let mut doomed = Vec::new();
    {
        let mut roster = lock(roster);
        let entries = std::mem::take(&mut roster.entries);
        for entry in entries {
            let name = entry.spec.name.clone();
            let drop_it = steps.iter().any(|step| match step {
                AgentStep::Stop { name: stopped } | AgentStep::Restart { name: stopped, .. } => {
                    stopped == &name
                }
                AgentStep::Keep { .. } | AgentStep::Start { .. } => false,
            });
            if drop_it {
                doomed.push(entry);
            } else {
                kept.push(entry);
            }
        }
    }
    for entry in doomed {
        release(entry).await;
    }
    let mut fresh = Vec::new();
    for spec in &desired {
        let launch_it = steps.iter().any(|step| match step {
            AgentStep::Start { name, .. } | AgentStep::Restart { name, .. } => name == &spec.name,
            AgentStep::Keep { .. } | AgentStep::Stop { .. } => false,
        });
        if !launch_it {
            continue;
        }
        if let Some((_, error)) = install_errors.iter().find(|(name, _)| name == &spec.name) {
            fresh.push(Entry {
                spec: spec.clone(),
                threads: Vec::new(),
                error: error.clone(),
            });
            continue;
        }
        fresh.push(record(spec.clone()));
    }
    let views = {
        let mut roster = lock(roster);
        let mut next = Vec::new();
        for spec in &desired {
            if let Some(index) = kept.iter().position(|entry| entry.spec.name == spec.name) {
                let mut entry = kept.swap_remove(index);
                entry.spec = spec.clone();
                next.push(entry);
            } else if let Some(index) = fresh.iter().position(|entry| entry.spec.name == spec.name)
            {
                next.push(fresh.swap_remove(index));
            }
        }
        roster.entries = next;
        roster.views()
    };
    drop(guard);
    Ok(views)
}

pub(super) struct ApplyFlag<'a>(pub(super) &'a Mutex<Roster>);

impl Drop for ApplyFlag<'_> {
    fn drop(&mut self) {
        lock(self.0).applying = false;
    }
}

pub(super) struct AdapterPin {
    pub(super) package: &'static str,
    pub(super) version: &'static str,
    pub(super) integrity: &'static str,
}
