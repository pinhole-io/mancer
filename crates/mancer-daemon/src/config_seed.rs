//! Create a missing config directory and write the starter Lua files.
//!
//! Who can reach this: the user who starts `mancerd`.
//! The worst input is a `--config` path that is a file.
//! A failure returns that path and does not write a secret.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use crate::DaemonError;

const DEFAULT_CONFIG_LUA: &str = include_str!("../../../examples/config/config.lua");
const DEFAULT_AGENTS_LUA: &str = include_str!("../../../examples/config/agents.lua");
const DEFAULT_MEMORY_LUA: &str = include_str!("../../../examples/config/middleware/memory.lua");
const DEFAULT_WEEKLY_IDEAS_LUA: &str =
    include_str!("../../../examples/config/automations/weekly-ideas.lua");

/// Create `dir` when it is missing, then write the starter files.
///
/// An existing directory is left as it is. A path that is not a directory is an error.
pub(crate) fn prepare_config_dir(dir: &Path) -> Result<(), DaemonError> {
    if dir.is_dir() {
        return Ok(());
    }
    if dir.symlink_metadata().is_ok() {
        return Err(DaemonError::Message(format!(
            "{} is not a config directory",
            dir.display()
        )));
    }
    let parent_existed = dir.parent().is_some_and(|parent| parent.exists());
    fs::create_dir_all(dir).map_err(|source| DaemonError::Io {
        path: dir.to_path_buf(),
        source,
    })?;
    set_private(dir)?;
    if !parent_existed && let Some(parent) = dir.parent() {
        set_private(parent)?;
    }
    if let Err(error) = write_defaults(dir) {
        let _ = fs::remove_dir_all(dir);
        return Err(error);
    }
    Ok(())
}

fn write_defaults(dir: &Path) -> Result<(), DaemonError> {
    write_new(&dir.join("config.lua"), DEFAULT_CONFIG_LUA)?;
    write_new(&dir.join("agents.lua"), DEFAULT_AGENTS_LUA)?;
    write_new(
        &dir.join("middleware").join("memory.lua"),
        DEFAULT_MEMORY_LUA,
    )?;
    write_new(
        &dir.join("automations").join("weekly-ideas.lua"),
        DEFAULT_WEEKLY_IDEAS_LUA,
    )?;
    Ok(())
}

fn write_new(path: &Path, body: &str) -> Result<(), DaemonError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|source| DaemonError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
        set_private(parent)?;
    }
    let mut file = match OpenOptions::new().write(true).create_new(true).open(path) {
        Ok(file) => file,
        Err(source) if source.kind() == std::io::ErrorKind::AlreadyExists => return Ok(()),
        Err(source) => {
            return Err(DaemonError::Io {
                path: path.to_path_buf(),
                source,
            });
        }
    };
    file.write_all(body.as_bytes())
        .map_err(|source| DaemonError::Io {
            path: path.to_path_buf(),
            source,
        })?;
    file.set_permissions(fs::Permissions::from_mode(0o600))
        .map_err(|source| DaemonError::Io {
            path: path.to_path_buf(),
            source,
        })?;
    Ok(())
}

fn set_private(path: &Path) -> Result<(), DaemonError> {
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).map_err(|source| DaemonError::Io {
        path: path.to_path_buf(),
        source,
    })
}

#[cfg(test)]
mod tests {
    use super::prepare_config_dir;
    use mancer_lua::{InMemoryStore, Runtime};
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Arc;

    #[test]
    fn a_missing_directory_receives_the_starter_files() {
        let root = std::env::temp_dir().join(format!(
            "mancer-config-seed-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&root);
        let dir = root.join("config");
        prepare_config_dir(&dir).unwrap_or_else(|error| panic!("create config dir: {error:?}"));

        let mode = fs::metadata(&dir)
            .unwrap_or_else(|error| panic!("dir metadata: {error:?}"))
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o700);
        assert!(dir.join("config.lua").is_file());
        assert!(dir.join("agents.lua").is_file());
        assert!(dir.join("middleware/memory.lua").is_file());
        let config_mode = fs::metadata(dir.join("config.lua"))
            .unwrap_or_else(|error| panic!("config metadata: {error:?}"))
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(config_mode, 0o600);

        let runtime = Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()))
            .unwrap_or_else(|error| panic!("load starter config: {error:?}"));
        assert!(
            runtime
                .diagnostics()
                .unwrap_or_else(|error| panic!("diagnostics: {error:?}"))
                .is_empty()
        );
        let names = runtime
            .agents()
            .unwrap_or_else(|error| panic!("agents: {error:?}"))
            .into_iter()
            .map(|spec| spec.name)
            .collect::<Vec<_>>();
        assert_eq!(names, ["harn", "claude-code", "cursor"]);
        drop(runtime);

        fs::write(dir.join("config.lua"), "-- kept\n")
            .unwrap_or_else(|error| panic!("replace config: {error:?}"));
        prepare_config_dir(&dir).unwrap_or_else(|error| panic!("second prepare: {error:?}"));
        let kept = fs::read_to_string(dir.join("config.lua"))
            .unwrap_or_else(|error| panic!("read config: {error:?}"));
        assert_eq!(kept, "-- kept\n");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn an_existing_directory_is_left_alone() {
        let root = std::env::temp_dir().join(format!(
            "mancer-config-keep-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap_or_else(|error| panic!("mkdir: {error:?}"));
        prepare_config_dir(&root).unwrap_or_else(|error| panic!("prepare existing dir: {error:?}"));
        assert!(!root.join("config.lua").exists());
        assert!(!root.join("agents.lua").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_file_is_not_turned_into_a_directory() {
        let root = std::env::temp_dir().join(format!(
            "mancer-config-file-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap_or_else(|error| panic!("mkdir: {error:?}"));
        let path = root.join("config");
        fs::write(&path, "nope").unwrap_or_else(|error| panic!("write file: {error:?}"));
        let error = prepare_config_dir(&path)
            .map_or_else(|error| error, |_| panic!("file is not a directory"));
        assert!(error.to_string().contains("is not a config directory"));
        assert_eq!(
            fs::read_to_string(&path).unwrap_or_else(|error| panic!("file remains: {error:?}")),
            "nope"
        );
        let _ = fs::remove_dir_all(&root);
    }
}
