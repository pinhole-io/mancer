//! `service/set` changes the crash-restart policy of one service.
//!
//! Who can reach this: a local Unix socket client with an open session.
//! The worst input is an unknown service id. The protocol rejects an unknown policy.
//! A failure returns an error string and restores the Lua file it tried to edit.

use std::fs;
use std::path::{Path, PathBuf};

use mancer_lua::{Reload, Runtime, with_restart_policy};
use mancer_protocol::ServiceRestart;
use mancer_services::{Lifetime, RestartPolicy, Spec};

use super::{ServiceHost, io_message, refresh};

const SOURCE_DIRS: [&str; 6] = [
    "",
    "bots",
    "middleware",
    "automations",
    "services",
    "automations/agent",
];

pub(super) fn set(
    host: &ServiceHost,
    lua: &Runtime,
    id: &str,
    restart: ServiceRestart,
) -> Result<mancer_services::Status, String> {
    let policy = to_policy(restart);
    let spec = host
        .supervisor
        .spec(id)
        .map_err(|error| error.to_string())?;
    if matches!(spec.lifetime, Lifetime::Persistent) {
        persist(host, lua, &spec, policy)?;
    }
    host.supervisor
        .set_restart(id, policy)
        .map_err(|error| error.to_string())
}

pub(super) fn from_policy(policy: RestartPolicy) -> ServiceRestart {
    match policy {
        RestartPolicy::Never => ServiceRestart::Never,
        RestartPolicy::OnFailure => ServiceRestart::OnFailure,
        RestartPolicy::Always => ServiceRestart::Always,
    }
}

fn to_policy(restart: ServiceRestart) -> RestartPolicy {
    match restart {
        ServiceRestart::Never => RestartPolicy::Never,
        ServiceRestart::OnFailure => RestartPolicy::OnFailure,
        ServiceRestart::Always => RestartPolicy::Always,
    }
}

fn persist(
    host: &ServiceHost,
    lua: &Runtime,
    spec: &Spec,
    policy: RestartPolicy,
) -> Result<(), String> {
    let Some(dir) = host.config_dir.as_deref() else {
        return Err("there is no config directory".to_string());
    };
    if loaded_policy(lua, &spec.name)? == Some(policy) {
        return Ok(());
    }
    for path in sources(dir) {
        let Ok(before) = fs::read_to_string(&path) else {
            continue;
        };
        let Some(after) = with_restart_policy(&before, spec, policy) else {
            continue;
        };
        replace(&path, &after)?;
        let outcome = refresh(host, lua);
        let applied = matches!(outcome, Ok(Reload::Same | Reload::Applied))
            && loaded_policy(lua, &spec.name)? == Some(policy);
        if applied {
            return Ok(());
        }
        replace(&path, &before)?;
        let _ = refresh(host, lua);
        return Err(format!(
            "could not change the restart policy in {}",
            path.display()
        ));
    }
    Err(format!(
        "no editable mancer.service table defines {}",
        spec.name
    ))
}

fn loaded_policy(lua: &Runtime, name: &str) -> Result<Option<RestartPolicy>, String> {
    Ok(lua
        .services()
        .map_err(|error| error.to_string())?
        .into_iter()
        .find(|spec| spec.name == name)
        .map(|spec| spec.policy))
}

fn sources(dir: &Path) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for relative in SOURCE_DIRS {
        let folder = if relative.is_empty() {
            dir.to_path_buf()
        } else {
            dir.join(relative)
        };
        let Ok(entries) = fs::read_dir(folder) else {
            continue;
        };
        let mut found: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "lua"))
            .filter(|path| {
                !relative.is_empty() || path.ends_with("config.lua") || path.ends_with("agents.lua")
            })
            .collect();
        found.sort();
        paths.extend(found);
    }
    paths
}

fn replace(path: &Path, text: &str) -> Result<(), String> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| "invalid service file".to_string())?;
    let temp = path.with_file_name(format!(".{name}.tmp"));
    let permissions = fs::metadata(path)
        .map_err(|source| io_message(path, source))?
        .permissions();
    fs::write(&temp, text).map_err(|source| io_message(&temp, source))?;
    fs::set_permissions(&temp, permissions).map_err(|source| io_message(&temp, source))?;
    fs::rename(&temp, path).map_err(|source| io_message(path, source))
}
