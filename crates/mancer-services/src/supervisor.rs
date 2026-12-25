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

const LOG_LIMIT: usize = 64 * 1024;
const STOP_WAIT: Duration = Duration::from_secs(2);
const HEALTH_TIMEOUT: Duration = Duration::from_millis(500);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub id: String,
    pub name: String,
    pub state: State,
    pub port: u16,
    pub on_crash: OnCrash,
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
        loop {
            let notified = self.notify.notified();
            if self.stopped.load(Ordering::SeqCst) {
                return;
            }
            notified.await;
        }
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

impl Supervisor {
    pub fn attach() -> Self {
        let (notes, inbox) = sync_channel(64);
        Self {
            shared: Arc::new(Shared {
                slots: Mutex::new(HashMap::new()),
                ports: Mutex::new(PortPool::new()),
                notes,
                inbox: Mutex::new(inbox),
            }),
            handle: tokio::runtime::Handle::current(),
        }
    }

    pub fn reconcile(&self, specs: Vec<Spec>) -> Result<(), ServiceError> {
        validate_persistent(&specs)?;
        let mut start = Vec::new();
        let mut stop = Vec::new();
        let mut promoted = Vec::new();
        {
            let mut slots = lock(&self.shared.slots);
            let mut kept = HashSet::new();
            for spec in &specs {
                if let Some((id, slot)) = slots.iter_mut().find(|(_, slot)| {
                    slot.spec.name == spec.name && slot.spec.same_process(spec) && !slot.retire
                }) {
                    if !matches!(slot.spec.lifetime, Lifetime::Persistent) {
                        promoted.push(id.clone());
                    }
                    slot.spec.lifetime = Lifetime::Persistent;
                    kept.insert(id.clone());
                } else {
                    start.push(spec.clone());
                }
            }
            for (id, slot) in slots.iter() {
                let still_wanted = specs
                    .iter()
                    .any(|spec| spec.name == slot.spec.name && slot.spec.same_process(spec));
                if matches!(slot.spec.lifetime, Lifetime::Persistent)
                    && !kept.contains(id)
                    && !still_wanted
                {
                    stop.push(id.clone());
                }
            }
        }
        for id in &promoted {
            announce(&self.shared, id);
        }
        for id in stop {
            self.retire(&id);
        }
        for spec in start {
            self.launch(spec)?;
        }
        Ok(())
    }

    pub fn start_ephemeral(&self, spec: Spec) -> Result<Status, ServiceError> {
        if !matches!(spec.lifetime, Lifetime::Ephemeral { .. }) {
            return Err(message("this start is not ephemeral"));
        }
        for dep in &spec.depends_on {
            let slots = lock(&self.shared.slots);
            let present = slots
                .values()
                .any(|slot| slot.spec.name == *dep && !slot.retire);
            if !present {
                return Err(message(format!(
                    "{} depends on {dep}, which is not loaded",
                    spec.name
                )));
            }
        }
        let id = self.launch(spec)?;
        self.status(&id)
            .ok_or_else(|| message("the service did not start"))
    }

    pub fn stop(&self, id: &str) -> Result<(), ServiceError> {
        let slots = lock(&self.shared.slots);
        let Some(slot) = slots.get(id) else {
            return Err(message("unknown service"));
        };
        slot.stop.signal();
        Ok(())
    }

