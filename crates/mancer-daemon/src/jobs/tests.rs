use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;

use mancer_lua::InMemoryStore;
use serde_json::Value;

use super::*;

fn draft(name: &str, previous: &str) -> JobDraft {
    JobDraft {
        name: name.to_string(),
        when: "daily 08:00".to_string(),
        catch_up: "once".to_string(),
        overlap: "skip".to_string(),
        rate: "60s".to_string(),
        prompt: "say \"hi\"".to_string(),
        project: "/srv/acme".to_string(),
        agent: "bot:qa-1".to_string(),
        worktree: true,
        previous: previous.to_string(),
    }
}

#[test]
fn a_saved_job_round_trips_and_a_custom_file_stays() -> Result<(), String> {
    let dir = std::env::temp_dir().join(format!("mancer-job-ui-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    let lua = Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()))
        .map_err(|error| error.to_string())?;
    let host = JobHost::open(&lua, Some(dir.clone()))?;
    host.run(&lua, JobOp::Save(draft("triage", "")))?;
    let path = dir.join("automations").join("triage.lua");
    let mode = fs::metadata(&path)
        .map_err(|error| error.to_string())?
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);
    let listed = host.run(&lua, JobOp::List)?;
    let job = &listed["jobs"][0];
    assert_eq!(job["prompt"], Value::String("say \"hi\"".to_string()));
    assert_eq!(job["project"], "/srv/acme");
    assert_eq!(job["agent"], "bot:qa-1");
    assert_eq!(job["worktree"], true);
    assert_eq!(job["managed"], true);
    assert_eq!(job["rate"], "1m");
    let custom = dir.join("automations").join("custom.lua");
    fs::write(
        &custom,
        "mancer.every(\"hourly\", { name = \"custom\" }, function() end)\n",
    )
    .map_err(|error| error.to_string())?;
    let refused = host.run(&lua, JobOp::Save(draft("custom", "")));
    assert!(refused.is_err());
    assert!(
        fs::read_to_string(&custom)
            .map_err(|error| error.to_string())?
            .contains("hourly")
    );
    host.run(&lua, JobOp::Save(draft("morning", "triage")))?;
    assert!(!path.exists());
    host.run(&lua, JobOp::Remove("morning".to_string()))?;
    assert!(host.run(&lua, JobOp::Save(draft("../x", ""))).is_err());
    host.run(&lua, JobOp::Save(draft("triage", "")))?;
    host.run(&lua, JobOp::Run("triage".to_string()))?;
    let listed = host.run(&lua, JobOp::List)?;
    assert_eq!(listed["runs"][0]["name"], "triage");
    assert_eq!(listed["runs"][0]["message"], "say \"hi\"");
    assert_eq!(listed["runs"][0]["agent"], "bot:qa-1");
    assert_eq!(listed["runs"][0]["done"], false);
    assert_eq!(listed["runs"][0]["response"], "");
    let host = JobHost::open(&lua, Some(dir.clone()))?;
    let listed = host.run(&lua, JobOp::List)?;
    assert_eq!(listed["runs"][0]["message"], "say \"hi\"");
    assert_eq!(listed["runs"][0]["agent"], "bot:qa-1");
    assert_eq!(listed["runs"][0]["done"], false);
    let ask = host.take_ask().ok_or_else(|| "missing ask".to_string())?;
    assert_eq!(ask.agent, "bot:qa-1");
    assert_eq!(ask.project.as_deref(), Some("/srv/acme"));
    assert!(ask.worktree);
    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

fn agent_draft(name: &str) -> AgentDraft {
    AgentDraft {
        name: name.to_string(),
        kind: "schedule".to_string(),
        when: "daily 08:00".to_string(),
        prompt: "check the logs".to_string(),
        project: "acme".to_string(),
        agent: "harn".to_string(),
        target_agent: "mine".to_string(),
        reason: "watch".to_string(),
        worktree: false,
    }
}

#[test]
fn an_agent_job_is_tagged_capped_and_paused() -> Result<(), String> {
    let dir = std::env::temp_dir().join(format!("mancer-agent-job-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    let lua = Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()))
        .map_err(|error| error.to_string())?;
    let host = JobHost::open(&lua, Some(dir.clone()))?;
    host.save_agent(&lua, &agent_draft("watch"))?;
    let listed = host.run(&lua, JobOp::List)?;
    assert_eq!(listed["jobs"][0]["created_by"], "harn");
    let audit = fs::read_to_string(dir.join("automations").join("audit.log"))
        .map_err(|error| error.to_string())?;
    assert!(audit.contains("automations.save watch"));
    assert!(!audit.contains("check the logs"));
    let mut other = agent_draft("watch");
    other.agent = "other".to_string();
    assert!(host.save_agent(&lua, &other).is_err());
    host.pause_all();
    assert!(host.run(&lua, JobOp::Run("watch".to_string())).is_err());
    host.resume_all();
    for index in 0..AGENT_CAP {
        let mut draft = agent_draft(&format!("job{index}"));
        if index == 0 {
            draft.name = "watch".to_string();
        }
        host.save_agent(&lua, &draft)?;
    }
    assert!(host.save_agent(&lua, &agent_draft("extra")).is_err());
    assert!(host.save_agent(&lua, &agent_draft("../x")).is_err());
    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn an_agent_job_keeps_the_worktree_flag() -> Result<(), String> {
    let dir = std::env::temp_dir().join(format!("mancer-agent-tree-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    let lua = Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()))
        .map_err(|error| error.to_string())?;
    let host = JobHost::open(&lua, Some(dir.clone()))?;
    let mut tree = agent_draft("trees");
    tree.worktree = true;
    tree.target_agent = "chief".to_string();
    host.save_agent(&lua, &tree)?;
    let text = fs::read_to_string(dir.join("automations").join("agent").join("trees.lua"))
        .map_err(|error| error.to_string())?;
    assert!(text.contains("worktree = true"));
    assert!(text.contains("agent = \"chief\""));
    let fired = lua
        .fire_job("trees", "", "")
        .map_err(|error| error.to_string())?;
    assert!(fired.worktree);
    assert_eq!(fired.agent, "chief");
    host.run(&lua, JobOp::Run("trees".to_string()))?;
    let host = JobHost::open(&lua, Some(dir.clone()))?;
    let ask = host.take_ask().ok_or_else(|| "missing ask".to_string())?;
    assert!(ask.worktree);
    assert_eq!(ask.agent, "chief");
    assert_eq!(ask.prompt, "check the logs");
    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn a_job_list_frame_runs_without_a_socket() -> Result<(), String> {
    let frame = mancer_protocol::ClientFrame::JobList {
        id: 1,
        session_id: mancer_protocol::SessionId::new("desk").map_err(|error| error.to_string())?,
    };
    let mancer_protocol::ClientFrame::JobList { .. } = frame else {
        return Err("expected job list frame".to_string());
    };
    let lua = Runtime::open(None, Arc::new(InMemoryStore::default()))
        .map_err(|error| error.to_string())?;
    let host = JobHost::open(&lua, None)?;
    let listed = host.run(&lua, JobOp::List)?;
    assert!(listed.get("jobs").is_some());
    assert!(listed.get("runs").is_some());
    Ok(())
}

#[test]
fn jobs_off_skips_the_tick_and_refuses_run_and_save() -> Result<(), String> {
    let dir = std::env::temp_dir().join(format!("mancer-jobs-off-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    let lua = Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()))
        .map_err(|error| error.to_string())?;
    let host = JobHost::open(&lua, Some(dir.clone()))?;
    host.set_jobs_enabled(false);
    assert!(
        host.tick(&lua)
            .map_err(|error| error.to_string())?
            .is_empty()
    );
    assert!(host.run(&lua, JobOp::Run("watch".to_string())).is_err());
    let saved = host.run(&lua, JobOp::Save(draft("watch", "")));
    assert!(saved.is_err());
    let again = JobHost::open(&lua, Some(dir.clone()))?;
    assert!(again.jobs_enabled());
    again.set_jobs_enabled(false);
    assert!(
        again
            .tick(&lua)
            .map_err(|error| error.to_string())?
            .is_empty()
    );
    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn jobs_off_does_not_set_the_global_pause() -> Result<(), String> {
    let lua = Runtime::open(None, Arc::new(InMemoryStore::default()))
        .map_err(|error| error.to_string())?;
    let host = JobHost::open(&lua, None)?;
    host.set_jobs_enabled(false);
    assert!(!host.jobs_enabled());
    assert!(
        !host.paused_all(),
        "turning jobs off must not pause delegated prompts"
    );
    host.pause_all();
    assert!(host.paused_all());
    host.set_jobs_enabled(true);
    assert!(host.jobs_enabled());
    assert!(
        host.paused_all(),
        "turning jobs on must not resume an explicit pause"
    );
    Ok(())
}

#[test]
fn a_turn_event_fires_the_matching_job() -> Result<(), String> {
    let dir = std::env::temp_dir().join(format!("mancer-job-event-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let automations = dir.join("automations");
    fs::create_dir_all(&automations).map_err(|error| error.to_string())?;
    fs::write(
        automations.join("watch.lua"),
        "mancer.on(\"turn.finished\", { name = \"watch\" }, function(ctx, ev)\n  ctx:session({ agent = \"mine\", prompt = ev.agent })\nend)\n",
    )
    .map_err(|error| error.to_string())?;
    let lua = Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()))
        .map_err(|error| error.to_string())?;
    let host = JobHost::open(&lua, Some(dir.clone()))?;
    host.emit_event(
        &lua,
        "turn.finished",
        &EventPayload {
            agent: "harn".to_string(),
            ok: true,
            ..EventPayload::default()
        },
    )?;
    let ask = host.take_ask().ok_or_else(|| "missing ask".to_string())?;
    assert_eq!(ask.prompt, "harn");
    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn require_review_pauses_a_new_agent_job_until_resume() -> Result<(), String> {
    let dir = std::env::temp_dir().join(format!("mancer-job-review-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("automations/agent")).map_err(|error| error.to_string())?;
    fs::write(
        dir.join("agents.lua"),
        "mancer.agent({ name = \"harn\", argv = { \"harn\", \"acp\" }, require_review = true })\n",
    )
    .map_err(|error| error.to_string())?;
    fs::write(
        dir.join("automations/agent/watch.lua"),
        "-- @mancer created_by harn\n-- @mancer session thread-1\n-- @mancer reason watch\nmancer.on(\"service.crashed\", { name = \"watch\" }, function(ctx, ev)\n  ctx:session({ agent = \"mine\", prompt = ev.service.name })\nend)\n",
    )
    .map_err(|error| error.to_string())?;
    let lua = Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()))
        .map_err(|error| error.to_string())?;
    let host = JobHost::open(&lua, Some(dir.clone()))?;
    let listed = host.run(&lua, JobOp::List)?;
    assert_eq!(listed["jobs"][0]["paused"], true);
    host.run(&lua, JobOp::Resume("watch".to_string()))?;
    let host = JobHost::open(&lua, Some(dir.clone()))?;
    let listed = host.run(&lua, JobOp::List)?;
    assert_eq!(listed["jobs"][0]["paused"], false);
    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn weekly_ideas_automation_starts_paused_until_resumed() -> Result<(), String> {
    let dir = std::env::temp_dir().join(format!("mancer-weekly-ideas-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    crate::config_seed::prepare_config_dir(&dir).map_err(|error| error.to_string())?;
    let lua = Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()))
        .map_err(|error| error.to_string())?;
    let host = JobHost::open(&lua, Some(dir.clone()))?;
    let listed = host.run(&lua, JobOp::List)?;
    let jobs = listed["jobs"].as_array().ok_or("missing jobs array")?;
    let weekly = jobs
        .iter()
        .find(|job| job["name"] == crate::chief::ideas::WEEKLY_IDEAS_JOB_NAME)
        .ok_or("missing weekly-ideas job")?;
    assert_eq!(weekly["paused"], true);
    assert_eq!(weekly["when"], "0 9 * * 1");

    host.run(
        &lua,
        JobOp::Resume(crate::chief::ideas::WEEKLY_IDEAS_JOB_NAME.to_string()),
    )?;
    let host = JobHost::open(&lua, Some(dir.clone()))?;
    let listed = host.run(&lua, JobOp::List)?;
    let weekly = listed["jobs"]
        .as_array()
        .ok_or("missing jobs array")?
        .iter()
        .find(|job| job["name"] == crate::chief::ideas::WEEKLY_IDEAS_JOB_NAME)
        .ok_or("missing weekly-ideas job")?;
    assert_eq!(weekly["paused"], false);
    let _ = fs::remove_dir_all(&dir);
    Ok(())
}
