use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::error::LuaError;

pub(super) struct ReadBatch {
    pub(super) files: Vec<(PathBuf, String)>,
    pub(super) issues: Vec<String>,
    pub(super) failed: BTreeSet<PathBuf>,
}

pub(super) fn read_files(config_dir: Option<&Path>) -> Result<Vec<(PathBuf, String)>, LuaError> {
    let batch = read_tree(config_dir, false)?;
    Ok(batch.files)
}

pub(super) fn read_files_lenient(config_dir: Option<&Path>) -> ReadBatch {
    match read_tree(config_dir, true) {
        Ok(batch) => batch,
        Err(error) => ReadBatch {
            files: Vec::new(),
            issues: vec![error.to_string()],
            failed: BTreeSet::new(),
        },
    }
}

fn read_tree(config_dir: Option<&Path>, lenient: bool) -> Result<ReadBatch, LuaError> {
    let mut batch = ReadBatch {
        files: Vec::new(),
        issues: Vec::new(),
        failed: BTreeSet::new(),
    };
    let Some(dir) = config_dir else {
        return Ok(batch);
    };
    if !dir.is_dir() {
        return note(
            lenient,
            &mut batch,
            None,
            LuaError::Message(format!("{} is not a config directory", dir.display())),
        )
        .map(|()| batch);
    }
    let config = dir.join("config.lua");
    if config.is_file() {
        push_source(&mut batch, &config, lenient)?;
    }
    let catalog = dir.join("agents.lua");
    if catalog.is_file() {
        push_source(&mut batch, &catalog, lenient)?;
    }
    push_dir(&mut batch, &dir.join("bots"), lenient)?;
    for relative in ["middleware", "automations", "services", "automations/agent"] {
        push_dir(&mut batch, &dir.join(relative), lenient)?;
    }
    Ok(batch)
}

fn push_dir(batch: &mut ReadBatch, dir: &Path, lenient: bool) -> Result<(), LuaError> {
    if !dir.is_dir() {
        return Ok(());
    }
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(source) => {
            return note(
                lenient,
                batch,
                Some(dir.to_path_buf()),
                LuaError::Io {
                    path: dir.to_path_buf(),
                    source,
                },
            );
        }
    };
    let mut paths = Vec::new();
    for entry in entries {
        match entry {
            Ok(entry) => {
                let path = entry.path();
                if path.extension().is_some_and(|ext| ext == "lua") {
                    paths.push(path);
                }
            }
            Err(source) => {
                note(
                    lenient,
                    batch,
                    Some(dir.to_path_buf()),
                    LuaError::Io {
                        path: dir.to_path_buf(),
                        source,
                    },
                )?;
            }
        }
    }
    paths.sort();
    for path in paths {
        push_source(batch, &path, lenient)?;
    }
    Ok(())
}

fn push_source(batch: &mut ReadBatch, path: &Path, lenient: bool) -> Result<(), LuaError> {
    match read_source(path) {
        Ok(file) => {
            batch.files.push(file);
            Ok(())
        }
        Err(error) => note(lenient, batch, Some(path.to_path_buf()), error),
    }
}

fn note(
    lenient: bool,
    batch: &mut ReadBatch,
    path: Option<PathBuf>,
    error: LuaError,
) -> Result<(), LuaError> {
    if let Some(path) = path {
        batch.failed.insert(path);
    }
    if lenient {
        batch.issues.push(error.to_string());
        Ok(())
    } else {
        Err(error)
    }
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
