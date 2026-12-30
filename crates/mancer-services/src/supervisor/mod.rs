//! One task per service. The task owns the child process.

use std::collections::{HashMap, HashSet};
use std::net::{Ipv4Addr, SocketAddr};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::net::TcpStream;
use tokio::process::{Child, Command};
use tokio::sync::Notify;

use crate::error::{ServiceError, message};
use crate::spec::{
    Health, Lifetime, OnCrash, RestartPolicy, Spec, State, TcpPort, command_line, health_target,
    validate_persistent,
};

mod child;
mod http;
mod pump_reconcile;

use child::{attach_logs, drain_pumps, finish, lock, push_log, set_state, spawn_child, wait_child};
#[cfg(test)]
use http::http_request;

const LOG_LIMIT: usize = 64 * 1024;
const STOP_WAIT: Duration = Duration::from_secs(2);
const KILL_WAIT: Duration = Duration::from_millis(500);
const IDLE_WAIT: Duration = Duration::from_secs(5);
const HEALTH_TIMEOUT: Duration = Duration::from_millis(500);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub id: String,
    pub name: String,
    pub state: State,
    pub port: u16,
    pub on_crash: OnCrash,
    pub restart: RestartPolicy,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub id: String,
    pub name: String,
    pub state: State,
    pub on_crash: OnCrash,
}

struct StopFlag {
    stopped: AtomicBool,
    notify: Notify,
}

impl StopFlag {
    fn new() -> Self {
        Self {
            stopped: AtomicBool::new(false),
            notify: Notify::new(),
        }
    }

    fn signal(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    async fn cancelled(&self) {
        let notified = self.notify.notified();
        tokio::pin!(notified);
        // Register before the check so a signal between the two is not lost.
        notified.as_mut().enable();
        if self.stopped.load(Ordering::SeqCst) {
            return;
        }
        notified.await;
    }

    fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }
}

struct Slot {
    spec: Spec,
    port: u16,
    state: State,
    logs: String,
    generation: u64,
    retire: bool,
    stop: Arc<StopFlag>,
}

struct PortPool {
    next: u16,
    used: HashSet<u16>,
}

impl PortPool {
    fn new() -> Self {
        Self {
            next: crate::spec::PORT_START,
            used: HashSet::new(),
        }
    }

    fn alloc(&mut self) -> Result<u16, ServiceError> {
        let span = u32::from(crate::spec::PORT_END - crate::spec::PORT_START);
        for _ in 0..=span {
            let port = self.next;
            self.next = if self.next >= crate::spec::PORT_END {
                crate::spec::PORT_START
            } else {
                self.next.saturating_add(1)
            };
            if self.used.insert(port) {
                return Ok(port);
            }
        }
        Err(message("the port range is full"))
    }

    fn release(&mut self, port: u16) {
        self.used.remove(&port);
    }
}

struct Shared {
    slots: Mutex<HashMap<String, Slot>>,
    ports: Mutex<PortPool>,
    notes: SyncSender<Notice>,
    inbox: Mutex<Receiver<Notice>>,
}

pub struct Supervisor {
    shared: Arc<Shared>,
    handle: tokio::runtime::Handle,
}

fn status_of(id: &str, slot: &Slot) -> Status {
    Status {
        id: id.to_string(),
        name: slot.spec.name.clone(),
        state: slot.state,
        port: slot.port,
        on_crash: slot.spec.on_crash,
        restart: slot.spec.policy,
    }
}

fn ephemeral_id(slots: &HashMap<String, Slot>, name: &str) -> Result<String, ServiceError> {
    let base = format!("local/{name}");
    if !slots.contains_key(&base) {
        return Ok(base);
    }
    for copy in 2..64 {
        let id = format!("local/{name}~{copy}");
        if !slots.contains_key(&id) {
            return Ok(id);
        }
    }
    Err(message("too many copies of this service"))
}

