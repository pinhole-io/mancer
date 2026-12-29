use super::install_launch::{agent_environment, json_string, read_json_string};
use super::*;

pub(super) const PROCESS_ENV: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TMPDIR",
    "TERM",
    "XDG_RUNTIME_DIR",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_CACHE_HOME",
    "HARN_HOME",
];

pub(super) const MODEL_ENV: &[&str] = &[
    "SUPERGLUE_GATEWAY_KEY",
    "SUPERGLUE_GATEWAY_URL",
    "SUPERGLUE_GATEWAY_ORIGIN_URL",
    "SUPERGLUE_GATEWAY_MODELS_URL",
    "OPENAI_API_KEY",
    "OPENAI_BASE_URL",
    "ANTHROPIC_API_KEY",
    "XAI_API_KEY",
    "GROQ_API_KEY",
    "OPENROUTER_API_KEY",
    "OPENROUTER_GATEWAY_KEY",
    "RUNINFRA_GATEWAY_KEY",
    "VERCEL_GATEWAY_KEY",
    "AWS_BEARER_TOKEN_BEDROCK",
    "BEDROCK_API_KEY",
    "BEDROCK_BASE_URL",
    "AWS_REGION",
    "AWS_DEFAULT_REGION",
    "TYPESAFE_API_KEY",
    "TYPESAFE_BASE_URL",
];

pub(super) const ARGV_ENV: &[&str] = &["PATH", "HOME", "USER", "LANG", "TMPDIR"];

pub(crate) fn exec_clean_agent_env() -> ! {
    let mut args = std::env::args_os();
    let _program = args.next();
    let _flag = args.next();
    let mut env_file = None;
    let marker = args.next();
    if marker.as_deref() == Some(std::ffi::OsStr::new("--env-file")) {
        env_file = args.next();
        let separator = args.next();
        if separator.as_deref() != Some(std::ffi::OsStr::new("--")) {
            eprintln!("mancerd: clean env needs -- before the command");
            std::process::exit(1);
        }
    } else if marker.as_deref() != Some(std::ffi::OsStr::new("--")) {
        eprintln!("mancerd: clean env needs -- before the command");
        std::process::exit(1);
    }
    let Some(program) = args.next().filter(|program| !program.is_empty()) else {
        eprintln!("mancerd: clean env needs a command");
        std::process::exit(1);
    };
    let extra = env_file
        .as_deref()
        .map(Path::new)
        .map(read_agent_env_file)
        .unwrap_or_default();
    let mut command = std::process::Command::new(program);
    command.args(args);
    command.env_clear();
    for (key, value) in agent_environment(|key| std::env::var(key)) {
        command.env(key, value);
    }
    for (key, value) in extra {
        command.env(key, value);
    }
    let error = {
        use std::os::unix::process::CommandExt;
        command.exec()
    };
    eprintln!("mancerd: the agent did not start: {error}");
    std::process::exit(1);
}

pub(super) fn write_agent_env_file(env: &[(String, String)]) -> Result<PathBuf, String> {
    for (key, value) in env {
        if !mancer_lua::env_key_allowed(key) || value.contains('\0') || value.len() > 4 * 1024 {
            return Err("agent env was rejected".to_string());
        }
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let path =
        std::env::temp_dir().join(format!("mancer-agent-env-{}-{nanos}", std::process::id()));
    let mut body = String::from("[\n");
    for (key, value) in env {
        body.push_str("  [");
        body.push_str(&json_string(key));
        body.push(',');
        body.push_str(&json_string(value));
        body.push_str("],\n");
    }
    body.push_str("]\n");
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(&path)
            .map_err(|error| format!("failed to write the agent env file: {error}"))?;
        file.write_all(body.as_bytes())
            .map_err(|error| format!("failed to write the agent env file: {error}"))?;
    }
    Ok(path)
}

pub(super) fn read_agent_env_file(path: &Path) -> Vec<(String, String)> {
    let bytes = {
        use std::os::unix::fs::OpenOptionsExt;
        const O_NOFOLLOW: i32 = 0x20000;
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(O_NOFOLLOW)
            .open(path);
        let Ok(file) = file else {
            let _ = std::fs::remove_file(path);
            return Vec::new();
        };
        let meta = file.metadata().ok();
        let allowed = meta
            .as_ref()
            .is_some_and(|meta| meta.mode() & 0o777 == 0o600);
        let mut bytes = Vec::new();
        if allowed && meta.as_ref().is_some_and(|meta| meta.len() <= 256 * 1024) {
            use std::io::Read;
            let mut file = file;
            let _ = file.read_to_end(&mut bytes);
        }
        let _ = std::fs::remove_file(path);
        if !allowed {
            return Vec::new();
        }
        bytes
    };
    let Ok(text) = String::from_utf8(bytes) else {
        return Vec::new();
    };
    parse_env_pairs(&text)
        .into_iter()
        .filter(|(key, value)| {
            mancer_lua::env_key_allowed(key) && !value.contains('\0') && value.len() <= 4 * 1024
        })
        .collect()
}

pub(super) fn parse_env_pairs(text: &str) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    let bytes = text.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'[' {
            index += 1;
            if bytes.get(index) == Some(&b'"') {
                let Some(key) = read_json_string(bytes, &mut index) else {
                    break;
                };
                if bytes.get(index) == Some(&b',') {
                    index += 1;
                }
                let Some(value) = read_json_string(bytes, &mut index) else {
                    break;
                };
                pairs.push((key, value));
            }
        } else {
            index += 1;
        }
    }
    pairs
}

pub(super) fn copied_env(
    names: &[&str],
    lookup: fn(&str) -> Result<String, std::env::VarError>,
) -> Vec<(String, String)> {
    names
        .iter()
        .filter_map(|key| {
            let value = lookup(key).ok()?;
            if value.is_empty() || value.contains('\0') {
                return None;
            }
            Some(((*key).to_string(), value))
        })
        .collect()
}
