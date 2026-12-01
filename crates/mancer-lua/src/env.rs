use crate::check::bounded;
use crate::error::LuaError;

const ENV_CAP: usize = 32;
const KEY_LIMIT: usize = 64;
const VALUE_LIMIT: usize = 4 * 1024;

const DENY: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "IFS",
    "PWD",
    "OLDPWD",
    "BASH_ENV",
    "ENV",
    "SHELLOPTS",
    "PS4",
    "PROMPT_COMMAND",
    "PYTHONPATH",
    "PYTHONSTARTUP",
    "PYTHONHOME",
    "NODE_OPTIONS",
    "NODE_PATH",
    "RUBYOPT",
    "RUBYLIB",
    "PERL5OPT",
    "PERL5LIB",
    "GIT_EXEC_PATH",
    "GIT_EXTERNAL_DIFF",
    "GIT_SSH_COMMAND",
    "LD_PRELOAD",
    "LD_LIBRARY_PATH",
    "LD_AUDIT",
    "LD_DEBUG",
    "LD_PROFILE",
    "DYLD_INSERT_LIBRARIES",
    "DYLD_LIBRARY_PATH",
    "DYLD_FORCE_FLAT_NAMESPACE",
    "MANCER_CONFIG",
    "HARN_HOME",
];

/// Returns true when `key` is safe to pass into an agent process.
pub fn env_key_allowed(key: &str) -> bool {
    (1..=KEY_LIMIT).contains(&key.len())
        && key
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_uppercase() || ch == '_')
        && key
            .chars()
            .all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == '_')
        && !key.starts_with("LD_")
        && !key.starts_with("DYLD_")
        && !DENY.contains(&key)
        && !key.contains("SECRET")
        && !key.contains("TOKEN")
        && !key.contains("PASSWORD")
        && !key.contains("CREDENTIAL")
        && !key.contains("KEY")
}

pub(crate) fn checked_env(pairs: Vec<(String, String)>) -> Result<Vec<(String, String)>, LuaError> {
    if pairs.len() > ENV_CAP {
        return Err(LuaError::Message("too many agent env entries".to_string()));
    }
    let mut kept = Vec::with_capacity(pairs.len());
    for (key, value) in pairs {
        if !env_key_allowed(&key) {
            return Err(LuaError::Message(format!(
                "agent env key {key} is not allowed"
            )));
        }
        bounded(&value, VALUE_LIMIT, "agent env value")?;
        if kept.iter().any(|(seen, _)| seen == &key) {
            return Err(LuaError::Message(format!("duplicate agent env key {key}")));
        }
        kept.push((key, value));
    }
    Ok(kept)
}
