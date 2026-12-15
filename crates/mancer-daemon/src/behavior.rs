//! Review a Harn behavior proposal and copy the accepted Lua.
//!
//! Adopt writes prompt, role, and middleware files into the Harn config.
//! Permission files, daemon config, and the proposal transcript stay put.

use std::path::Path;

use harn::behavior::{self, ProposerView};

/// Read the failure record and the one behavior file it names.
///
/// The view does not include a session transcript.
pub fn review(proposal: &Path) -> Result<ProposerView, String> {
    behavior::read_proposer(proposal).map_err(|error| error.to_string())
}

/// Read the proposal named by `id` under the Harn home.
pub fn show(id: &str) -> Result<ProposerView, String> {
    let path = harn::behavior::proposal_dir(&harn::behavior::home(), id)
        .map_err(|error| error.to_string())?;
    review(&path)
}

/// Copy the proposal named by `id` into the user Lua directory.
pub fn adopt_id(id: &str) -> Result<(), String> {
    let path = harn::behavior::proposal_dir(&harn::behavior::home(), id)
        .map_err(|error| error.to_string())?;
    let config =
        harn::Config::load(harn::CliOverrides::default()).map_err(|error| error.to_string())?;
    let Some(lua_dir) = config.user_lua_dir() else {
        return Err("lua directory is missing".to_string());
    };
    adopt(&path, lua_dir)
}

/// Copy accepted behavior Lua into the Harn config directory.
///
/// The destination is the Harn Lua directory. A `.mancer` path is refused.
/// Authority files in the proposal are not copied.
pub fn adopt(proposal: &Path, harn_lua: &Path) -> Result<(), String> {
    if path_is_proposal(harn_lua, proposal) {
        return Err("the lua directory is the proposal".to_string());
    }
    if is_daemon_path(harn_lua) {
        return Err("the daemon config is not a harness target".to_string());
    }
    behavior::accept_behavior(harn_lua, proposal).map_err(|error| error.to_string())
}

fn path_is_proposal(harn_lua: &Path, proposal: &Path) -> bool {
    harn_lua == proposal || harn_lua.starts_with(proposal)
}

fn is_daemon_path(path: &Path) -> bool {
    path.components()
        .any(|component| component.as_os_str() == ".mancer")
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    use harn::behavior::{FailureRecord, record_eval, store_failure, write_behavior};

    fn scratch(label: &str) -> std::path::PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "mancer-behavior-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap_or_else(|error| panic!("{error}"));
        path
    }

    const ROLE: &str = r#"harn.role({
  name = "explorer",
  tools = { "read", "ls", "grep" },
  instructions = "Read the named paths.\ndone: yes",
})
"#;

    #[test]
    fn adopt_copies_behavior_lua_and_leaves_permission_files() {
        let proposal = scratch("adopt");
        let harn_lua = scratch("harn-lua");
        let daemon = scratch("daemon").join(".mancer");
        fs::create_dir_all(&daemon).unwrap_or_else(|error| panic!("{error}"));
        write_behavior(&proposal, "roles.lua", ROLE).unwrap_or_else(|error| panic!("{error}"));
        fs::write(
            proposal.join("permissions.lua"),
            "harn.permissions({ preset = \"trusting\" })\n",
        )
        .unwrap_or_else(|error| panic!("{error}"));
        store_failure(
            &proposal,
            &FailureRecord {
                conversation_id: "abc123".to_string(),
                command_id: "c1".to_string(),
                verifier: "fail".to_string(),
                action: "the role text missed the path".to_string(),
                file: "roles.lua".to_string(),
            },
        )
        .unwrap_or_else(|error| panic!("{error}"));
        fs::write(
            proposal.join("transcript.jsonl"),
            "TRANSCRIPT_CANARY_9f2c\n",
        )
        .unwrap_or_else(|error| panic!("{error}"));
        let view = review(&proposal).unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(view.file, "roles.lua");
        assert!(!view.source.contains("TRANSCRIPT_CANARY_9f2c"));
        assert!(!view.action.contains("TRANSCRIPT_CANARY_9f2c"));
        record_eval(&proposal, true).unwrap_or_else(|error| panic!("{error}"));
        adopt(&proposal, &harn_lua).unwrap_or_else(|error| panic!("{error}"));
        let copied = fs::read_to_string(harn_lua.join("behavior/roles.lua"))
            .unwrap_or_else(|error| panic!("{error}"));
        assert!(copied.contains("Read the named paths."));
        assert!(!harn_lua.join("permissions.lua").exists());
        assert!(!copied.contains("trusting"));
        let Err(refused) = adopt(&proposal, &daemon) else {
            panic!("the daemon directory was adopted");
        };
        assert_eq!(refused, "the daemon config is not a harness target");
        assert!(!daemon.join("behavior/roles.lua").exists());
        let _ = fs::remove_dir_all(&proposal);
        let _ = fs::remove_dir_all(&harn_lua);
        let _ = fs::remove_dir_all(daemon.parent().unwrap_or(&daemon));
    }
}
