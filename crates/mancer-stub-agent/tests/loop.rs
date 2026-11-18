//! The stub agent, the daemon, and the local socket.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use mancer_daemon::{Daemon, Settings};
use mancer_protocol::{Client, Decision, MemoryMarker, ProtocolError, ServerNotice, SessionId};

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Result<Self, ProtocolError> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let path =
            std::env::temp_dir().join(format!("mancer-{label}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&path).map_err(|source| ProtocolError::Io {
            path: path.clone(),
            source,
        })?;
        Ok(Self { path })
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn write_file(path: &Path, text: &str) -> Result<(), ProtocolError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|source| ProtocolError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    fs::write(path, text).map_err(|source| ProtocolError::Io {
        path: path.to_path_buf(),
        source,
    })
}

fn stub_agent() -> Result<String, String> {
    if let Ok(path) = std::env::var("CARGO_BIN_EXE_mancer_stub_agent") {
        return Ok(path);
    }
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let debug_dir = exe
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| "the test executable has no target directory".to_string())?;
    let path = debug_dir.join("mancer-stub-agent");
    if path.is_file() {
        Ok(path.display().to_string())
    } else {
        Err(format!("the stub agent is not at {}", path.display()))
    }
}

fn spawn(temp: &TempDir, config: &str, middleware: Option<&str>) -> Result<Daemon, String> {
    let config_dir = temp.path.join("config");
    write_file(&config_dir.join("config.lua"), config).map_err(|error| error.to_string())?;
    if let Some(middleware) = middleware {
        write_file(&config_dir.join("middleware/memory.lua"), middleware)
            .map_err(|error| error.to_string())?;
    }
    let project = temp.path.join("project");
    fs::create_dir_all(&project).map_err(|error| error.to_string())?;
    Daemon::spawn(Settings {
        agent: vec![stub_agent()?],
        config_dir: Some(config_dir),
        project,
        socket: temp.path.join("mancerd.sock"),
    })
    .map_err(|error| error.to_string())
}

fn run_prompt(
    client: &Client,
    session: &SessionId,
    text: &str,
    auto: Option<Decision>,
) -> Result<Vec<ServerNotice>, String> {
    std::thread::scope(|scope| {
        let waiter = scope.spawn(|| collect(client, session, auto));
        let prompt_result = client.prompt(session, text);
        let events = waiter
            .join()
            .map_err(|_| "the event thread stopped".to_string())?
            .map_err(|error| error.to_string())?;
        if let Err(error) = prompt_result {
            return Err(format!("{error}; events {events:?}"));
        }
        Ok(events)
    })
}

fn collect(
    client: &Client,
    session: &SessionId,
    auto: Option<Decision>,
) -> Result<Vec<ServerNotice>, ProtocolError> {
    let mut events = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        let Some(event) = client.wait_event(Duration::from_millis(200))? else {
            continue;
        };
        if let (Some(decision), ServerNotice::PermissionRequested { request }) = (auto, &event) {
            client.decide(session, &request.id, decision)?;
        }
        let ended = matches!(event, ServerNotice::TurnEnded);
        events.push(event);
        if ended {
            return Ok(events);
        }
    }
    Err(ProtocolError::Message(format!(
        "timed out waiting for the turn: {events:?}"
    )))
}

fn assistant(events: &[ServerNotice]) -> Option<&str> {
    events.iter().find_map(|event| match event {
        ServerNotice::Assistant { text } => Some(text.as_str()),
        _ => None,
    })
}

#[test]
fn allow_and_a_second_start_is_rejected() -> Result<(), String> {
    let temp = TempDir::new("allow").map_err(|error| error.to_string())?;
    let daemon = spawn(
        &temp,
        "mancer.permissions({ preset = \"balanced\", timeout = \"2s\", unanswered = \"deny\", fallback = \"me\" })\n",
        None,
    )?;
    let client = Client::connect(daemon.socket_path()).map_err(|error| error.to_string())?;
    let session = client.session_start().map_err(|error| error.to_string())?;
    match client.session_start() {
        Err(ProtocolError::Message(message)) if message.contains("already open") => {}
        Ok(_) => return Err("a second start succeeded".to_string()),
        Err(error) => return Err(error.to_string()),
    }
    let events = run_prompt(&client, &session, "run the command", Some(Decision::Allow))?;
    if assistant(&events) != Some("run the command") {
        return Err(format!("assistant text was {:?}", assistant(&events)));
    }
    Ok(())
}

