//! Socket methods for the process supervisor.
//!
//! The local socket is the only caller. A secret reference never starts a process.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use mancer_lua::{Reload, Runtime};
use mancer_services::{Draft, Spec, Supervisor, lua_source};

use crate::DaemonError;

pub struct ServiceHost {
    pub supervisor: Supervisor,
    pub config_dir: Option<PathBuf>,
    enabled: AtomicBool,
    reviews: AtomicBool,
}

pub enum ServiceOp {
    List,
    Logs(String),
    Start {
        session_id: String,
        name: String,
        project: String,
        run: String,
    },
    Stop(String),
    Restart(String),
    Persist(String),
}

pub fn open(lua: &Runtime, start: bool) -> Result<Supervisor, DaemonError> {
    let supervisor = Supervisor::attach();
    if start {
        let specs = lua
            .services()
            .map_err(|error| DaemonError::Message(error.to_string()))?;
        supervisor
            .reconcile(specs)
            .map_err(|error| DaemonError::Message(error.to_string()))?;
    }
    Ok(supervisor)
}

pub fn run(host: &ServiceHost, lua: &Runtime, op: ServiceOp) -> Result<serde_json::Value, String> {
    match op {
        ServiceOp::List => Ok(serde_json::json!({ "services": status_list(&host.supervisor) })),
        ServiceOp::Logs(id) => {
            let text = host
                .supervisor
                .logs(&id)
                .map_err(|error| error.to_string())?;
            Ok(serde_json::json!({ "text": text }))
        }
        ServiceOp::Start {
            session_id,
            name,
            project,
            run,
        } => {
            if !host.enabled() {
                return Err("services are off".to_string());
            }
            let mut draft = Draft::persistent(name, project, run);
            draft.session_id = Some(session_id);
            let spec = Spec::parse(draft).map_err(|error| error.to_string())?;
            let status = host
                .supervisor
                .start_ephemeral(spec)
                .map_err(|error| error.to_string())?;
            Ok(status_json(&status))
        }
        ServiceOp::Stop(id) => {
            host.supervisor
                .stop(&id)
                .map_err(|error| error.to_string())?;
            Ok(serde_json::json!({}))
        }
        ServiceOp::Restart(id) => {
            if !host.enabled() {
                return Err("services are off".to_string());
            }
            host.supervisor
                .restart(&id)
                .map_err(|error| error.to_string())?;
            Ok(serde_json::json!({}))
        }
        ServiceOp::Persist(id) => {
            persist(host, lua, &id)?;
            Ok(serde_json::json!({}))
        }
    }
}

pub fn refresh(host: &ServiceHost, lua: &Runtime) -> Result<Reload, String> {
    let outcome = lua.reload_if_changed().map_err(|error| error.to_string())?;
    if host.enabled() && matches!(outcome, Reload::Applied) {
        let specs = lua.services().map_err(|error| error.to_string())?;
        host.supervisor
            .reconcile(specs)
            .map_err(|error| error.to_string())?;
    }
    Ok(outcome)
}

fn persist(host: &ServiceHost, lua: &Runtime, id: &str) -> Result<(), String> {
    let Some(dir) = host.config_dir.as_deref() else {
        return Err("there is no config directory".to_string());
    };
    let spec = host
        .supervisor
        .spec(id)
        .map_err(|error| error.to_string())?;
    write_spec(dir, &spec)?;
    match refresh(host, lua)? {
        Reload::Failed(message) => Err(message),
        Reload::Same | Reload::Applied => Ok(()),
    }
}

fn write_spec(dir: &Path, spec: &Spec) -> Result<(), String> {
    let folder = dir.join("automations/agent");
    fs::create_dir_all(&folder).map_err(|source| io_message(&folder, source))?;
    let path = folder.join(format!("{}.lua", spec.name));
    let temp = folder.join(format!(".{}.lua.tmp", spec.name));
    fs::write(&temp, lua_source(spec)).map_err(|source| io_message(&temp, source))?;
    let mut permissions = fs::metadata(&temp)
        .map_err(|source| io_message(&temp, source))?
        .permissions();
    permissions.set_mode(0o600);
    fs::set_permissions(&temp, permissions).map_err(|source| io_message(&temp, source))?;
    fs::rename(&temp, &path).map_err(|source| io_message(&path, source))?;
    Ok(())
}

