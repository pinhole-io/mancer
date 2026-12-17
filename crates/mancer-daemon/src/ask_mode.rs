//! Which tool kinds still open a permission card.
//!
//! The file is `ask_mode.json` in the daemon state directory. The mode is `0600`.
//! A missing file means [`AskMode::Everything`].
//!
//! Who can reach this: the one local Unix socket client.
//! The worst input is an unknown mode string. The codec rejects it.
//! A failure returns an error string and does not leak a secret.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use mancer_protocol::AskMode;

use crate::titles::state_dir;

pub(crate) struct AskStore {
    path: PathBuf,
    mode: Mutex<AskMode>,
}

impl AskStore {
    pub(crate) fn open(config_dir: Option<&Path>) -> Self {
        let path = state_dir(config_dir).join("ask_mode.json");
        Self {
            mode: Mutex::new(load_mode(&path)),
            path,
        }
    }

    pub(crate) fn get(&self) -> AskMode {
        *self.mode.lock().unwrap_or_else(|err| err.into_inner())
    }

    pub(crate) fn store(&self, mode: AskMode) -> Result<(), String> {
        write_mode(&self.path, mode)?;
        *self.mode.lock().unwrap_or_else(|err| err.into_inner()) = mode;
        Ok(())
    }
}

fn load_mode(path: &Path) -> AskMode {
    let Ok(text) = fs::read_to_string(path) else {
        return AskMode::Everything;
    };
    match serde_json::from_str::<AskMode>(&text) {
        Ok(mode) => mode,
        Err(error) => {
            eprintln!("mancerd: ignored ask mode file: {error}");
            AskMode::Everything
        }
    }
}

fn write_mode(path: &Path, mode: AskMode) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        let created = !parent.exists();
        fs::create_dir_all(parent)
            .map_err(|error| format!("failed to write {}: {error}", path.display()))?;
        if created {
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }
    }
    let temp = path.with_extension("json.tmp");
    let body = serde_json::to_vec_pretty(&mode)
        .map_err(|error| format!("failed to write {}: {error}", path.display()))?;
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&temp)
        .map_err(|error| format!("failed to write {}: {error}", temp.display()))?;
    file.write_all(&body)
        .map_err(|error| format!("failed to write {}: {error}", temp.display()))?;
    let mut permissions = file
        .metadata()
        .map_err(|error| format!("failed to write {}: {error}", temp.display()))?
        .permissions();
    permissions.set_mode(0o600);
    fs::set_permissions(&temp, permissions)
        .map_err(|error| format!("failed to write {}: {error}", temp.display()))?;
    file.sync_all()
        .map_err(|error| format!("failed to write {}: {error}", temp.display()))?;
    fs::rename(&temp, path).map_err(|error| format!("failed to write {}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use mancer_protocol::AskMode;

    use super::AskStore;

    #[test]
    fn a_missing_file_asks_for_everything_and_a_saved_mode_stays() -> Result<(), String> {
        let dir = std::env::temp_dir().join(format!("mancer-ask-mode-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
        let store = AskStore::open(Some(&dir));
        assert_eq!(store.get(), AskMode::Everything);
        store
            .store(AskMode::Files)
            .map_err(|error| error.to_string())?;
        let mode = std::fs::metadata(dir.join("ask_mode.json"))
            .map_err(|error| error.to_string())?
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        let again = AskStore::open(Some(&dir));
        assert_eq!(again.get(), AskMode::Files);
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }
}
