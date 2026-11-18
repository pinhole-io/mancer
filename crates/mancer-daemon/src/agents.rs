//! Named agent processes. One process per saved agent.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};

use harn::runtime::Session;
use mancer_acp::{AgentHandle, PermissionAsk};
use mancer_lua::AgentSpec;
use mancer_protocol::{Decision, agent_name_from_program, cap};

pub(crate) enum Brain {
    Acp(AgentHandle),
    Harn(Box<Session>),
}

pub(crate) type Decide = Arc<dyn Fn(PermissionAsk) -> Decision + Send + Sync>;

struct Entry {
    spec: AgentSpec,
    brain: Option<Arc<Brain>>,
    error: String,
}

pub(crate) struct AgentView {
    pub name: String,
    pub argv: Vec<String>,
    pub state: String,
    pub error: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AgentStep {
    Keep { name: String },
    Start { name: String, argv: Vec<String> },
    Stop { name: String },
    Restart { name: String, argv: Vec<String> },
}

struct Boot {
    ready: Mutex<bool>,
    cv: Condvar,
}

impl Boot {
    fn pending() -> Arc<Self> {
        Arc::new(Self {
            ready: Mutex::new(false),
            cv: Condvar::new(),
        })
    }

    fn done() -> Arc<Self> {
        Arc::new(Self {
            ready: Mutex::new(true),
            cv: Condvar::new(),
        })
    }

    fn wait(&self) {
        let mut ready = self
            .ready
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        while !*ready {
            ready = self
                .cv
                .wait(ready)
                .unwrap_or_else(|poison| poison.into_inner());
        }
    }

    fn notify(&self) {
        let mut ready = self
            .ready
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        *ready = true;
        self.cv.notify_all();
    }
}

struct BootGuard(Arc<Boot>);

impl Drop for BootGuard {
    fn drop(&mut self) {
        self.0.notify();
    }
}

pub(crate) struct Roster {
    entries: Vec<Entry>,
    pending: Vec<AgentSpec>,
    from_cli: bool,
    applying: bool,
    config_dir: Option<PathBuf>,
    project: PathBuf,
    decide: Decide,
    boot: Arc<Boot>,
}

pub(crate) fn resolve_specs(cli: &[String], lua: Vec<AgentSpec>) -> (Vec<AgentSpec>, bool) {
    if cli.is_empty() {
        return (lua, false);
    }
    let name = agent_name_from_program(&cli[0]).unwrap_or_else(|| "agent".to_string());
    (
        vec![AgentSpec {
            name,
            argv: cli.to_vec(),
        }],
        true,
    )
}

pub(crate) fn plan(current: &[AgentSpec], desired: &[AgentSpec]) -> Vec<AgentStep> {
    let mut steps = Vec::new();
    for spec in current {
        if !desired.iter().any(|next| next.name == spec.name) {
            steps.push(AgentStep::Stop {
                name: spec.name.clone(),
            });
        }
    }
    for spec in desired {
        match current.iter().find(|current| current.name == spec.name) {
            None => steps.push(AgentStep::Start {
                name: spec.name.clone(),
                argv: spec.argv.clone(),
            }),
            Some(current) if current.argv != spec.argv => steps.push(AgentStep::Restart {
                name: spec.name.clone(),
                argv: spec.argv.clone(),
            }),
            Some(_) => steps.push(AgentStep::Keep {
                name: spec.name.clone(),
            }),
        }
    }
    steps
}

impl Roster {
    pub(crate) async fn open(
        specs: Vec<AgentSpec>,
        from_cli: bool,
        config_dir: Option<PathBuf>,
        project: PathBuf,
        decide: Decide,
    ) -> Result<Self, String> {
        let fallback = specs.is_empty() && !from_cli;
        let specs = if fallback {
            vec![AgentSpec {
                name: "harn".to_string(),
                argv: Vec::new(),
            }]
        } else {
            specs
        };
        let mut entries = Vec::new();
        for spec in specs {
            match launch(&spec, &project, &decide).await {
                Ok(brain) => entries.push(Entry {
                    spec,
                    brain: Some(Arc::new(brain)),
                    error: String::new(),
                }),
                Err(error) if fallback => return Err(error),
                Err(error) => entries.push(Entry {
                    spec,
                    brain: None,
                    error,
                }),
            }
        }
        Ok(Self {
            entries,
            pending: Vec::new(),
            from_cli,
            applying: false,
            config_dir,
            project,
            decide,
            boot: Boot::done(),
        })
    }

