//! Validated service specs.
//!
//! A spec is a value, not a free map. The checks here run before any process starts.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

use crate::error::{ServiceError, message};

mod name;

pub(crate) use name::{command_line, health_target};
use name::{health, project_dir, restart_policy, valid_command, valid_env, valid_name};

pub const PORT_START: u16 = 41000;
pub const PORT_END: u16 = 41999;
const RUN_LIMIT: usize = 1024;
const ENV_LIMIT: usize = 4096;
const DEFAULT_EVERY: Duration = Duration::from_secs(10);
const DEFAULT_MAX: u32 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Stopped,
    Starting,
    Running,
    Unhealthy,
    BackingOff,
    Failed,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stopped => "stopped",
            Self::Starting => "starting",
            Self::Running => "running",
            Self::Unhealthy => "unhealthy",
            Self::BackingOff => "backing_off",
            Self::Failed => "failed",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Health {
    Process { every: Duration },
    Http { url: String, every: Duration },
    Tcp { port: TcpPort, every: Duration },
    Command { run: String, every: Duration },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TcpPort {
    Assigned,
    Fixed(u16),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RestartPolicy {
    Never,
    OnFailure,
    Always,
}

impl RestartPolicy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Never => "never",
            Self::OnFailure => "on-failure",
            Self::Always => "always",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnCrash {
    Report,
    Investigate,
}

impl OnCrash {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Report => "report",
            Self::Investigate => "investigate",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Lifetime {
    Persistent,
    Ephemeral { session_id: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spec {
    pub name: String,
    pub project: PathBuf,
    pub run: String,
    pub env: Vec<(String, String)>,
    pub health: Health,
    pub depends_on: Vec<String>,
    pub policy: RestartPolicy,
    pub max_starts: u32,
    pub backoff: Duration,
    pub on_crash: OnCrash,
    pub lifetime: Lifetime,
}

impl Spec {
    pub fn parse(draft: Draft) -> Result<Self, ServiceError> {
        if draft.secret {
            return Err(message("a secret reference cannot start a service"));
        }
        let name = valid_name(&draft.name)?;
        let project = project_dir(&draft.project)?;
        let run = valid_command(&draft.run)?;
        let env = valid_env(&draft.env)?;
        let health = health(draft.health)?;
        let mut depends_on = Vec::new();
        for dep in draft.depends_on {
            let dep = valid_name(&dep)?;
            if dep == name {
                return Err(message("a service cannot depend on itself"));
            }
            if !depends_on.contains(&dep) {
                depends_on.push(dep);
            }
        }
        let policy = restart_policy(&draft.restart_policy)?;
        let max_starts = draft.restart_max.unwrap_or(DEFAULT_MAX);
        if !(1..=20).contains(&max_starts) {
            return Err(message("restart max must be from 1 to 20"));
        }
        if !draft.restart_backoff.is_empty() && draft.restart_backoff != "exp" {
            return Err(message("restart backoff must be exp"));
        }
        let on_crash = match draft.on_crash.as_str() {
            "" | "report" => OnCrash::Report,
            "investigate" => OnCrash::Investigate,
            _ => return Err(message("on_crash must be report or investigate")),
        };
        let lifetime = match draft.session_id {
            Some(session_id) => {
                if session_id.is_empty()
                    || session_id.len() > 128
                    || session_id.contains(['\n', '\r', '\0'])
                {
                    return Err(message("invalid session id"));
                }
                Lifetime::Ephemeral { session_id }
            }
            None => Lifetime::Persistent,
        };
        Ok(Self {
            name,
            project,
            run,
            env,
            health,
            depends_on,
            policy,
            max_starts,
            backoff: draft.backoff.unwrap_or(Duration::from_secs(1)),
            on_crash,
            lifetime,
        })
    }

    pub fn id(&self) -> String {
        format!("local/{}", self.name)
    }

    /// True when both specs run the same process. Supervision fields are not compared.
    pub fn same_process(&self, other: &Self) -> bool {
        self.name == other.name
            && self.project == other.project
            && self.run == other.run
            && self.env == other.env
            && self.health == other.health
            && self.depends_on == other.depends_on
    }
}

#[derive(Clone, Debug)]
pub struct Draft {
    pub name: String,
    pub project: String,
    pub run: String,
    pub env: Vec<(String, String)>,
    pub health: Option<DraftHealth>,
    pub depends_on: Vec<String>,
    pub restart_policy: String,
    pub restart_backoff: String,
    pub restart_max: Option<u32>,
    pub on_crash: String,
    pub session_id: Option<String>,
    pub secret: bool,
    pub backoff: Option<Duration>,
}

impl Draft {
    pub fn persistent(
        name: impl Into<String>,
        project: impl Into<String>,
        run: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            project: project.into(),
            run: run.into(),
            env: Vec::new(),
            health: None,
            depends_on: Vec::new(),
            restart_policy: String::new(),
            restart_backoff: String::new(),
            restart_max: None,
            on_crash: String::new(),
            session_id: None,
            secret: false,
            backoff: None,
        }
    }
}

#[derive(Clone, Debug)]
pub enum DraftHealth {
    Process { every: String },
    Http { url: String, every: String },
    Tcp { port: Option<u16>, every: String },
    Command { run: String, every: String },
}

pub fn validate_persistent(specs: &[Spec]) -> Result<(), ServiceError> {
    let mut names = HashSet::new();
    for spec in specs {
        if !matches!(spec.lifetime, Lifetime::Persistent) {
            return Err(message("a persistent set cannot hold an ephemeral service"));
        }
        if !names.insert(spec.name.clone()) {
            return Err(message(format!("duplicate service {}", spec.name)));
        }
    }
    for spec in specs {
        for dep in &spec.depends_on {
            if !names.contains(dep) {
                return Err(message(format!(
                    "{} depends on {dep}, which is not loaded",
                    spec.name
                )));
            }
        }
    }
    let mut color = HashMap::new();
    for spec in specs {
        visit(&spec.name, specs, &mut color)?;
    }
    Ok(())
}

fn visit(name: &str, specs: &[Spec], color: &mut HashMap<String, u8>) -> Result<(), ServiceError> {
    match color.get(name).copied() {
        Some(1) => return Err(message("service dependencies form a cycle")),
        Some(2) => return Ok(()),
        _ => {}
    }
    color.insert(name.to_string(), 1);
    if let Some(spec) = specs.iter().find(|spec| spec.name == name) {
        for dep in &spec.depends_on {
            visit(dep, specs, color)?;
        }
    }
    color.insert(name.to_string(), 2);
    Ok(())
}

pub fn apply_port(text: &str, port: u16) -> String {
    text.replace("${port}", &port.to_string())
}

pub fn lua_source(spec: &Spec) -> String {
    let mut env = String::from("{ ");
    for (index, (key, value)) in spec.env.iter().enumerate() {
        if index > 0 {
            env.push_str(", ");
        }
        env.push_str(key);
        env.push_str(" = ");
        env.push_str(&lua_string(value));
    }
    env.push_str(" }");
    let health = match &spec.health {
        Health::Process { every } => format!(
            "{{ process = true, every = {} }}",
            lua_string(&every_text(*every))
        ),
        Health::Http { url, every } => format!(
            "{{ http = {}, every = {} }}",
            lua_string(url),
            lua_string(&every_text(*every))
        ),
        Health::Tcp { port, every } => {
            let tcp = match port {
                TcpPort::Assigned => "true".to_string(),
                TcpPort::Fixed(port) => port.to_string(),
            };
            format!(
                "{{ tcp = {tcp}, every = {} }}",
                lua_string(&every_text(*every))
            )
        }
        Health::Command { run, every } => format!(
            "{{ command = {}, every = {} }}",
            lua_string(run),
            lua_string(&every_text(*every))
        ),
    };
    let mut depends = String::from("{ ");
    for (index, dep) in spec.depends_on.iter().enumerate() {
        if index > 0 {
            depends.push_str(", ");
        }
        depends.push_str(&lua_string(dep));
    }
    depends.push_str(" }");
    let policy = spec.policy.as_str();
    format!(
        "mancer.service({{\n  name = {},\n  project = {},\n  run = {},\n  env = {env},\n  health = {health},\n  depends_on = {depends},\n  restart = {{ policy = {}, backoff = \"exp\", max = {} }},\n  on_crash = {},\n}})\n",
        lua_string(&spec.name),
        lua_string(&spec.project.display().to_string()),
        lua_string(&spec.run),
        lua_string(policy),
        spec.max_starts,
        lua_string(spec.on_crash.as_str()),
    )
}

fn every_text(every: Duration) -> String {
    format!("{}s", every.as_secs().max(1))
}

fn lua_string(value: &str) -> String {
    let mut out = String::from("\"");
    for ch in value.chars() {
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

#[cfg(test)]
mod tests;
