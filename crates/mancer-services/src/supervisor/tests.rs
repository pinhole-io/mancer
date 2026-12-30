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
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap_or_else(|error| panic!("{error}"));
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

fn alive(pid: &str) -> bool {
    let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
        return false;
    };
    stat.rsplit_once(')')
        .is_some_and(|(_, rest)| !rest.trim_start().starts_with('Z'))
}

async fn wait_log(supervisor: &Supervisor, id: &str, marker: &str) -> Result<String, String> {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        let logs = supervisor.logs(id).map_err(|error| error.to_string())?;
        if logs.contains(marker) {
            return Ok(logs);
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    Err(format!("logs never held {marker}"))
}

#[tokio::test]
async fn stop_keeps_an_always_restart_service_stopped() -> Result<(), String> {
    let supervisor = Supervisor::attach();
    let mut spec = ephemeral("echo up\nsleep 30");
    spec.policy = RestartPolicy::Always;
    let status = supervisor
        .start_ephemeral(spec)
        .map_err(|error| error.to_string())?;
    wait_log(&supervisor, &status.id, "up").await?;
    supervisor
        .stop(&status.id)
        .map_err(|error| error.to_string())?;
    wait_for(&supervisor, &status.id, State::Stopped).await?;
    tokio::time::sleep(Duration::from_millis(150)).await;
    let logs = supervisor.logs(&status.id).unwrap_or_default();
    let state = supervisor.status(&status.id).map(|row| row.state);
    supervisor.shutdown().await;
    if logs.matches("up").count() != 1 || state != Some(State::Stopped) {
        return Err(format!("the service came back: {logs}"));
    }
    Ok(())
}

#[tokio::test]
async fn stop_reaps_a_grandchild_that_ignores_term() -> Result<(), String> {
    let supervisor = Supervisor::attach();
    let spec =
        ephemeral("sh -c 'trap \"\" TERM; echo grandchild=$$; while :; do sleep 1; done' &\nwait");
    let status = supervisor
        .start_ephemeral(spec)
        .map_err(|error| error.to_string())?;
    wait_log(&supervisor, &status.id, "grandchild=").await?;
    tokio::time::sleep(Duration::from_millis(50)).await;
    let logs = supervisor.logs(&status.id).unwrap_or_default();
    let pid = logs
        .split("grandchild=")
        .nth(1)
        .and_then(|rest| rest.lines().next())
        .ok_or_else(|| format!("no pid in {logs}"))?
        .trim()
        .to_string();
    supervisor
        .stop(&status.id)
        .map_err(|error| error.to_string())?;
    wait_for(&supervisor, &status.id, State::Stopped).await?;
    let left = alive(&pid);
    if left {
        let _ = std::process::Command::new("kill")
            .args(["-9", &pid])
            .status();
    }
    supervisor.shutdown().await;
    if left {
        return Err(format!("grandchild {pid} outlived the stop"));
    }
    Ok(())
}

#[tokio::test]
async fn set_restart_changes_policy_and_keeps_the_process() -> Result<(), String> {
    let supervisor = Supervisor::attach();
    let status = supervisor
        .start_ephemeral(ephemeral("echo up\nsleep 0.4\nexit 1"))
        .map_err(|error| error.to_string())?;
    wait_log(&supervisor, &status.id, "up").await?;
    let changed = supervisor
        .set_restart(&status.id, RestartPolicy::Never)
        .map_err(|error| error.to_string())?;
    if changed.restart != RestartPolicy::Never || changed.state != State::Running {
        return Err(format!("status was {changed:?}"));
    }
    wait_for(&supervisor, &status.id, State::Failed).await?;
    let logs = supervisor.logs(&status.id).unwrap_or_default();
    supervisor.shutdown().await;
    if logs.matches("up").count() != 1 {
        return Err(format!("the process ran again: {logs}"));
    }
    Ok(())
}

#[tokio::test]
async fn a_policy_only_reconcile_keeps_the_process() -> Result<(), String> {
    let supervisor = Supervisor::attach();
    let draft = Draft::persistent("api", project(), script("echo once\nsleep 30"));
    let spec = Spec::parse(draft).map_err(|error| error.to_string())?;
    supervisor
        .reconcile(vec![spec.clone()])
        .map_err(|error| error.to_string())?;
    let id = spec.id();
    wait_log(&supervisor, &id, "once").await?;
    let mut next = spec;
    next.policy = RestartPolicy::Always;
    supervisor
        .reconcile(vec![next])
        .map_err(|error| error.to_string())?;
    tokio::time::sleep(Duration::from_millis(80)).await;
    let logs = supervisor.logs(&id).unwrap_or_default();
    let policy = supervisor.status(&id).map(|row| row.restart);
    supervisor.shutdown().await;
    if logs.matches("once").count() != 1 || policy != Some(RestartPolicy::Always) {
        return Err(format!("reconcile left {policy:?}: {logs}"));
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_and_wait_returns_after_the_service_stops() -> Result<(), String> {
    let supervisor = Supervisor::attach();
    let status = supervisor
        .start_ephemeral(ephemeral("echo up\nsleep 30"))
        .map_err(|error| error.to_string())?;
    wait_log(&supervisor, &status.id, "up").await?;
    supervisor
        .stop_and_wait(&status.id)
        .map_err(|error| error.to_string())?;
    let state = supervisor.status(&status.id).map(|row| row.state);
    supervisor.shutdown().await;
    if state != Some(State::Stopped) {
        return Err(format!("state was {state:?}"));
    }
    Ok(())
}
