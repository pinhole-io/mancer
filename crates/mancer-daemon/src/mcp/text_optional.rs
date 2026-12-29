use super::mcp_serve::{accept_mcp, bind_mcp};
use super::*;

pub(crate) fn start(
    path: PathBuf,
    cancel: CancellationToken,
    handle: &Handle,
    parts: McpParts,
) -> Result<JoinHandle<()>, DaemonError> {
    let std_listener = bind_mcp(&path)?;
    std_listener
        .set_nonblocking(true)
        .map_err(|source| DaemonError::Io {
            path: path.clone(),
            source,
        })?;
    let runtime_handle = handle.clone();
    Ok(handle.spawn(async move {
        let Ok(listener) = tokio::net::UnixListener::from_std(std_listener) else {
            return;
        };
        accept_mcp(listener, cancel, runtime_handle, parts).await;
    }))
}

pub(super) fn text(args: &Value, key: &str) -> Result<String, String> {
    let Some(value) = args.get(key).and_then(Value::as_str) else {
        return Err(format!("missing {key}"));
    };
    if value.is_empty() || value.contains(['\n', '\r', '\0']) {
        return Err(format!("invalid {key}"));
    }
    Ok(value.to_string())
}

pub(super) fn optional_text(args: &Value, key: &str) -> Result<Option<String>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => {
            let trimmed = value.trim();
            if trimmed.is_empty() || trimmed.contains(['\n', '\r', '\0']) {
                return Err(format!("invalid {key}"));
            }
            Ok(Some(trimmed.to_string()))
        }
        Some(_) => Err(format!("invalid {key}")),
    }
}

pub(super) fn body(args: &Value, key: &str) -> Result<String, String> {
    let Some(value) = args.get(key).and_then(Value::as_str) else {
        return Err(format!("missing {key}"));
    };
    if value.is_empty() || value.len() > 4_096 || value.contains('\0') {
        return Err(format!("invalid {key}"));
    }
    Ok(value.to_string())
}
