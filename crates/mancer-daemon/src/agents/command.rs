use super::env_agent::{ARGV_ENV, copied_env};
use super::*;

pub(super) fn npm_command(npm: &Path) -> std::process::Command {
    let mut command = std::process::Command::new(npm);
    command.env_clear();
    if let Some(path) = std::env::var_os("PATH") {
        command.env("PATH", path);
    }
    if let Some(home) = std::env::var_os("HOME") {
        command.env("HOME", home);
    }
    command
}

pub(super) fn npm_output(
    npm: &Path,
    dir: &Path,
    args: &[&str],
) -> Result<std::process::Output, String> {
    npm_command(npm)
        .args(args)
        .current_dir(dir)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|error| format!("npm is not available: {error}"))
}

pub(super) fn packed_tarball(dir: &Path) -> Result<PathBuf, String> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(|error| format!("npm pack failed: {error}"))? {
        let entry = entry.map_err(|error| format!("npm pack failed: {error}"))?;
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "tgz") {
            found.push(path);
        }
    }
    if found.len() == 1 {
        Ok(found.remove(0))
    } else {
        Err("npm pack did not write one tarball".to_string())
    }
}

pub(super) fn sha512_base64(path: &Path) -> Result<String, String> {
    let digest = std::process::Command::new("openssl")
        .args(["dgst", "-sha512", "-binary"])
        .arg(path)
        .output()
        .map_err(|error| format!("openssl is not available: {error}"))?;
    if !digest.status.success() {
        return Err("openssl could not hash the npm tarball".to_string());
    }
    let encoded = std::process::Command::new("base64")
        .arg("-w0")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .map_err(|error| format!("base64 is not available: {error}"))?;
    use std::io::Write;
    let mut child = encoded;
    child
        .stdin
        .as_mut()
        .ok_or_else(|| "base64 stdin closed".to_string())?
        .write_all(&digest.stdout)
        .map_err(|error| format!("base64 failed: {error}"))?;
    let output = child
        .wait_with_output()
        .map_err(|error| format!("base64 failed: {error}"))?;
    if !output.status.success() {
        return Err("base64 failed".to_string());
    }
    String::from_utf8(output.stdout)
        .map(|text| text.trim().to_string())
        .map_err(|_| "base64 returned invalid text".to_string())
}

pub(super) fn command_argv(
    exe_name: Option<&str>,
    exe_path: Option<&str>,
    argv: &[String],
    env_file: Option<&str>,
    lookup: fn(&str) -> Result<String, std::env::VarError>,
) -> Vec<String> {
    if exe_name == Some("mancerd")
        && let Some(path) = exe_path.filter(|path| !path.is_empty())
    {
        let mut wrapped = Vec::with_capacity(argv.len() + 5);
        wrapped.push(path.to_string());
        wrapped.push("--clean-env".to_string());
        if let Some(file) = env_file.filter(|file| !file.is_empty()) {
            wrapped.push("--env-file".to_string());
            wrapped.push(file.to_string());
        }
        wrapped.push("--".to_string());
        wrapped.extend(argv.iter().cloned());
        return wrapped;
    }
    let mut clean = vec!["/usr/bin/env".to_string(), "-i".to_string()];
    for (key, value) in copied_env(ARGV_ENV, lookup) {
        clean.push(format!("{key}={value}"));
    }
    clean.extend(argv.iter().cloned());
    clean
}

/// The stdio proxy for this daemon. A missing binary leaves the session without it.
pub(crate) fn mancer_command(socket: &Path) -> Option<McpCommand> {
    let command = locate_mancer_mcp(std::env::current_exe().ok().as_deref(), |name| {
        resolve_program(name)
    })?;
    if !command.is_absolute() {
        return None;
    }
    Some(McpCommand {
        command,
        socket: socket.to_path_buf(),
    })
}

pub(super) fn locate_mancer_mcp(
    exe: Option<&Path>,
    on_path: impl Fn(&str) -> Option<PathBuf>,
) -> Option<PathBuf> {
    if let Some(exe) = exe
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join("mancer-mcp");
        if sibling.is_file() {
            return Some(sibling);
        }
    }
    on_path("mancer-mcp")
}

pub(super) fn resolve_program(program: &str) -> Option<PathBuf> {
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

pub(super) fn search_path(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).find_map(|dir| {
        let candidate = dir.join(program);
        candidate.is_file().then_some(candidate)
    })
}

pub(super) fn npm_global_bin() -> Option<PathBuf> {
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

pub(super) fn record(spec: AgentSpec) -> Entry {
    let error = ready_error(&spec);
    Entry {
        spec,
        threads: Vec::new(),
        error,
    }
}

pub(super) fn ready_error(spec: &AgentSpec) -> String {
    let Some(program) = spec.argv.first() else {
        return String::new();
    };
    if resolve_program(program).is_some() {
        String::new()
    } else {
        format!("{program} is not installed")
    }
}
