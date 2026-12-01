//! Feature switches for services, reviews, jobs, and bots.
//!
//! The file is `features.json` in the daemon state directory. The mode is `0600`.
//! A missing file means every flag is on.
//!
//! Who can reach this: the one local Unix socket client.
//! The worst input is four bools.
//! A failure returns an error string and does not leak a secret.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use mancer_lua::Runtime;
use mancer_protocol::FeatureFlags;

use crate::bots::BotHost;
use crate::jobs::JobHost;
use crate::services::ServiceHost;
use crate::titles::state_dir;

pub(crate) struct FeatureGate {
    path: PathBuf,
    flags: Mutex<FeatureFlags>,
}

impl FeatureGate {
    pub(crate) fn open(config_dir: Option<&Path>) -> Self {
        let path = state_dir(config_dir).join("features.json");
        Self {
            flags: Mutex::new(load_flags(&path)),
            path,
        }
    }

    pub(crate) fn get(&self) -> FeatureFlags {
        *self.flags.lock().unwrap_or_else(|err| err.into_inner())
    }

    pub(crate) fn store(&self, flags: FeatureFlags) -> Result<(), String> {
        write_flags(&self.path, &flags)?;
        *self.flags.lock().unwrap_or_else(|err| err.into_inner()) = flags;
        Ok(())
    }
}

/// Apply the flags to the running hosts.
pub(crate) async fn apply(
    flags: FeatureFlags,
    services: &ServiceHost,
    jobs: &JobHost,
    bots: &BotHost,
    lua: &Runtime,
) {
    services.set_reviews(flags.reviews);
    services.set_enabled(flags.services);
    jobs.set_jobs_enabled(flags.jobs);
    bots.set_wakes(flags.bots);
    if flags.services {
        if let Ok(specs) = lua.services() {
            let _ = services.supervisor.reconcile(specs);
        }
    } else {
        services.stop_all();
    }
    if !flags.bots
        && let Ok(list) = bots.list_bots().await
    {
        for bot in list.bots {
            let _ = bots.pause_bot(&bot.config.id).await;
        }
    }
}

fn load_flags(path: &Path) -> FeatureFlags {
    let Ok(text) = fs::read_to_string(path) else {
        return FeatureFlags::default();
    };
    match serde_json::from_str::<FeatureFlags>(&text) {
        Ok(flags) => flags,
        Err(error) => {
            eprintln!("mancerd: ignored feature file: {error}");
            FeatureFlags::default()
        }
    }
}

fn write_flags(path: &Path, flags: &FeatureFlags) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        let created = !parent.exists();
        fs::create_dir_all(parent)
            .map_err(|error| format!("failed to write {}: {error}", path.display()))?;
        if created {
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }
    }
    let temp = path.with_extension("json.tmp");
    let body = serde_json::to_vec_pretty(flags)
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

    use super::FeatureGate;

    #[test]
    fn a_missing_file_is_on_and_a_saved_flag_stays_off() -> Result<(), String> {
        let dir = std::env::temp_dir().join(format!("mancer-features-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
        let gate = FeatureGate::open(Some(&dir));
        assert!(gate.get().jobs);
        let mut flags = gate.get();
        flags.jobs = false;
        gate.store(flags).map_err(|error| error.to_string())?;
        let mode = std::fs::metadata(dir.join("features.json"))
            .map_err(|error| error.to_string())?
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        let again = FeatureGate::open(Some(&dir));
        assert!(!again.get().jobs);
        assert!(again.get().services);
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }
}
