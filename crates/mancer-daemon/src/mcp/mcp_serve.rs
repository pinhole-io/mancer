use super::action::{automation_action, review_action, service_action, session_action};
use super::*;

pub(super) fn bind_mcp(path: &Path) -> Result<UnixListener, DaemonError> {
    if let Some(parent) = path.parent() {
        let parent = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        };
        prepare_socket_dir(parent)?;
    }
    replace_socket(path)?;
    let listener = UnixListener::bind(path).map_err(|source| DaemonError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    chmod_socket(path)?;
    Ok(listener)
}

pub(super) async fn accept_mcp(
    listener: tokio::net::UnixListener,
    cancel: CancellationToken,
    handle: Handle,
    parts: McpParts,
) {
    let mut tasks = JoinSet::new();
    loop {
        tokio::select! {
            biased;
            () = cancel.cancelled() => break,
            accepted = listener.accept() => {
                let Ok((stream, _)) = accepted else {
                    break;
                };
                let parts = parts.clone();
                let handle = handle.clone();
                tasks.spawn(async move {
                    let _ = serve_mcp(stream, parts, handle).await;
                });
            }
        }
    }
    tasks.abort_all();
}

pub(super) async fn serve_mcp(
    stream: tokio::net::UnixStream,
    mut parts: McpParts,
    handle: Handle,
) -> Result<(), String> {
    let (read, write) = tokio::io::split(stream);
    let mut reader = tokio::io::BufReader::new(read);
    let line = read_first_line(&mut reader).await?;
    let replay = if line.trim_start().starts_with('{') {
        line.into_bytes()
    } else if let Some(folder) = parse_mcp_folder_line(&line) {
        let folder = std::fs::canonicalize(&folder)
            .map_err(|_| "the thread folder does not exist".to_string())?;
        if !folder.is_dir() {
            return Err("the thread folder is not a directory".to_string());
        }
        parts.project = folder;
        Vec::new()
    } else {
        return Err("the MCP connection folder is invalid".to_string());
    };
    let server = build_server(&parts, handle);
    server
        .serve_rw(
            Prefixed {
                head: replay,
                pos: 0,
                inner: reader,
            },
            write,
        )
        .await
        .map_err(|error| error.to_string())
}

pub(super) async fn read_first_line<R>(reader: &mut R) -> Result<String, String>
where
    R: tokio::io::AsyncBufRead + Unpin,
{
    use tokio::io::AsyncBufReadExt;
    let mut line = Vec::new();
    loop {
        let buf = reader.fill_buf().await.map_err(|error| error.to_string())?;
        if buf.is_empty() {
            return Err("the MCP connection closed".to_string());
        }
        if let Some(end) = buf.iter().position(|byte| *byte == b'\n') {
            line.extend_from_slice(&buf[..=end]);
            reader.consume(end + 1);
            break;
        }
        line.extend_from_slice(buf);
        let taken = buf.len();
        reader.consume(taken);
        if line.len() > MAX_FRAME_BYTES {
            return Err("the MCP connection line is too long".to_string());
        }
    }
    if line.len() > MAX_FRAME_BYTES {
        return Err("the MCP connection line is too long".to_string());
    }
    String::from_utf8(line).map_err(|_| "the MCP connection line is not text".to_string())
}

impl<R> tokio::io::AsyncRead for Prefixed<R>
where
    R: tokio::io::AsyncRead + Unpin,
{
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        if self.pos < self.head.len() {
            let start = self.pos;
            let n = (self.head.len() - start).min(buf.remaining());
            buf.put_slice(&self.head[start..start + n]);
            self.pos += n;
            return std::task::Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

pub(super) fn build_server(parts: &McpParts, handle: Handle) -> ToolServer {
    let mut server = ToolServer::new("mancer");
    for tool in TOOLS {
        let parts = parts.clone();
        let tool_name = tool.name.to_string();
        let rt_handle = handle.clone();
        server = server.tool(ToolDef {
            name: tool.name.to_string(),
            description: tool.description.to_string(),
            input_schema: schema(tool),
            call: Arc::new(move |args| {
                block_on_safe(&rt_handle, dispatch_async(&parts, &tool_name, &args))
            }),
        });
    }
    server
}

pub(super) fn schema(tool: &CatalogTool) -> Map<String, Value> {
    let mut properties = Map::new();
    properties.insert(
        "action".to_string(),
        serde_json::json!({
            "type": "string",
            "enum": tool.actions,
        }),
    );
    for field in tool.fields {
        let kind = match field.kind {
            FieldKind::Text => "string",
            FieldKind::Bool => "boolean",
        };
        let mut property = serde_json::json!({ "type": kind });
        if let Some(description) = field_description(tool.name, field.name) {
            property["description"] = Value::String(description.to_string());
        }
        properties.insert(field.name.to_string(), property);
    }
    let mut map = Map::new();
    map.insert("type".to_string(), Value::String("object".to_string()));
    map.insert("properties".to_string(), Value::Object(properties));
    map.insert("additionalProperties".to_string(), Value::Bool(false));
    map.insert(
        "required".to_string(),
        Value::Array(vec![Value::String("action".to_string())]),
    );
    map
}

pub(super) fn field_description(tool: &str, field: &str) -> Option<&'static str> {
    match (tool, field) {
        ("services", "id") => Some(
            "Service id from status, for example local/api. Required for logs, stop, restart, persist, and delete.",
        ),
        ("services", "name") => Some("Service name for start."),
        ("services", "project") => {
            Some("Directory the command runs in. A relative path is the thread folder.")
        }
        ("services", "run") => Some(
            "Program and arguments for start. Write ${port} where the process must bind. The desk replaces ${port} with the assigned port. Do not write $PORT.",
        ),
        ("automations", "agent") => {
            Some("Owner name written on the job file. remove must pass this same agent.")
        }
        ("automations", "target") => Some(
            "Agent that runs the prompt: mine, chief, an agent name, or bot:<id>. Omit this to use agent.",
        ),
        ("automations", "kind") => Some("schedule or event."),
        ("automations", "when") => {
            Some("Schedule text when kind is schedule. Event name when kind is event.")
        }
        ("automations", "worktree") => Some("True runs the prompt in a worktree."),
        _ => None,
    }
}

pub(super) async fn dispatch_async(
    parts: &McpParts,
    name: &str,
    args: &Value,
) -> Result<Value, String> {
    match name {
        "services" => service_action(parts, args).await,
        "automations" => automation_action(parts, args).await,
        "sessions" => session_action(parts, args).await,
        "reviews" => review_action(parts, args).await,
        _ => Err(format!("unknown tool {name}")),
    }
}
