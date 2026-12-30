use super::http::{command_ok, http_ok};
use super::pump_reconcile::Pumps;
use super::*;

pub(super) async fn wait_child(
    watch: &Watch<'_>,
    child: &mut Child,
    pumps: &mut Pumps,
) -> Option<i32> {
    let Watch {
        shared,
        id,
        generation,
        stop,
        spec,
        port,
    } = *watch;
    let every = health_every(&spec.health);
    let group = child.id();
    loop {
        tokio::select! {
            biased;
            () = stop.cancelled() => {
                stop_child(child).await;
                return None;
            }
            status = child.wait() => {
                reap_group(group).await;
                return status.ok().and_then(|status| status.code());
            }
            chunk = pumps.recv() => {
                if let Some(chunk) = chunk {
                    push_log(shared, id, generation, &chunk);
                }
            }
            () = tokio::time::sleep(every) => {
                let alive = child.id().is_some();
                let healthy = if alive {
                    tokio::select! {
                        () = stop.cancelled() => {
                            stop_child(child).await;
                            return None;
                        }
                        healthy = health_ok(spec, port) => healthy,
                    }
                } else {
                    false
                };
                let state = if healthy { State::Running } else { State::Unhealthy };
                set_state(shared, id, generation, state);
            }
        }
    }
}

pub(super) fn health_every(health: &Health) -> Duration {
    match health {
        Health::Process { every }
        | Health::Http { every, .. }
        | Health::Tcp { every, .. }
        | Health::Command { every, .. } => *every,
    }
}

pub(super) async fn health_ok(spec: &Spec, port: u16) -> bool {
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

pub(super) fn spawn_child(spec: &Spec, port: u16) -> std::io::Result<Child> {
    let mut command = prepared(spec, &command_line(&spec.run, port), port);
    command.stdout(Stdio::piped());
    command.stderr(Stdio::piped());
    command.kill_on_drop(true);
    command.process_group(0);
    command.spawn()
}

pub(super) fn prepared(spec: &Spec, run: &str, port: u16) -> Command {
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

pub(super) fn attach_logs(shared: &Shared, id: &str, generation: u64, child: &mut Child) -> Pumps {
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

pub(super) async fn pump(
    mut reader: impl AsyncRead + Unpin,
    tx: tokio::sync::mpsc::Sender<String>,
) {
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

pub(super) async fn drain_pumps(shared: &Shared, id: &str, generation: u64, pumps: &mut Pumps) {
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

pub(super) async fn stop_child(child: &mut Child) {
    let Some(pid) = child.id() else {
        return;
    };
    signal_group(pid, 15);
    let deadline = tokio::time::Instant::now() + STOP_WAIT;
    if tokio::time::timeout_at(deadline, child.wait())
        .await
        .is_err()
    {
        signal_group(pid, 9);
        let _ = child.wait().await;
    }
    end_group(pid, deadline).await;
}

/// Ends the members a finished leader left in its process group.
async fn reap_group(group: Option<u32>) {
    let Some(pid) = group else {
        return;
    };
    if !group_alive(pid) {
        return;
    }
    signal_group(pid, 15);
    end_group(pid, tokio::time::Instant::now() + STOP_WAIT).await;
}

async fn end_group(pid: u32, deadline: tokio::time::Instant) {
    if group_gone_by(pid, deadline).await {
        return;
    }
    signal_group(pid, 9);
    group_gone_by(pid, tokio::time::Instant::now() + KILL_WAIT).await;
}

async fn group_gone_by(pid: u32, deadline: tokio::time::Instant) -> bool {
    while group_alive(pid) {
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    true
}

fn group_alive(pid: u32) -> bool {
    i32::try_from(pid)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
        .is_some_and(|pid| rustix::process::test_kill_process_group(pid).is_ok())
}

pub(super) fn signal_group(pid: u32, signal: i32) {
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

pub(super) fn set_state(shared: &Shared, id: &str, generation: u64, state: State) {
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

pub(super) fn announce(shared: &Shared, id: &str) {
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

pub(super) fn finish(shared: &Shared, id: &str, generation: u64, state: State) {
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

pub(super) fn push_log(shared: &Shared, id: &str, generation: u64, chunk: &str) {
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

pub(super) fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}
