use super::command::{
    command_argv, npm_command, npm_output, packed_tarball, resolve_program, sha512_base64,
};
use super::env_agent::{MODEL_ENV, PROCESS_ENV, copied_env, write_agent_env_file};
use super::flag::AdapterPin;
use super::thread_store::ensure_config_dir;
use super::*;

pub(crate) fn install_missing(
    roster: &Mutex<Roster>,
    desired: &[AgentSpec],
) -> Vec<(String, String)> {
    if lock(roster).from_cli {
        return Vec::new();
    }
    if let Err(error) = ensure_config_dir(roster) {
        return desired
            .iter()
            .map(|spec| (spec.name.clone(), error.clone()))
            .collect();
    }
    let current = {
        lock(roster)
            .entries
            .iter()
            .map(|entry| entry.spec.clone())
            .collect::<Vec<_>>()
    };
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

pub(super) fn adapter_pin(program: &str) -> Option<AdapterPin> {
    match program {
        "claude-agent-acp" => Some(AdapterPin {
            package: "@agentclientprotocol/claude-agent-acp",
            version: "0.108.1",
            integrity: "sha512-Qn1EjtmqJtEhwvMLfeWPZXLv9++hfM5dkAiVOTJEp28TBcebLR7Gypm7KGWAf1g7/ei1R3w3teOlMIl9f3+j4Q==",
        }),
        "codex-acp" => Some(AdapterPin {
            package: "@agentclientprotocol/codex-acp",
            version: "2.7.0",
            integrity: "sha512-fFFU/tV5DltBzN4cZIh5tJEWGTZFXbwHU7I5RxPkmrGraw3jhAIuvTeudYwK3wAbV311WgIi7qONl2I8uRV2jw==",
        }),
        _ => None,
    }
}

pub(super) fn ensure_program(program: &str) -> Result<(), String> {
    if resolve_program(program).is_some() {
        return Ok(());
    }
    let Some(pin) = adapter_pin(program) else {
        return Ok(());
    };
    install_adapter(&pin)?;
    if resolve_program(program).is_some() {
        Ok(())
    } else {
        Err(format!("{program} is not on PATH after npm install"))
    }
}

pub(super) fn install_adapter(pin: &AdapterPin) -> Result<(), String> {
    let npm = resolve_program("npm").ok_or_else(|| "npm is not available".to_string())?;
    let dir = std::env::temp_dir().join(format!("mancer-npm-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)
        .map_err(|error| format!("npm install {} failed: {error}", pin.package))?;
    let spec = format!("{}@{}", pin.package, pin.version);
    let packed = npm_output(&npm, &dir, &["pack", &spec, "--ignore-scripts"])?;
    if !packed.status.success() {
        return Err(format!("npm pack {spec} failed"));
    }
    let tarball = packed_tarball(&dir)?;
    let digest = sha512_base64(&tarball)?;
    let expected = pin
        .integrity
        .strip_prefix("sha512-")
        .unwrap_or(pin.integrity);
    if digest != expected {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(format!("npm integrity mismatch for {spec}"));
    }
    let mut child = npm_command(&npm)
        .args(["install", "-g", "--ignore-scripts"])
        .arg(&tarball)
        .current_dir(&dir)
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
                return Err(format!("npm install {spec} timed out"));
            }
            Err(error) => {
                let _ = reader.join();
                return Err(format!("npm install {spec} failed: {error}"));
            }
        }
    };
    let err = reader.join().unwrap_or_default();
    let _ = std::fs::remove_dir_all(&dir);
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

pub(super) fn launch_command(argv: &[String], env_file: Option<&Path>) -> Vec<String> {
    let exe = std::env::current_exe().ok();
    let name = exe
        .as_ref()
        .and_then(|path| path.file_name())
        .and_then(|name| name.to_str());
    let path = exe.as_ref().map(|path| path.to_string_lossy().into_owned());
    command_argv(
        name,
        path.as_deref(),
        argv,
        env_file.and_then(|path| path.to_str()),
        |key| std::env::var(key),
    )
}

pub(super) fn json_string(value: &str) -> String {
    let mut out = String::from("\"");
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            ch if ch.is_control() => out.push_str(&format!("\\u{:04x}", u32::from(ch))),
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}

pub(super) fn read_json_string(bytes: &[u8], index: &mut usize) -> Option<String> {
    while bytes.get(*index).is_some_and(u8::is_ascii_whitespace) {
        *index += 1;
    }
    if bytes.get(*index) != Some(&b'"') {
        return None;
    }
    *index += 1;
    let mut raw = Vec::new();
    while let Some(byte) = bytes.get(*index).copied() {
        *index += 1;
        match byte {
            b'"' => return String::from_utf8(raw).ok(),
            b'\\' => {
                let next = bytes.get(*index).copied()?;
                *index += 1;
                match next {
                    b'"' => raw.push(b'"'),
                    b'\\' => raw.push(b'\\'),
                    b'n' => raw.push(b'\n'),
                    b'r' => raw.push(b'\r'),
                    _ => return None,
                }
            }
            byte if byte < 0x20 => return None,
            byte => raw.push(byte),
        }
    }
    None
}

pub(super) fn agent_environment(
    lookup: fn(&str) -> Result<String, std::env::VarError>,
) -> Vec<(String, String)> {
    let mut names = Vec::with_capacity(PROCESS_ENV.len() + MODEL_ENV.len());
    names.extend_from_slice(PROCESS_ENV);
    names.extend_from_slice(MODEL_ENV);
    copied_env(&names, lookup)
}

pub(super) async fn launch(
    spec: &AgentSpec,
    project: &Path,
    folder: &Path,
    decide: &Decide,
    ask: &AskText,
    mcp: Option<McpCommand>,
) -> Result<Brain, String> {
    if spec.argv.is_empty() {
        let session = Session::open(folder)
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
    let env_file = if spec.env.is_empty() {
        None
    } else {
        Some(write_agent_env_file(&spec.env)?)
    };
    if env_file.is_some()
        && std::env::current_exe()
            .ok()
            .and_then(|path| path.file_name().map(|name| name.to_os_string()))
            .as_deref()
            != Some(std::ffi::OsStr::new("mancerd"))
    {
        return Err("agent env needs the mancerd clean-env wrapper".to_string());
    }
    let argv = launch_command(&argv, env_file.as_deref());
    let decide = Arc::clone(decide);
    let ask = Arc::clone(ask);
    let agent_name = spec.name.clone();
    let question_agent = agent_name.clone();
    let folder_cb = folder.to_path_buf();
    let question_folder = folder_cb.clone();
    let thread_slot = Arc::new(Mutex::new(String::new()));
    let thread_cb = Arc::clone(&thread_slot);
    let question_thread = Arc::clone(&thread_slot);
    let system = mancer_acp::compose_system(&spec.system);
    let handle = AgentHandle::launch(
        argv,
        project.to_path_buf(),
        mcp,
        system,
        move |permission| {
            let thread_id = thread_cb
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .clone();
            decide(&agent_name, &thread_id, &folder_cb, permission)
        },
        move |question| {
            let thread_id = question_thread
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .clone();
            ask(&question_agent, &thread_id, &question_folder, question)
        },
    )
    .await
    .map_err(|error| cap(&error.to_string()))?;
    Ok(Brain::Acp {
        handle,
        thread_slot,
    })
}

pub(super) async fn release(mut entry: Entry) {
    for live in std::mem::take(&mut entry.threads) {
        release_brain(live.brain).await;
    }
}

pub(crate) async fn release_brain(brain: Arc<Brain>) {
    match Arc::try_unwrap(brain) {
        Ok(Brain::Harn(session)) => session.shutdown().await,
        Ok(Brain::Acp { .. }) => {}
        Err(shared) => drop(shared),
    }
}

pub(crate) fn utc_stamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    format_unix(secs)
}

pub(super) fn format_unix(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let tod = secs % 86_400;
    let hour = tod / 3_600;
    let minute = (tod % 3_600) / 60;
    let second = tod % 60;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

pub(super) fn civil_from_days(mut z: i64) -> (i32, u32, u32) {
    z += 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { year + 1 } else { year };
    (year as i32, month as u32, day as u32)
}

pub(super) fn lua_string(text: &str) -> String {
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

pub(super) fn lock(roster: &Mutex<Roster>) -> std::sync::MutexGuard<'_, Roster> {
    roster.lock().unwrap_or_else(|poison| poison.into_inner())
}