    /// A roster whose programs start after the socket is open.
    pub(crate) fn pending(
        specs: Vec<AgentSpec>,
        from_cli: bool,
        config_dir: Option<PathBuf>,
        project: PathBuf,
        decide: Decide,
    ) -> Self {
        Self {
            entries: Vec::new(),
            pending: specs,
            from_cli,
            applying: true,
            config_dir,
            project,
            decide,
            boot: Boot::pending(),
        }
    }

    pub(crate) fn from_cli(&self) -> bool {
        self.from_cli
    }

    pub(crate) fn views(&self) -> Vec<AgentView> {
        self.entries
            .iter()
            .map(|entry| AgentView {
                name: entry.spec.name.clone(),
                argv: entry.spec.argv.clone(),
                state: if entry.brain.is_some() {
                    "running".to_string()
                } else {
                    "failed".to_string()
                },
                error: entry.error.clone(),
            })
            .collect()
    }

    pub(crate) fn running(&self) -> Vec<(String, Arc<Brain>)> {
        self.entries
            .iter()
            .filter_map(|entry| {
                entry
                    .brain
                    .clone()
                    .map(|brain| (entry.spec.name.clone(), brain))
            })
            .collect()
    }

    pub(crate) fn pick(&self, requested: Option<&str>) -> Result<String, String> {
        if self.applying {
            return Err("agents are updating".to_string());
        }
        if let Some(name) = requested.filter(|name| !name.is_empty()) {
            if self.entries.iter().any(|entry| entry.spec.name == name) {
                return Ok(name.to_string());
            }
            return Err(format!("unknown agent {name}"));
        }
        self.running()
            .into_iter()
            .next()
            .map(|(name, _)| name)
            .ok_or_else(|| "no agent is running".to_string())
    }

    pub(crate) fn brain(&self, name: &str) -> Result<Arc<Brain>, String> {
        if self.applying {
            return Err("agents are updating".to_string());
        }
        let entry = self
            .entries
            .iter()
            .find(|entry| entry.spec.name == name)
            .ok_or_else(|| format!("unknown agent {name}"))?;
        entry.brain.clone().ok_or_else(|| {
            if entry.error.is_empty() {
                format!("{name} is not running")
            } else {
                entry.error.clone()
            }
        })
    }

    pub(crate) fn brain_for(
        &self,
        requested: Option<&str>,
    ) -> Result<(String, Arc<Brain>), String> {
        let name = self.pick(requested)?;
        let brain = self.brain(&name)?;
        Ok((name, brain))
    }
}

pub(crate) fn wait_boot(roster: &Mutex<Roster>) {
    let boot = Arc::clone(&lock(roster).boot);
    boot.wait();
}

pub(crate) async fn launch_pending(roster: &Mutex<Roster>) {
    let boot = Arc::clone(&lock(roster).boot);
    let _notify = BootGuard(boot);
    let _clear = ApplyFlag(roster);
    let (project, decide, specs) = {
        let mut roster = lock(roster);
        (
            roster.project.clone(),
            Arc::clone(&roster.decide),
            std::mem::take(&mut roster.pending),
        )
    };
    let mut joins = Vec::with_capacity(specs.len());
    for spec in specs {
        let project = project.clone();
        let decide = Arc::clone(&decide);
        joins.push(tokio::spawn(async move {
            let result = launch(&spec, &project, &decide).await;
            (spec, result)
        }));
    }
    let mut entries = Vec::with_capacity(joins.len());
    for join in joins {
        match join.await {
            Ok((spec, Ok(brain))) => entries.push(Entry {
                spec,
                brain: Some(Arc::new(brain)),
                error: String::new(),
            }),
            Ok((spec, Err(error))) => entries.push(Entry {
                spec,
                brain: None,
                error,
            }),
            Err(_) => {}
        }
    }
    lock(roster).entries = entries;
}

pub(crate) fn install_missing(
    roster: &Mutex<Roster>,
    desired: &[AgentSpec],
) -> Vec<(String, String)> {
    let (from_cli, has_dir, current) = {
        let roster = lock(roster);
        (
            roster.from_cli,
            roster.config_dir.is_some(),
            roster
                .entries
                .iter()
                .map(|entry| entry.spec.clone())
                .collect::<Vec<_>>(),
        )
    };
    if from_cli || !has_dir {
        return Vec::new();
    }
    let steps = plan(&current, desired);
    let mut errors = Vec::new();
    for spec in desired {
        let launch_it = steps.iter().any(|step| match step {
            AgentStep::Start { name, .. } | AgentStep::Restart { name, .. } => name == &spec.name,
            AgentStep::Keep { .. } | AgentStep::Stop { .. } => false,
        });
        if !launch_it {
            continue;
        }
        let Some(program) = spec.argv.first() else {
            continue;
        };
        if let Err(error) = ensure_program(program) {
            errors.push((spec.name.clone(), error));
        }
    }
    errors
}

pub(crate) async fn save(
    roster: &Mutex<Roster>,
    desired: Vec<AgentSpec>,
    install_errors: Vec<(String, String)>,
) -> Result<Vec<AgentView>, String> {
    let (from_cli, config_dir, project, decide, current) = {
        let roster = lock(roster);
        if roster.applying {
            return Err("agents are updating".to_string());
        }
        (
            roster.from_cli,
            roster.config_dir.clone(),
            roster.project.clone(),
            Arc::clone(&roster.decide),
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
    let Some(dir) = config_dir else {
        return Err("mancerd has no config directory".to_string());
    };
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
                brain: None,
                error: error.clone(),
            });
            continue;
        }
        match launch(spec, &project, &decide).await {
            Ok(brain) => fresh.push(Entry {
                spec: spec.clone(),
                brain: Some(Arc::new(brain)),
                error: String::new(),
            }),
            Err(error) => fresh.push(Entry {
                spec: spec.clone(),
                brain: None,
                error,
            }),
        }
    }
    let views = {
        let mut roster = lock(roster);
        let mut next = Vec::new();
        for spec in &desired {
            if let Some(index) = kept.iter().position(|entry| entry.spec.name == spec.name) {
                next.push(kept.swap_remove(index));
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

pub(crate) async fn shutdown(roster: &Mutex<Roster>) {
    wait_boot(roster);
    let entries = {
        let mut roster = lock(roster);
        std::mem::take(&mut roster.entries)
    };
    for entry in entries {
        release(entry).await;
    }
}

struct ApplyFlag<'a>(&'a Mutex<Roster>);

impl Drop for ApplyFlag<'_> {
    fn drop(&mut self) {
        lock(self.0).applying = false;
    }
}

fn adapter_package(program: &str) -> Option<&'static str> {
    match program {
        "claude-agent-acp" => Some("@agentclientprotocol/claude-agent-acp"),
        "codex-acp" => Some("@agentclientprotocol/codex-acp"),
        _ => None,
    }
}