    /// Stops the service and drops its record.
    ///
    /// A stopped or failed service has no task left to reap the slot, so this
    /// removes that slot itself. A live service is retired and this waits until
    /// the task drops it.
    pub fn remove(&self, id: &str) -> Result<(), ServiceError> {
        {
            let slots = lock(&self.shared.slots);
            if !slots.contains_key(id) {
                return Err(message("unknown service"));
            }
        }
        self.retire(id);
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if self.drop_if_idle(id) {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(message("the service did not stop"));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Drops a retired slot once its task has stopped, and reports a missing slot.
    fn drop_if_idle(&self, id: &str) -> bool {
        let mut slots = lock(&self.shared.slots);
        let Some(slot) = slots.get(id) else {
            return true;
        };
        if !slot.retire || !matches!(slot.state, State::Stopped | State::Failed) {
            return false;
        }
        let port = slot.port;
        slots.remove(id);
        drop(slots);
        lock(&self.shared.ports).release(port);
        true
    }

    pub fn restart(&self, id: &str) -> Result<Status, ServiceError> {
        let spec = {
            let slots = lock(&self.shared.slots);
            slots
                .get(id)
                .map(|slot| slot.spec.clone())
                .ok_or_else(|| message("unknown service"))?
        };
        self.stop(id)?;
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            let state = lock(&self.shared.slots).get(id).map(|slot| slot.state);
            if matches!(state, None | Some(State::Stopped) | Some(State::Failed)) {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let id = self.launch(spec)?;
        self.status(&id)
            .ok_or_else(|| message("the service did not start"))
    }

    pub fn list(&self) -> Vec<Status> {
        let slots = lock(&self.shared.slots);
        let mut rows: Vec<Status> = slots
            .iter()
            .filter(|(_, slot)| !slot.retire)
            .map(|(id, slot)| status_of(id, slot))
            .collect();
        rows.sort_by(|left, right| left.name.cmp(&right.name).then(left.id.cmp(&right.id)));
        rows
    }

    pub fn logs(&self, id: &str) -> Result<String, ServiceError> {
        let slots = lock(&self.shared.slots);
        slots
            .get(id)
            .map(|slot| slot.logs.clone())
            .ok_or_else(|| message("unknown service"))
    }

    pub fn spec(&self, id: &str) -> Result<Spec, ServiceError> {
        let slots = lock(&self.shared.slots);
        slots
            .get(id)
            .map(|slot| slot.spec.clone())
            .ok_or_else(|| message("unknown service"))
    }

    pub fn poll_notice(&self) -> Option<Notice> {
        lock(&self.shared.inbox).try_recv().ok()
    }

    /// Stops and retires ephemeral services owned by `session_id`.
    pub fn stop_session(&self, session_id: &str) {
        let ids: Vec<String> = lock(&self.shared.slots)
            .iter()
            .filter(|(_, slot)| {
                !slot.retire
                    && matches!(
                        &slot.spec.lifetime,
                        Lifetime::Ephemeral { session_id: owner } if owner == session_id
                    )
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            self.retire(&id);
        }
    }

    pub async fn shutdown(&self) {
        let flags: Vec<Arc<StopFlag>> = lock(&self.shared.slots)
            .values()
            .map(|slot| Arc::clone(&slot.stop))
            .collect();
        for flag in flags {
            flag.signal();
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            let busy = lock(&self.shared.slots)
                .values()
                .any(|slot| !matches!(slot.state, State::Stopped | State::Failed));
            if !busy {
                break;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    }

    fn retire(&self, id: &str) {
        {
            let mut slots = lock(&self.shared.slots);
            let Some(slot) = slots.get_mut(id) else {
                return;
            };
            slot.retire = true;
            slot.stop.signal();
        }
        announce(&self.shared, id);
    }

    fn launch(&self, spec: Spec) -> Result<String, ServiceError> {
        let mut slots = lock(&self.shared.slots);
        let id = match &spec.lifetime {
            Lifetime::Persistent => spec.id(),
            Lifetime::Ephemeral { .. } => ephemeral_id(&slots, &spec.name)?,
        };
        let (port, generation, old, logs) = if let Some(slot) = slots.get(&id) {
            (
                slot.port,
                slot.generation.saturating_add(1),
                Some(Arc::clone(&slot.stop)),
                slot.logs.clone(),
            )
        } else {
            (lock(&self.shared.ports).alloc()?, 1, None, String::new())
        };
        let stop = Arc::new(StopFlag::new());
        slots.insert(
            id.clone(),
            Slot {
                spec: spec.clone(),
                port,
                state: State::Starting,
                logs,
                generation,
                retire: false,
                stop: Arc::clone(&stop),
            },
        );
        drop(slots);
        if let Some(old) = old {
            old.signal();
        }
        let task_id = id.clone();
        let shared = Arc::clone(&self.shared);
        self.handle.spawn(async move {
            supervise(shared, task_id, generation, stop).await;
        });
        announce(&self.shared, &id);
        Ok(id)
    }

    fn status(&self, id: &str) -> Option<Status> {
        lock(&self.shared.slots)
            .get(id)
            .map(|slot| status_of(id, slot))
    }
}

fn status_of(id: &str, slot: &Slot) -> Status {
    Status {
        id: id.to_string(),
        name: slot.spec.name.clone(),
        state: slot.state,
        port: slot.port,
        on_crash: slot.spec.on_crash,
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
        let mut child = match spawn_child(&spec, port) {
            Ok(child) => child,
            Err(error) => {
                push_log(
                    &shared,
                    &id,
                    generation,
                    &format!("the process did not start: {error}\n"),
                );
                if !backoff(&shared, &id, generation, &stop, &spec, &mut starts).await {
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
        if !should_restart(spec.policy, code) {
            let state = if code == Some(0) {
                State::Stopped
            } else {
                State::Failed
            };
            finish(&shared, &id, generation, state);
            return;
        }
        if !backoff(&shared, &id, generation, &stop, &spec, &mut starts).await {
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
        () = tokio::time::sleep(delay) => true,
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

async fn wait_child(watch: &Watch<'_>, child: &mut Child, pumps: &mut Pumps) -> Option<i32> {
    let Watch {
        shared,
        id,
        generation,
        stop,
        spec,
        port,
    } = *watch;
    let every = health_every(&spec.health);
    loop {
        tokio::select! {
            () = stop.cancelled() => {
                stop_child(child).await;
                return None;
            }
            status = child.wait() => {
                return status.ok().and_then(|status| status.code());
            }
            chunk = pumps.recv() => {
                if let Some(chunk) = chunk {
                    push_log(shared, id, generation, &chunk);
                }
            }
            () = tokio::time::sleep(every) => {
                let alive = child.id().is_some();
                let healthy = alive && health_ok(spec, port).await;
                let state = if healthy { State::Running } else { State::Unhealthy };
                set_state(shared, id, generation, state);
            }
        }
    }
}

fn health_every(health: &Health) -> Duration {
    match health {
        Health::Process { every }
        | Health::Http { every, .. }
        | Health::Tcp { every, .. }
        | Health::Command { every, .. } => *every,
    }
}

async fn health_ok(spec: &Spec, port: u16) -> bool {
    match health_target(&spec.health, port) {
        Health::Process { .. } => true,
        Health::Http { url, .. } => http_ok(&url).await,
        Health::Tcp { port: target, .. } => {
            let port = match target {
                TcpPort::Assigned => port,
                TcpPort::Fixed(port) => port,
            };
            TcpStream::connect(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))
                .await
                .is_ok()
        }
        Health::Command { run, .. } => command_ok(spec, port, &run).await,
    }
}

async fn http_ok(url: &str) -> bool {
    let Some((port, path)) = http_request(url) else {
        return false;
    };
    let connect = tokio::time::timeout(
        HEALTH_TIMEOUT,
        TcpStream::connect(SocketAddr::from((Ipv4Addr::LOCALHOST, port))),
    )
    .await;
    let Ok(Ok(mut stream)) = connect else {
        return false;
    };
    let request = format!("GET {path} HTTP/1.0\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    if tokio::time::timeout(
        HEALTH_TIMEOUT,
        tokio::io::AsyncWriteExt::write_all(&mut stream, request.as_bytes()),
    )
    .await
    .ok()
    .and_then(Result::ok)
    .is_none()
    {
        return false;
    }
    let mut buf = [0u8; 64];
    let Ok(Ok(count)) = tokio::time::timeout(HEALTH_TIMEOUT, stream.read(&mut buf)).await else {
        return false;
    };
    let head = String::from_utf8_lossy(&buf[..count]);
    head.split_whitespace()
        .nth(1)
        .is_some_and(|code| code.starts_with('2'))
}

fn http_request(url: &str) -> Option<(u16, String)> {
    let rest = url.strip_prefix("http://")?;
    let (tail, path_at) = if let Some(rest) = rest.strip_prefix('[') {
        let end = rest.find(']')?;
        (
            &rest[end + 1..],
            rest[end + 1..].find('/').map(|index| end + 1 + index),
        )
    } else {
        (rest, rest.find('/'))
    };
    let _ = tail;
    let path = path_at
        .map(|index| rest[index..].to_string())
        .unwrap_or_else(|| "/".to_string());
    let authority = match path_at {
        Some(index) => &rest[..index],
        None => rest,
    };
    let authority = authority.strip_prefix('[').unwrap_or(authority);
    let authority = authority.strip_suffix(']').unwrap_or(authority);
    let port = authority.rsplit_once(':')?.1.parse().ok()?;
    Some((port, path))
}

async fn command_ok(spec: &Spec, port: u16, run: &str) -> bool {
    let mut command = prepared(spec, run, port);
    command.stdout(Stdio::null());
    command.stderr(Stdio::null());
    command.kill_on_drop(true);
    let Ok(mut child) = command.spawn() else {
        return false;
    };
    match tokio::time::timeout(Duration::from_secs(2), child.wait()).await {
        Ok(Ok(status)) => status.success(),
        _ => {
            stop_child(&mut child).await;
            false
        }
    }
}

fn spawn_child(spec: &Spec, port: u16) -> std::io::Result<Child> {
    let mut command = prepared(spec, &command_line(&spec.run, port), port);
    command.stdout(Stdio::piped());
    command.stderr(Stdio::piped());
    command.kill_on_drop(true);
    command.process_group(0);
    command.spawn()
}

fn prepared(spec: &Spec, run: &str, port: u16) -> Command {
    let run = command_line(run, port);
    let mut words = run.split_whitespace();
    let program = words.next().unwrap_or("");
    let mut command = Command::new(program);
    command.args(words);
    command.current_dir(&spec.project);
    command.env_clear();
    if let Some(path) = std::env::var_os("PATH") {
        command.env("PATH", path);
    }
    if let Some(home) = std::env::var_os("HOME") {
        command.env("HOME", home);
    }
    command.env("PORT", port.to_string());
    for (key, value) in &spec.env {
        command.env(key, value);
    }
    command
}

struct Pumps {
    rx: tokio::sync::mpsc::Receiver<String>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

impl Pumps {
    async fn recv(&mut self) -> Option<String> {
        self.rx.recv().await
    }
}

fn attach_logs(shared: &Shared, id: &str, generation: u64, child: &mut Child) -> Pumps {
    let _ = (shared, id, generation);
    let (tx, rx) = tokio::sync::mpsc::channel(32);
    let mut tasks = Vec::new();
    if let Some(stdout) = child.stdout.take() {
        tasks.push(tokio::spawn(pump(stdout, tx.clone())));
    }
    if let Some(stderr) = child.stderr.take() {
        tasks.push(tokio::spawn(pump(stderr, tx)));
    }
    Pumps { rx, tasks }
}

async fn pump(mut reader: impl AsyncRead + Unpin, tx: tokio::sync::mpsc::Sender<String>) {
    let mut buf = [0u8; 1024];
    loop {
        match reader.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(count) => {
                let chunk = String::from_utf8_lossy(&buf[..count]).into_owned();
                if tx.send(chunk).await.is_err() {
                    break;
                }
            }
        }
    }
}

async fn drain_pumps(shared: &Shared, id: &str, generation: u64, pumps: &mut Pumps) {
    let drain = async {
        while let Some(chunk) = pumps.rx.recv().await {
            push_log(shared, id, generation, &chunk);
        }
    };
    let _ = tokio::time::timeout(Duration::from_secs(1), drain).await;
    for task in pumps.tasks.drain(..) {
        task.abort();
    }
}

async fn stop_child(child: &mut Child) {
    let Some(pid) = child.id() else {
        return;
    };
    signal_group(pid, 15);
    if tokio::time::timeout(STOP_WAIT, child.wait()).await.is_err() {
        signal_group(pid, 9);
        let _ = child.wait().await;
    }
}

fn signal_group(pid: u32, signal: i32) {
    let Ok(raw) = i32::try_from(pid) else {
        return;
    };
    let Some(pid) = rustix::process::Pid::from_raw(raw) else {
        return;
    };
    let sig = if signal == 9 {
        rustix::process::Signal::KILL
    } else {
        rustix::process::Signal::TERM
    };
    let _ = rustix::process::kill_process_group(pid, sig);
}

fn set_state(shared: &Shared, id: &str, generation: u64, state: State) {
    let mut slots = lock(&shared.slots);
    let Some(slot) = slots.get_mut(id) else {
        return;
    };
    if slot.generation != generation || slot.state == state {
        return;
    }
    slot.state = state;
    drop(slots);
    announce(shared, id);
}

fn announce(shared: &Shared, id: &str) {
    let slots = lock(&shared.slots);
    let Some(slot) = slots.get(id) else {
        return;
    };
    let notice = Notice {
        id: id.to_string(),
        name: slot.spec.name.clone(),
        state: slot.state,
        on_crash: slot.spec.on_crash,
    };
    drop(slots);
    let _ = shared.notes.try_send(notice);
}

fn finish(shared: &Shared, id: &str, generation: u64, state: State) {
    set_state(shared, id, generation, state);
    let mut slots = lock(&shared.slots);
    let Some(slot) = slots.get(id) else {
        return;
    };
    if slot.generation != generation || !slot.retire {
        return;
    }
    let port = slot.port;
    slots.remove(id);
    drop(slots);
    lock(&shared.ports).release(port);
}

fn push_log(shared: &Shared, id: &str, generation: u64, chunk: &str) {
    let mut slots = lock(&shared.slots);
    let Some(slot) = slots.get_mut(id) else {
        return;
    };
    if slot.generation != generation {
        return;
    }
    slot.logs.push_str(chunk);
    if slot.logs.len() > LOG_LIMIT {
        let mut start = slot.logs.len() - LOG_LIMIT;
        while start < slot.logs.len() && !slot.logs.is_char_boundary(start) {
            start += 1;
        }
        slot.logs.drain(..start);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spec::{Draft, DraftHealth};

    fn project() -> String {
        std::env::temp_dir()
            .canonicalize()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|_| ".".to_string())
    }

    fn script(body: &str) -> String {
        use std::os::unix::fs::PermissionsExt;
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("mancer-svc-{}-{id}", std::process::id()));
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n"))
            .unwrap_or_else(|error| panic!("{error}"));
        let mut permissions = std::fs::metadata(&path)
            .unwrap_or_else(|error| panic!("{error}"))
            .permissions();
        permissions.set_mode(0o700);
        std::fs::set_permissions(&path, permissions).unwrap_or_else(|error| panic!("{error}"));
        path.display().to_string()
    }

    fn ephemeral(body: &str) -> Spec {
        let mut draft = Draft::persistent("job", project(), script(body));
        draft.session_id = Some("s1".to_string());
        draft.backoff = Some(Duration::from_millis(20));
        draft.restart_max = Some(2);
        Spec::parse(draft).unwrap_or_else(|error| panic!("{error}"))
    }

    async fn wait_for(supervisor: &Supervisor, id: &str, state: State) -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if supervisor.status(id).map(|status| status.state) == Some(state) {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let seen = supervisor
            .status(id)
            .map(|status| status.state.as_str().to_string())
            .unwrap_or_else(|| "missing".to_string());
        Err(format!("state stayed {seen}"))
    }

    #[tokio::test]
    async fn a_live_process_reaches_running_and_stop_reaps_it() -> Result<(), String> {
        let supervisor = Supervisor::attach();
        let status = supervisor
            .start_ephemeral(ephemeral("echo hello\nsleep 30"))
            .map_err(|error| error.to_string())?;
        wait_for(&supervisor, &status.id, State::Running).await?;
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut logs = String::new();
        while Instant::now() < deadline {
            logs = supervisor
                .logs(&status.id)
                .map_err(|error| error.to_string())?;
            if logs.contains("hello") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        if !logs.contains("hello") {
            return Err(format!("logs were {logs}"));
        }
        supervisor
            .stop(&status.id)
            .map_err(|error| error.to_string())?;
        wait_for(&supervisor, &status.id, State::Stopped).await?;
        supervisor.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn a_failing_process_stops_at_max() -> Result<(), String> {
        let supervisor = Supervisor::attach();
        let status = supervisor
            .start_ephemeral(ephemeral("echo boom\nexit 1"))
            .map_err(|error| error.to_string())?;
        wait_for(&supervisor, &status.id, State::Failed).await?;
        let logs = supervisor
            .logs(&status.id)
            .map_err(|error| error.to_string())?;
        let count = logs.matches("boom").count();
        if count != 2 {
            return Err(format!("boom appeared {count} times in {logs}"));
        }
        supervisor.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn logs_keep_the_tail() -> Result<(), String> {
        let supervisor = Supervisor::attach();
        let status = supervisor
            .start_ephemeral(ephemeral(
                "i=0\nwhile [ \"$i\" -lt 5000 ]; do printf '0123456789abcdef\\n'; i=$((i+1)); done\necho END\nsleep 30",
            ))
            .map_err(|error| error.to_string())?;
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut logs = String::new();
        while Instant::now() < deadline {
            logs = supervisor.logs(&status.id).unwrap_or_default();
            if logs.contains("END") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        let _ = supervisor.stop(&status.id);
        supervisor.shutdown().await;
        if !logs.contains("END") {
            return Err("the tail marker was missing".to_string());
        }
        if logs.len() > LOG_LIMIT {
            return Err(format!("logs grew to {}", logs.len()));
        }
        Ok(())
    }

    #[tokio::test]
    async fn two_copies_receive_two_ports() -> Result<(), String> {
        let supervisor = Supervisor::attach();
        let first = supervisor
            .start_ephemeral(ephemeral("echo \"$PORT\"\nsleep 30"))
            .map_err(|error| error.to_string())?;
        let second = supervisor
            .start_ephemeral(ephemeral("echo \"$PORT\"\nsleep 30"))
            .map_err(|error| error.to_string())?;
        if first.port == second.port {
            return Err(format!("both copies used {}", first.port));
        }
        wait_for(&supervisor, &first.id, State::Running).await?;
        wait_for(&supervisor, &second.id, State::Running).await?;
        let left = supervisor.logs(&first.id).unwrap_or_default();
        let right = supervisor.logs(&second.id).unwrap_or_default();
        if !left.contains(&first.port.to_string()) || !right.contains(&second.port.to_string()) {
            return Err(format!("logs were {left} and {right}"));
        }
        supervisor.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn a_missing_program_log_names_the_spawn_error() -> Result<(), String> {
        let supervisor = Supervisor::attach();
        let mut draft = Draft::persistent("missing", project(), "/no/such/mancer-service-binary");
        draft.session_id = Some("s1".to_string());
        draft.backoff = Some(Duration::from_millis(20));
        draft.restart_max = Some(1);
        let spec = Spec::parse(draft).map_err(|error| error.to_string())?;
        let status = supervisor
            .start_ephemeral(spec)
            .map_err(|error| error.to_string())?;
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut logs = String::new();
        while Instant::now() < deadline {
            logs = supervisor
                .logs(&status.id)
                .map_err(|error| error.to_string())?;
            if logs.contains("the process did not start") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        supervisor.shutdown().await;
        if !logs.contains("the process did not start:") {
            return Err(format!("logs were {logs}"));
        }
        if !logs.contains("os error") {
            return Err(format!("spawn error was missing from {logs}"));
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_new_service_is_announced_while_it_is_starting() -> Result<(), String> {
        let supervisor = Supervisor::attach();
        let spec = slow_http("api", &script("sleep 30"));
        supervisor
            .reconcile(vec![spec])
            .map_err(|error| error.to_string())?;
        let notice = supervisor
            .poll_notice()
            .ok_or("a new service sent no notice")?;
        if notice.id != "local/api" || notice.state != State::Starting {
            return Err(format!(
                "notice was {} {}",
                notice.id,
                notice.state.as_str()
            ));
        }
        supervisor.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn remove_drops_a_stopped_record_and_frees_the_name() -> Result<(), String> {
        let supervisor = Supervisor::attach();
        let status = supervisor
            .start_ephemeral(ephemeral("sleep 30"))
            .map_err(|error| error.to_string())?;
        wait_for(&supervisor, &status.id, State::Running).await?;
        supervisor
            .stop(&status.id)
            .map_err(|error| error.to_string())?;
        wait_for(&supervisor, &status.id, State::Stopped).await?;
        supervisor
            .remove(&status.id)
            .map_err(|error| error.to_string())?;
        if supervisor.list().iter().any(|row| row.id == status.id) {
            return Err("a deleted service stayed in the list".to_string());
        }
        if supervisor.status(&status.id).is_some() {
            return Err("a deleted service kept its slot".to_string());
        }
        let again = supervisor
            .start_ephemeral(ephemeral("sleep 30"))
            .map_err(|error| error.to_string())?;
        if again.id != status.id {
            supervisor.shutdown().await;
            return Err(format!("the name came back as {}", again.id));
        }
        supervisor.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn a_removed_service_is_announced_before_the_process_exits() -> Result<(), String> {
        let supervisor = Supervisor::attach();
        let spec = slow_http("api", &script("sleep 30"));
        supervisor
            .reconcile(vec![spec])
            .map_err(|error| error.to_string())?;
        while supervisor.poll_notice().is_some() {}
        supervisor
            .reconcile(Vec::new())
            .map_err(|error| error.to_string())?;
        if supervisor.list().iter().any(|row| row.name == "api") {
            return Err("a retired service stayed in the list".to_string());
        }
        let notice = supervisor
            .poll_notice()
            .ok_or("removing a service sent no notice")?;
        if notice.id != "local/api" {
            return Err(format!("notice was {}", notice.id));
        }
        supervisor.shutdown().await;
        Ok(())
    }

    fn slow_http(name: &str, run: &str) -> Spec {
        let mut draft = Draft::persistent(name, project(), run);
        draft.health = Some(DraftHealth::Http {
            url: "http://127.0.0.1:${port}/health".to_string(),
            every: "30s".to_string(),
        });
        Spec::parse(draft).unwrap_or_else(|error| panic!("{error}"))
    }

    #[tokio::test]
    async fn an_adjusted_service_is_announced_before_it_is_healthy() -> Result<(), String> {
        let supervisor = Supervisor::attach();
        supervisor
            .reconcile(vec![slow_http("api", &script("sleep 30"))])
            .map_err(|error| error.to_string())?;
        while supervisor.poll_notice().is_some() {}
        supervisor
            .reconcile(vec![slow_http("api", &script("sleep 31"))])
            .map_err(|error| error.to_string())?;
        let mut saw_start = false;
        while let Some(notice) = supervisor.poll_notice() {
            if notice.id == "local/api" && notice.state == State::Starting {
                saw_start = true;
            }
        }
        if !saw_start {
            return Err("an adjusted service sent no starting notice".to_string());
        }
        let rows = supervisor.list();
        if rows.len() != 1 || rows[0].name != "api" || rows[0].state != State::Starting {
            return Err(format!(
                "list was {}",
                rows.iter()
                    .map(|row| format!("{} {}", row.name, row.state.as_str()))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        supervisor.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn an_unchanged_spec_stays_up() -> Result<(), String> {
        let supervisor = Supervisor::attach();
        let mut draft = Draft::persistent("api", project(), script("echo once\nsleep 30"));
        draft.backoff = Some(Duration::from_millis(20));
        let spec = Spec::parse(draft).map_err(|error| error.to_string())?;
        supervisor
            .reconcile(vec![spec.clone()])
            .map_err(|error| error.to_string())?;
        let id = spec.id();
        wait_for(&supervisor, &id, State::Running).await?;
        supervisor
            .reconcile(vec![spec])
            .map_err(|error| error.to_string())?;
        tokio::time::sleep(Duration::from_millis(80)).await;
        let logs = supervisor.logs(&id).unwrap_or_default();
        if logs.matches("once").count() != 1 {
            return Err(format!("the process restarted: {logs}"));
        }
        supervisor.shutdown().await;
        Ok(())
    }

    #[test]
    fn http_health_parses_a_loopback_port() -> Result<(), String> {
        let (port, path) = http_request("http://127.0.0.1:41000/health").ok_or("missing")?;
        if port != 41000 || path != "/health" {
            return Err(format!("{port} {path}"));
        }
        if http_request("http://example.com/health").is_some() {
            return Err("a remote url was accepted".to_string());
        }
        let _ = DraftHealth::Process {
            every: "10s".to_string(),
        };
        Ok(())
    }
}
