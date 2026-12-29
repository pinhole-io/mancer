use super::*;

pub(super) fn valid_name(name: &str) -> Result<String, ServiceError> {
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

pub(super) fn valid_command(run: &str) -> Result<String, ServiceError> {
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

pub(super) fn valid_env(env: &[(String, String)]) -> Result<Vec<(String, String)>, ServiceError> {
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

pub(super) fn valid_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(ch) if ch.is_ascii_alphabetic() || ch == '_' => {}
        _ => return false,
    }
    name.len() <= 64 && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

pub(super) fn project_dir(text: &str) -> Result<PathBuf, ServiceError> {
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

pub(super) fn expand_home(text: &str) -> PathBuf {
    if let Some(rest) = text.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME")
    {
        return PathBuf::from(home).join(rest);
    }
    PathBuf::from(text)
}

pub(super) fn restart_policy(text: &str) -> Result<RestartPolicy, ServiceError> {
    match text {
        "" | "on-failure" => Ok(RestartPolicy::OnFailure),
        "always" => Ok(RestartPolicy::Always),
        "never" => Ok(RestartPolicy::Never),
        _ => Err(message(
            "restart policy must be never, on-failure, or always",
        )),
    }
}

pub(super) fn health(draft: Option<DraftHealth>) -> Result<Health, ServiceError> {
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

pub(super) fn every_or_default(text: &str) -> Result<Duration, ServiceError> {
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