fn ensure_program(program: &str) -> Result<(), String> {
    if resolve_program(program).is_some() {
        return Ok(());
    }
    let Some(package) = adapter_package(program) else {
        return Ok(());
    };
    install_adapter(package)?;
    if resolve_program(program).is_some() {
        Ok(())
    } else {
        Err(format!("{program} is not on PATH after npm install"))
    }
}

fn install_adapter(package: &str) -> Result<(), String> {
    let mut child = std::process::Command::new("npm")
        .args(["install", "-g", package])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|error| format!("npm is not available: {error}"))?;
    let stderr = child.stderr.take();
    let reader = std::thread::spawn(move || {
        let mut err = String::new();
        if let Some(stderr) = stderr {
            use std::io::Read;
            let mut limited = stderr.take(4096);
            let _ = limited.read_to_string(&mut err);
            let mut stderr = limited.into_inner();
            let mut rest = Vec::new();
            let _ = stderr.read_to_end(&mut rest);
        }
        err
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = reader.join();
                return Err(format!("npm install {package} timed out"));
            }
            Err(error) => {
                let _ = reader.join();
                return Err(format!("npm install {package} failed: {error}"));
            }
        }
    };
    let err = reader.join().unwrap_or_default();
    if status.success() {
        return Ok(());
    }
    let err = err.trim();
    let detail = if err.is_empty() {
        "npm install failed".to_string()
    } else {
        format!("npm install failed: {err}")
    };
    Err(cap(&detail))
}

fn resolve_program(program: &str) -> Option<PathBuf> {
    if program.contains('/') {
        let path = PathBuf::from(program);
        return path.is_file().then_some(path);
    }
    if let Some(path) = search_path(program) {
        return Some(path);
    }
    let dir = npm_global_bin()?;
    let candidate = dir.join(program);
    candidate.is_file().then_some(candidate)
}

fn search_path(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).find_map(|dir| {
        let candidate = dir.join(program);
        candidate.is_file().then_some(candidate)
    })
}

fn npm_global_bin() -> Option<PathBuf> {
    let output = std::process::Command::new("npm")
        .args(["prefix", "-g"])
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let prefix = String::from_utf8(output.stdout).ok()?;
    let dir = PathBuf::from(prefix.trim()).join("bin");
    dir.is_dir().then_some(dir)
}

