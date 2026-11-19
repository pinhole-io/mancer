//! Validated service specs.
//!
//! A spec is a value, not a free map. The checks here run before any process starts.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

use crate::error::{ServiceError, message};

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

    pub fn same_process(&self, other: &Self) -> bool {
        self.name == other.name
            && self.project == other.project
            && self.run == other.run
            && self.env == other.env
            && self.health == other.health
            && self.depends_on == other.depends_on
            && self.policy == other.policy
            && self.max_starts == other.max_starts
            && self.on_crash == other.on_crash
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
    let policy = match spec.policy {
        RestartPolicy::Never => "never",
        RestartPolicy::OnFailure => "on-failure",
        RestartPolicy::Always => "always",
    };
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

fn valid_name(name: &str) -> Result<String, ServiceError> {
    if name.is_empty()
        || name.len() > 64
        || !name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
    {
        return Err(message("invalid service name"));
    }
    Ok(name.to_string())
}

fn valid_command(run: &str) -> Result<String, ServiceError> {
    let stripped = run.replace("${port}", "");
    let shell = stripped.chars().any(|ch| {
        matches!(
            ch,
            '&' | '|' | ';' | '`' | '$' | '<' | '>' | '(' | ')' | '\n' | '\r' | '\0'
        )
    });
    if run.is_empty() || run.len() > RUN_LIMIT || shell || run.split_whitespace().next().is_none() {
        return Err(message("invalid run command"));
    }
    Ok(run.to_string())
}

fn valid_env(env: &[(String, String)]) -> Result<Vec<(String, String)>, ServiceError> {
    if env.len() > 64 {
        return Err(message("a service has too many environment values"));
    }
    let mut names = HashSet::new();
    let mut out = Vec::new();
    for (key, value) in env {
        if !valid_env_name(key) || !names.insert(key.clone()) {
            return Err(message("invalid environment name"));
        }
        if value.len() > ENV_LIMIT || value.contains('\0') {
            return Err(message("invalid environment value"));
        }
        out.push((key.clone(), value.clone()));
    }
    Ok(out)
}

fn valid_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(ch) if ch.is_ascii_alphabetic() || ch == '_' => {}
        _ => return false,
    }
    name.len() <= 64 && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

fn project_dir(text: &str) -> Result<PathBuf, ServiceError> {
    if text.is_empty() || text.len() > 512 || text.contains('\0') {
        return Err(message("invalid project"));
    }
    let path = expand_home(text);
    let path = std::fs::canonicalize(&path)
        .map_err(|_| message("the project directory does not exist"))?;
    if !path.is_dir() {
        return Err(message("the project path is not a directory"));
    }
    Ok(path)
}

fn expand_home(text: &str) -> PathBuf {
    if let Some(rest) = text.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME")
    {
        return PathBuf::from(home).join(rest);
    }
    PathBuf::from(text)
}

fn restart_policy(text: &str) -> Result<RestartPolicy, ServiceError> {
    match text {
        "" | "on-failure" => Ok(RestartPolicy::OnFailure),
        "always" => Ok(RestartPolicy::Always),
        "never" => Ok(RestartPolicy::Never),
        _ => Err(message(
            "restart policy must be never, on-failure, or always",
        )),
    }
}

fn health(draft: Option<DraftHealth>) -> Result<Health, ServiceError> {
    let Some(draft) = draft else {
        return Ok(Health::Process {
            every: DEFAULT_EVERY,
        });
    };
    match draft {
        DraftHealth::Process { every } => Ok(Health::Process {
            every: every_or_default(&every)?,
        }),
        DraftHealth::Http { url, every } => {
            loopback_http(&url)?;
            Ok(Health::Http {
                url,
                every: every_or_default(&every)?,
            })
        }
        DraftHealth::Tcp { port, every } => {
            if let Some(port) = port
                && port == 0
            {
                return Err(message("invalid tcp port"));
            }
            Ok(Health::Tcp {
                port: match port {
                    Some(port) => TcpPort::Fixed(port),
                    None => TcpPort::Assigned,
                },
                every: every_or_default(&every)?,
            })
        }
        DraftHealth::Command { run, every } => Ok(Health::Command {
            run: valid_command(&run)?,
            every: every_or_default(&every)?,
        }),
    }
}

fn every_or_default(text: &str) -> Result<Duration, ServiceError> {
    if text.is_empty() {
        return Ok(DEFAULT_EVERY);
    }
    let (number, unit) = if let Some(rest) = text.strip_suffix("ms") {
        (rest, "ms")
    } else if let Some(rest) = text.strip_suffix('s') {
        (rest, "s")
    } else if let Some(rest) = text.strip_suffix('m') {
        (rest, "m")
    } else {
        return Err(message("invalid health interval"));
    };
    if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(message("invalid health interval"));
    }
    let value: u64 = number
        .parse()
        .map_err(|_| message("invalid health interval"))?;
    let duration = match unit {
        "ms" => Duration::from_millis(value),
        "s" => Duration::from_secs(value),
        "m" => Duration::from_secs(value.saturating_mul(60)),
        _ => return Err(message("invalid health interval")),
    };
    if duration < Duration::from_secs(1) || duration > Duration::from_secs(3600) {
        return Err(message("health interval must be from 1s to 1h"));
    }
    Ok(duration)
}