fn io_message(path: &Path, source: std::io::Error) -> String {
    format!("failed to write {}: {source}", path.display())
}

fn status_list(supervisor: &Supervisor) -> Vec<serde_json::Value> {
    supervisor.list().iter().map(status_json).collect()
}

fn status_json(status: &mancer_services::Status) -> serde_json::Value {
    let row = mancer_protocol::ServiceStatus {
        id: status.id.clone(),
        name: status.name.clone(),
        state: status.state.as_str().to_string(),
        port: status.port,
        on_crash: status.on_crash.as_str().to_string(),
    };
    serde_json::to_value(&row).unwrap_or_else(|_| serde_json::json!({}))
}

pub fn notice(notice: &mancer_services::Notice) -> mancer_protocol::ServerNotice {
    mancer_protocol::ServerNotice::Service {
        id: notice.id.clone(),
        name: notice.name.clone(),
        state: notice.state.as_str().to_string(),
        on_crash: notice.on_crash.as_str().to_string(),
    }
}

pub fn pump(
    host: &ServiceHost,
    lua: &Runtime,
) -> Result<Vec<mancer_protocol::ServerNotice>, String> {
    let mut notices = Vec::new();
    match refresh(host, lua)? {
        Reload::Failed(message) => {
            notices.push(mancer_protocol::ServerNotice::Error {
                source: None,
                message: message.clone(),
            });
            notices.push(crate::server::lua_config_event(vec![message]));
        }
        Reload::Applied => {
            if let Ok(issues) = lua.config_issues() {
                notices.push(crate::server::lua_config_event(issues));
            }
        }
        Reload::Same => {}
    }
    while let Some(item) = host.supervisor.poll_notice() {
        notices.push(notice(&item));
    }
    Ok(notices)
}

impl ServiceHost {
    pub fn new(supervisor: Supervisor, config_dir: Option<PathBuf>) -> Arc<Self> {
        Arc::new(Self {
            supervisor,
            config_dir,
            enabled: AtomicBool::new(true),
            reviews: AtomicBool::new(true),
        })
    }

    pub(crate) fn set_enabled(&self, on: bool) {
        self.enabled.store(on, Ordering::Relaxed);
    }

    pub(crate) fn enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    pub(crate) fn set_reviews(&self, on: bool) {
        self.reviews.store(on, Ordering::Relaxed);
    }

    pub(crate) fn reviews_enabled(&self) -> bool {
        self.reviews.load(Ordering::Relaxed)
    }

    pub(crate) fn stop_all(&self) {
        for status in self.supervisor.list() {
            let _ = self.supervisor.stop(&status.id);
        }
    }

    pub fn stop_session(&self, session_id: &mancer_protocol::SessionId) {
        self.supervisor.stop_session(session_id.as_str());
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use mancer_lua::{InMemoryStore, Runtime};
    use mancer_protocol::{ClientFrame, SessionId};

    use super::{ServiceHost, ServiceOp, open, run};

    #[test]
    fn a_service_list_frame_runs_without_a_socket() -> Result<(), String> {
        let frame = ClientFrame::ServiceList {
            id: 1,
            session_id: SessionId::new("desk").map_err(|error| error.to_string())?,
        };
        let ClientFrame::ServiceList { .. } = frame else {
            return Err("expected service list frame".to_string());
        };
        let lua = Runtime::open(None, Arc::new(InMemoryStore::default()))
            .map_err(|error| error.to_string())?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| error.to_string())?;
        runtime.block_on(async {
            let supervisor = open(&lua, true).map_err(|error| error.to_string())?;
            let host = ServiceHost::new(supervisor, None);
            let listed = run(&host, &lua, ServiceOp::List)?;
            assert!(listed.get("services").is_some());
            host.set_enabled(false);
            let started = run(
                &host,
                &lua,
                ServiceOp::Start {
                    session_id: "desk".to_string(),
                    name: "hello".to_string(),
                    project: "/tmp".to_string(),
                    run: "true".to_string(),
                },
            );
            assert!(started.is_err());
            Ok(())
        })
    }
}