async fn launch(spec: &AgentSpec, project: &Path, decide: &Decide) -> Result<Brain, String> {
    if spec.argv.is_empty() {
        let session = Session::open(project)
            .await
            .map_err(|error| cap(&error.to_string()))?;
        return Ok(Brain::Harn(Box::new(session)));
    }
    let mut argv = spec.argv.clone();
    let program = argv[0].clone();
    let Some(path) = resolve_program(&program) else {
        return Err(format!("{program} is not installed"));
    };
    argv[0] = path.to_string_lossy().into_owned();
    let decide = Arc::clone(decide);
    let handle = AgentHandle::launch(argv, project.to_path_buf(), move |ask| decide(ask))
        .await
        .map_err(|error| cap(&error.to_string()))?;
    Ok(Brain::Acp(handle))
}

async fn release(mut entry: Entry) {
    let Some(brain) = entry.brain.take() else {
        return;
    };
    match Arc::try_unwrap(brain) {
        Ok(Brain::Harn(session)) => session.shutdown().await,
        Ok(Brain::Acp(_)) => {}
        Err(shared) => drop(shared),
    }
}

fn write_catalog(dir: &Path, specs: &[AgentSpec]) -> Result<(), String> {
    let path = dir.join("agents.lua");
    let tmp = dir.join(".agents.lua.tmp");
    std::fs::write(&tmp, render_catalog(specs))
        .map_err(|source| format!("failed to write {}: {source}", tmp.display()))?;
    std::fs::rename(&tmp, &path)
        .map_err(|source| format!("failed to write {}: {source}", path.display()))?;
    Ok(())
}

fn render_catalog(specs: &[AgentSpec]) -> String {
    let mut out = String::new();
    for spec in specs {
        out.push_str("mancer.agent({\n  name = ");
        out.push_str(&lua_string(&spec.name));
        out.push_str(",\n  argv = { ");
        for (index, word) in spec.argv.iter().enumerate() {
            if index > 0 {
                out.push_str(", ");
            }
            out.push_str(&lua_string(word));
        }
        out.push_str(" },\n})\n");
    }
    out
}

fn lua_string(text: &str) -> String {
    let mut out = String::from("\"");
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

fn lock(roster: &Mutex<Roster>) -> std::sync::MutexGuard<'_, Roster> {
    roster.lock().unwrap_or_else(|poison| poison.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(name: &str, argv: &[&str]) -> AgentSpec {
        AgentSpec {
            name: name.to_string(),
            argv: argv.iter().map(|word| (*word).to_string()).collect(),
        }
    }

    #[test]
    fn plan_stops_a_removed_agent_and_starts_a_new_one() {
        let current = vec![
            spec("harn", &["harn", "acp"]),
            spec("claude-code", &["claude-agent-acp"]),
        ];
        let desired = vec![
            spec("harn", &["harn", "acp"]),
            spec("codex", &["codex-acp"]),
        ];
        let steps = plan(&current, &desired);
        assert_eq!(
            steps,
            vec![
                AgentStep::Stop {
                    name: "claude-code".to_string(),
                },
                AgentStep::Keep {
                    name: "harn".to_string(),
                },
                AgentStep::Start {
                    name: "codex".to_string(),
                    argv: vec!["codex-acp".to_string()],
                },
            ]
        );
    }

    #[test]
    fn plan_restarts_when_the_arguments_change() {
        let current = vec![spec("harn", &["harn", "acp"])];
        let desired = vec![spec("harn", &["harn", "acp", "--verbose"])];
        let steps = plan(&current, &desired);
        assert_eq!(
            steps,
            vec![AgentStep::Restart {
                name: "harn".to_string(),
                argv: vec![
                    "harn".to_string(),
                    "acp".to_string(),
                    "--verbose".to_string()
                ],
            }]
        );
    }

    #[test]
    fn a_pending_boot_waits_until_it_is_marked() {
        let boot = Boot::pending();
        let ready = boot
            .ready
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        assert!(!*ready);
        drop(ready);
        boot.notify();
        boot.wait();
    }

    #[test]
    fn known_adapters_use_fixed_npm_packages() {
        assert_eq!(
            adapter_package("claude-agent-acp"),
            Some("@agentclientprotocol/claude-agent-acp")
        );
        assert_eq!(
            adapter_package("codex-acp"),
            Some("@agentclientprotocol/codex-acp")
        );
        assert_eq!(adapter_package("harn"), None);
        assert_eq!(adapter_package("agent"), None);
        assert_eq!(adapter_package("npm install evil"), None);
    }

    #[test]
    fn a_missing_program_name_does_not_resolve() {
        assert!(resolve_program("mancer-not-a-program-xyz").is_none());
    }

    #[test]
    fn a_quote_in_an_argument_stays_inside_the_lua_string() {
        let text = render_catalog(&[spec("harn", &["harn", "a\"b\\c"])]);
        assert!(text.contains(r#""a\"b\\c""#), "{text}");
    }
}