async fn supervise(shared: Arc<Shared>, id: String, generation: u64, stop: Arc<StopFlag>) {
    let mut starts = 0u32;
    loop {
        if stop.is_stopped() {
            finish(&shared, &id, generation, State::Stopped);
            return;
        }
        if !dependencies_ready(&shared, &id, generation, &stop).await {
            finish(&shared, &id, generation, State::Stopped);
            return;
        }
        set_state(&shared, &id, generation, State::Starting);
        let Some((spec, port)) = snapshot(&shared, &id, generation) else {
            return;
        };
        if stop.is_stopped() {
            finish(&shared, &id, generation, State::Stopped);
            return;
        }
        let mut child = match spawn_child(&spec, port) {
            Ok(child) => child,
            Err(error) => {
                push_log(
                    &shared,
                    &id,
                    generation,
                    &format!("the process did not start: {error}\n"),
                );
                let Some((live, _)) = snapshot(&shared, &id, generation) else {
                    return;
                };
                if stop.is_stopped() {
                    finish(&shared, &id, generation, State::Stopped);
                    return;
                }
                if !backoff(&shared, &id, generation, &stop, &live, &mut starts).await {
                    return;
                }
                continue;
            }
        };
        let mut pumps = attach_logs(&shared, &id, generation, &mut child);
        if matches!(spec.health, Health::Process { .. }) {
            set_state(&shared, &id, generation, State::Running);
        }
        let code = wait_child(
            &Watch {
                shared: &shared,
                id: &id,
                generation,
                stop: &stop,
                spec: &spec,
                port,
            },
            &mut child,
            &mut pumps,
        )
        .await;
        drain_pumps(&shared, &id, generation, &mut pumps).await;
        if stop.is_stopped() {
            finish(&shared, &id, generation, State::Stopped);
            return;
        }
        let code_text = code
            .map(|code| code.to_string())
            .unwrap_or_else(|| "signal".to_string());
        push_log(&shared, &id, generation, &format!("exit {code_text}\n"));
        let Some((live, _)) = snapshot(&shared, &id, generation) else {
            return;
        };
        if !should_restart(live.policy, code) {
            let state = if code == Some(0) {
                State::Stopped
            } else {
                State::Failed
            };
            finish(&shared, &id, generation, state);
            return;
        }
        if !backoff(&shared, &id, generation, &stop, &live, &mut starts).await {
            return;
        }
    }
}

fn should_restart(policy: RestartPolicy, code: Option<i32>) -> bool {
    match policy {
        RestartPolicy::Never => false,
        RestartPolicy::OnFailure => code != Some(0),
        RestartPolicy::Always => true,
    }
}

async fn backoff(
    shared: &Shared,
    id: &str,
    generation: u64,
    stop: &StopFlag,
    spec: &Spec,
    starts: &mut u32,
) -> bool {
    if stop.is_stopped() {
        finish(shared, id, generation, State::Stopped);
        return false;
    }
    *starts = starts.saturating_add(1);
    if *starts >= spec.max_starts {
        finish(shared, id, generation, State::Failed);
        return false;
    }
    set_state(shared, id, generation, State::BackingOff);
    let shift = starts.saturating_sub(1).min(6);
    let millis = spec.backoff.as_millis().saturating_mul(1u128 << shift);
    let delay = Duration::from_millis(u64::try_from(millis.min(60_000)).unwrap_or(60_000));
    tokio::select! {
        () = stop.cancelled() => {
            finish(shared, id, generation, State::Stopped);
            false
        }
        () = tokio::time::sleep(delay) => {
            let live = snapshot(shared, id, generation).map(|(spec, _)| spec.policy);
            if live == Some(RestartPolicy::Never) && spec.policy != RestartPolicy::Never {
                finish(shared, id, generation, State::Failed);
                return false;
            }
            true
        }
    }
}

async fn dependencies_ready(shared: &Shared, id: &str, generation: u64, stop: &StopFlag) -> bool {
    loop {
        if stop.is_stopped() {
            return false;
        }
        let Some((deps, own)) = dependency_names(shared, id, generation) else {
            return false;
        };
        if deps.is_empty() {
            return true;
        }
        let pending = {
            let slots = lock(&shared.slots);
            let mut pending = false;
            let mut blocked = false;
            for dep in deps {
                if dep == own {
                    continue;
                }
                let states: Vec<State> = slots
                    .values()
                    .filter(|slot| slot.spec.name == dep && !slot.retire)
                    .map(|slot| slot.state)
                    .collect();
                if states
                    .iter()
                    .any(|state| matches!(state, State::Running | State::Unhealthy))
                {
                    continue;
                }
                if states
                    .iter()
                    .any(|state| matches!(state, State::Starting | State::BackingOff))
                {
                    pending = true;
                    continue;
                }
                blocked = true;
            }
            if blocked { None } else { Some(pending) }
        };
        let Some(pending) = pending else {
            return false;
        };
        if !pending {
            return true;
        }
        tokio::select! {
            () = stop.cancelled() => return false,
            () = tokio::time::sleep(Duration::from_millis(30)) => {}
        }
    }
}

fn dependency_names(shared: &Shared, id: &str, generation: u64) -> Option<(Vec<String>, String)> {
    let slots = lock(&shared.slots);
    let slot = slots.get(id)?;
    if slot.generation != generation {
        return None;
    }
    Some((slot.spec.depends_on.clone(), slot.spec.name.clone()))
}

fn snapshot(shared: &Shared, id: &str, generation: u64) -> Option<(Spec, u16)> {
    let slots = lock(&shared.slots);
    let slot = slots.get(id)?;
    if slot.generation != generation {
        return None;
    }
    Some((slot.spec.clone(), slot.port))
}

#[derive(Clone, Copy)]
struct Watch<'a> {
    shared: &'a Shared,
    id: &'a str,
    generation: u64,
    stop: &'a StopFlag,
    spec: &'a Spec,
    port: u16,
}

#[cfg(test)]
mod tests;
