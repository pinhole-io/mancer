use std::fs;
use std::path::{Path, PathBuf};

use crate::error::LuaError;

pub(super) fn read_files(config_dir: Option<&Path>) -> Result<Vec<(PathBuf, String)>, LuaError> {
    let Some(dir) = config_dir else {
        return Ok(Vec::new());
    };
    if !dir.is_dir() {
        return Err(LuaError::Message(format!(
            "{} is not a config directory",
            dir.display()
        )));
    }
    let mut files = Vec::new();
    let config = dir.join("config.lua");
    if config.is_file() {
        files.push(read_source(&config)?);
    }
    let catalog = dir.join("agents.lua");
    if catalog.is_file() {
        files.push(read_source(&catalog)?);
    }
    push_dir(&mut files, &dir.join("bots"))?;
    let middleware = dir.join("middleware");
    if middleware.is_dir() {
        let mut paths = Vec::new();
        for entry in fs::read_dir(&middleware).map_err(|source| LuaError::Io {
            path: middleware.clone(),
            source,
        })? {
            let entry = entry.map_err(|source| LuaError::Io {
                path: middleware.clone(),
                source,
            })?;
            let path = entry.path();
            if path.extension().is_some_and(|ext| ext == "lua") {
                paths.push(path);
            }
        }
        paths.sort();
        for path in paths {
            files.push(read_source(&path)?);
        }
    }
    let automations = dir.join("automations");
    if automations.is_dir() {
        let mut paths = Vec::new();
        for entry in fs::read_dir(&automations).map_err(|source| LuaError::Io {
            path: automations.clone(),
            source,
        })? {
            let entry = entry.map_err(|source| LuaError::Io {
                path: automations.clone(),
                source,
            })?;
            let path = entry.path();
            if path.extension().is_some_and(|ext| ext == "lua") {
                paths.push(path);
            }
        }
        paths.sort();
        for path in paths {
            files.push(read_source(&path)?);
        }
    }
    for relative in ["services", "automations/agent"] {
        let dir = dir.join(relative);
        if !dir.is_dir() {
            continue;
        }
        let mut paths = Vec::new();
        for entry in fs::read_dir(&dir).map_err(|source| LuaError::Io {
            path: dir.clone(),
            source,
        })? {
            let entry = entry.map_err(|source| LuaError::Io {
                path: dir.clone(),
                source,
            })?;
            let path = entry.path();
            if path.extension().is_some_and(|ext| ext == "lua") {
                paths.push(path);
            }
        }
        paths.sort();
        for path in paths {
            files.push(read_source(&path)?);
        }
    }
    Ok(files)
}

fn push_dir(files: &mut Vec<(PathBuf, String)>, dir: &Path) -> Result<(), LuaError> {
    if !dir.is_dir() {
        return Ok(());
    }
    let mut paths = Vec::new();
    for entry in fs::read_dir(dir).map_err(|source| LuaError::Io {
        path: dir.to_path_buf(),
        source,
    })? {
        let entry = entry.map_err(|source| LuaError::Io {
            path: dir.to_path_buf(),
            source,
        })?;
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "lua") {
            paths.push(path);
        }
    }
    paths.sort();
    for path in paths {
        files.push(read_source(&path)?);
    }
    Ok(())
}

fn read_source(path: &Path) -> Result<(PathBuf, String), LuaError> {
    let text = fs::read_to_string(path).map_err(|source| LuaError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    if text.len() > 64 * 1024 {
        return Err(LuaError::Message(format!(
            "{} is larger than 64 KiB",
            path.display()
        )));
    }
    Ok((path.to_path_buf(), text))
}