pub fn loopback_http(url: &str) -> Result<(), ServiceError> {
    let url = url.replace("${port}", "9");
    if url.len() > 2048 || url.chars().any(|ch| ch.is_control() || ch.is_whitespace()) {
        return Err(message("health url must be http on loopback"));
    }
    let Some(rest) = url.strip_prefix("http://") else {
        return Err(message("health url must be http on loopback"));
    };
    if rest.is_empty() || rest.contains('@') {
        return Err(message("health url must be http on loopback"));
    }
    let (host, tail) = if let Some(rest) = rest.strip_prefix('[') {
        let Some(end) = rest.find(']') else {
            return Err(message("health url must be http on loopback"));
        };
        (&rest[..end], &rest[end + 1..])
    } else {
        let end = rest.find([':', '/']).unwrap_or(rest.len());
        (&rest[..end], &rest[end..])
    };
    if host != "localhost" && host != "127.0.0.1" && host != "::1" {
        return Err(message("health url must be http on loopback"));
    }
    let tail = if let Some(after) = tail.strip_prefix(':') {
        let port_len = after.find('/').unwrap_or(after.len());
        let port = &after[..port_len];
        if port.is_empty() || !port.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(message("health url must be http on loopback"));
        }
        &after[port_len..]
    } else {
        tail
    };
    if !tail.is_empty() && !tail.starts_with('/') {
        return Err(message("health url must be http on loopback"));
    }
    Ok(())
}

pub(crate) fn command_line(run: &str, port: u16) -> String {
    apply_port(run, port)
}

pub(crate) fn health_target(health: &Health, port: u16) -> Health {
    match health {
        Health::Http { url, every } => Health::Http {
            url: apply_port(url, port),
            every: *every,
        },
        Health::Command { run, every } => Health::Command {
            run: apply_port(run, port),
            every: *every,
        },
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> String {
        match std::env::temp_dir().canonicalize() {
            Ok(path) => path.display().to_string(),
            Err(error) => panic!("{error}"),
        }
    }

    fn draft(name: &str) -> Draft {
        Draft::persistent(name, project(), "sleep 1")
    }

    #[test]
    fn a_bad_name_is_rejected() -> Result<(), String> {
        let error = match Spec::parse(draft("a/b")) {
            Ok(_) => return Err("the name was accepted".to_string()),
            Err(error) => error,
        };
        if error.to_string().contains("name") {
            Ok(())
        } else {
            Err(error.to_string())
        }
    }

    #[test]
    fn a_secret_handle_is_rejected() -> Result<(), String> {
        let mut draft = draft("api");
        draft.secret = true;
        let error = match Spec::parse(draft) {
            Ok(_) => return Err("the secret was accepted".to_string()),
            Err(error) => error,
        };
        if error.to_string().contains("secret") {
            Ok(())
        } else {
            Err(error.to_string())
        }
    }

    #[test]
    fn a_remote_health_url_is_rejected() -> Result<(), String> {
        let mut draft = draft("api");
        draft.health = Some(DraftHealth::Http {
            url: "http://example.com/health".to_string(),
            every: "10s".to_string(),
        });
        let error = match Spec::parse(draft) {
            Ok(_) => return Err("the url was accepted".to_string()),
            Err(error) => error,
        };
        if error.to_string().contains("loopback") {
            Ok(())
        } else {
            Err(error.to_string())
        }
    }

    #[test]
    fn a_cycle_is_rejected() -> Result<(), String> {
        let mut first = draft("api");
        first.depends_on = vec!["db".to_string()];
        let mut second = draft("db");
        second.depends_on = vec!["api".to_string()];
        let specs = vec![
            Spec::parse(first).map_err(|error| error.to_string())?,
            Spec::parse(second).map_err(|error| error.to_string())?,
        ];
        match validate_persistent(&specs) {
            Ok(()) => Err("the cycle was accepted".to_string()),
            Err(error) if error.to_string().contains("cycle") => Ok(()),
            Err(error) => Err(error.to_string()),
        }
    }

    #[test]
    fn a_shell_command_fails_to_load() {
        let mut draft = draft("api");
        draft.run = "sleep 1; rm -rf /".to_string();
        assert!(Spec::parse(draft).is_err());
    }

    #[test]
    fn port_substitution_touches_only_the_port_token() -> Result<(), String> {
        assert_eq!(apply_port("echo ${port} $HOME", 41000), "echo 41000 $HOME");
        let mut draft = draft("api");
        draft.run = "echo ${port}".to_string();
        draft.health = Some(DraftHealth::Http {
            url: "http://127.0.0.1:${port}/health".to_string(),
            every: "10s".to_string(),
        });
        let spec = Spec::parse(draft).map_err(|error| error.to_string())?;
        assert_eq!(apply_port(&spec.run, 41021), "echo 41021");
        let Health::Http { url, .. } = &spec.health else {
            panic!("health was not http");
        };
        if apply_port(url, 41021) != "http://127.0.0.1:41021/health" {
            return Err(apply_port(url, 41021));
        }
        Ok(())
    }
}
