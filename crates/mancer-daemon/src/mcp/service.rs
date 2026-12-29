use super::action::{START_LOG_BYTES, START_WAIT};
use super::*;

/// Resolve a service project against the thread folder.
///
/// A relative path uses `base`. An absolute path stays absolute. The result is
/// canonical, so a later spawn does not depend on the daemon working directory.
pub(super) fn service_project(base: &Path, project: &str) -> Result<PathBuf, String> {
    if project.is_empty() || project.len() > 512 || project.contains('\0') {
        return Err("invalid project".to_string());
    }
    let raw = PathBuf::from(project);
    let joined = if raw.is_absolute() {
        raw
    } else {
        base.join(raw)
    };
    let real = std::fs::canonicalize(&joined)
        .map_err(|_| "the project directory does not exist".to_string())?;
    if !real.is_dir() {
        return Err("the project path is not a directory".to_string());
    }
    Ok(real)
}

/// Wait until the service leaves starting, then report the state and the port.
pub(super) async fn settled_service(parts: &McpParts, id: &str) -> Result<Value, String> {
    let deadline = tokio::time::Instant::now() + START_WAIT;
    let mut status = service_row(parts, id)?;
    let mut listening;
    loop {
        while matches!(
            status.state,
            mancer_services::State::Starting | mancer_services::State::BackingOff
        ) && tokio::time::Instant::now() < deadline
        {
            tokio::time::sleep(std::time::Duration::from_millis(40)).await;
            status = service_row(parts, id)?;
        }
        listening = port_listening(status.port).await;
        if status.state != mancer_services::State::Running || listening {
            break;
        }
        let listen_deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut left_running = false;
        while !listening
            && status.state == mancer_services::State::Running
            && tokio::time::Instant::now() < listen_deadline
            && tokio::time::Instant::now() < deadline
        {
            tokio::time::sleep(std::time::Duration::from_millis(40)).await;
            status = service_row(parts, id)?;
            listening = port_listening(status.port).await;
            left_running = status.state != mancer_services::State::Running;
        }
        if !left_running || tokio::time::Instant::now() >= deadline {
            break;
        }
    }
    status = service_row(parts, id)?;
    listening = port_listening(status.port).await;
    let logs = parts
        .services
        .supervisor
        .logs(id)
        .map_err(|error| error.to_string())?;
    let mut row = services::status_value(&status);
    let Some(object) = row.as_object_mut() else {
        return Err("service status was not an object".to_string());
    };
    object.insert("listening".to_string(), Value::Bool(listening));
    if status.state != mancer_services::State::Running || !listening {
        object.insert("logs".to_string(), Value::String(tail_logs(&logs)));
    }
    Ok(row)
}

pub(super) fn service_row(parts: &McpParts, id: &str) -> Result<mancer_services::Status, String> {
    parts
        .services
        .supervisor
        .list()
        .into_iter()
        .find(|status| status.id == id)
        .ok_or_else(|| "unknown service".to_string())
}

pub(super) async fn port_listening(port: u16) -> bool {
    let connect = tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port));
    matches!(
        tokio::time::timeout(std::time::Duration::from_millis(300), connect).await,
        Ok(Ok(_))
    )
}

pub(super) fn tail_logs(logs: &str) -> String {
    if logs.len() <= START_LOG_BYTES {
        return logs.to_string();
    }
    let mut start = logs.len() - START_LOG_BYTES;
    while start < logs.len() && !logs.is_char_boundary(start) {
        start += 1;
    }
    logs[start..].to_string()
}

pub(super) fn wrote(
    parts: &McpParts,
    tool: &str,
    target: &str,
    result: Result<Value, String>,
) -> Result<Value, String> {
    let ok = result.is_ok();
    parts.jobs.audit(tool, target, ok)?;
    result
}