#[test]
fn a_stub_agent_has_no_thread_list() -> Result<(), String> {
    let temp = TempDir::new("threads").map_err(|error| error.to_string())?;
    let daemon = spawn(
        &temp,
        "mancer.permissions({ preset = \"balanced\", fallback = \"me\" })\n",
        None,
    )?;
    let client = Client::connect(daemon.socket_path()).map_err(|error| error.to_string())?;
    let session = client.session_start().map_err(|error| error.to_string())?;
    match client.threads(&session) {
        Ok(rows) if rows.is_empty() => Ok(()),
        Ok(rows) => Err(format!("the stub returned {rows:?}")),
        Err(error) => Err(error.to_string()),
    }
}

#[test]
fn a_rule_denies_echo_without_asking() -> Result<(), String> {
    let temp = TempDir::new("deny").map_err(|error| error.to_string())?;
    let daemon = spawn(
        &temp,
        r#"
mancer.permissions({
  rules = {
    { kind = "execute", command = "echo hello", decide = "deny" },
  },
  fallback = "me",
})
"#,
        None,
    )?;
    let client = Client::connect(daemon.socket_path()).map_err(|error| error.to_string())?;
    let session = client.session_start().map_err(|error| error.to_string())?;
    let events = run_prompt(&client, &session, "hello", None)?;
    if events
        .iter()
        .any(|event| matches!(event, ServerNotice::PermissionRequested { .. }))
    {
        return Err("the deny rule asked the client".to_string());
    }
    if assistant(&events) != Some("hello was denied.") {
        return Err(format!("assistant text was {:?}", assistant(&events)));
    }
    Ok(())
}

#[test]
fn a_later_prompt_injects_recalled_memory() -> Result<(), String> {
    let temp = TempDir::new("memory").map_err(|error| error.to_string())?;
    let daemon = spawn(
        &temp,
        "mancer.permissions({ preset = \"balanced\", timeout = \"2s\", unanswered = \"deny\", fallback = \"me\" })\n",
        Some(
            r#"
return mancer.middleware({
  name = "memory",
  fail = "open",
  on_prompt = function(ctx, prompt)
    if ctx.agent.meta.nativeMemory then
      return prompt
    end
    local recalled = mancer.memory.recall(ctx.session, prompt.text)
    return prompt:prepend_context(recalled)
  end,
  on_turn_end = function(ctx, transcript)
    if ctx.agent.meta.nativeMemory then
      return
    end
    mancer.memory.ingest(ctx.session, transcript)
  end,
})
"#,
        ),
    )?;
    let client = Client::connect(daemon.socket_path()).map_err(|error| error.to_string())?;
    let session = client.session_start().map_err(|error| error.to_string())?;
    let first = run_prompt(
        &client,
        &session,
        "remember the invoice export",
        Some(Decision::Allow),
    )?;
    if !first.iter().any(|event| {
        matches!(
            event,
            ServerNotice::Memory {
                marker: MemoryMarker::Saved,
                ..
            }
        )
    }) {
        return Err(format!("the first turn did not save memory: {first:?}"));
    }
    let second = run_prompt(
        &client,
        &session,
        "what is the invoice export",
        Some(Decision::Allow),
    )?;
    if !second.iter().any(|event| {
        matches!(
            event,
            ServerNotice::Memory {
                marker: MemoryMarker::Injected,
                ..
            }
        )
    }) {
        return Err(format!("the second turn did not inject memory: {second:?}"));
    }
    Ok(())
}
