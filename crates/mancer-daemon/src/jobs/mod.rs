//! Socket methods for schedules and triggers.
//!
//! The callback runs on the Lua thread. A session request is recorded.
//! The daemon starts that worker later. `mancer.notify.whatsapp` is recorded
//! and is not sent.

use std::collections::VecDeque;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use mancer_lua::{EventPayload, Reload, Runtime};
use mancer_protocol::valid_job_target;
use mancer_schedule::{
    Board, CHAIN_CAP, Finish, Row, Run, Saved, format_unix, parse_catch_up, parse_overlap,
    parse_rate, parse_when, rate_label, read_header, schedule_label, valid_event_name, valid_name,
};

mod agent;
mod enabled;
mod launch;

use agent::{now_unix, write_job};

const FIRE_BUDGET: u32 = 16;
const ASK_CAP: usize = 8;
const AGENT_CAP: usize = 16;
const AUDIT_CAP: u64 = 65_536;

pub struct JobAsk {
    pub run: u64,
    pub name: String,
    pub prompt: String,
    pub agent: String,
    pub project: Option<String>,
    pub worktree: bool,
}

struct Launch<'a> {
    name: &'a str,
    event: &'a str,
    payload: EventPayload,
    depth: u32,
    force: bool,
}

pub struct JobHost {
    board: Mutex<Board>,
    asks: Mutex<VecDeque<JobAsk>>,
    config_dir: Option<PathBuf>,
    paused_all: AtomicBool,
    jobs_off: AtomicBool,
}

pub struct AgentDraft {
    pub name: String,
    pub kind: String,
    pub when: String,
    pub prompt: String,
    pub project: String,
    pub agent: String,
    pub target_agent: String,
    pub reason: String,
    pub worktree: bool,
}

pub struct JobDraft {
    pub name: String,
    pub when: String,
    pub catch_up: String,
    pub overlap: String,
    pub rate: String,
    pub prompt: String,
    pub project: String,
    pub agent: String,
    pub worktree: bool,
    pub previous: String,
}

pub enum JobOp {
    List,
    Run(String),
    Pause(String),
    Resume(String),
    Save(JobDraft),
    Remove(String),
}

fn requeue(board: &Board) -> VecDeque<JobAsk> {
    let mut asks = VecDeque::new();
    for run in board.runs().iter().rev().filter(|run| !run.done) {
        if asks.len() >= ASK_CAP {
            break;
        }
        asks.push_back(JobAsk {
            run: run.id,
            name: run.name.clone(),
            prompt: run.message.clone(),
            agent: run.agent.clone(),
            project: (!run.project.is_empty()).then(|| run.project.clone()),
            worktree: run.worktree,
        });
    }
    asks
}

fn run_rows(board: &Board) -> Vec<serde_json::Value> {
    board
        .runs()
        .iter()
        .map(|run| {
            let row = mancer_protocol::JobRun {
                name: run.name.clone(),
                at: format_unix(run.unix),
                message: run.message.clone(),
                response: run.response.clone(),
                thread: run.thread.clone(),
                agent: run.agent.clone(),
                done: run.done,
            };
            serde_json::to_value(&row).unwrap_or_else(|_| serde_json::json!({}))
        })
        .collect()
}

fn row_json(_dir: Option<&Path>, row: Row) -> serde_json::Value {
    let status = mancer_protocol::JobStatus {
        id: row.name.clone(),
        name: row.name.clone(),
        when: row.when.clone(),
        next: row.next.clone(),
        last_result: row.last_result.clone(),
        paused: row.paused,
        owner: row.owner.clone(),
        created_by: row.created_by.clone(),
        session: row.session.clone(),
        kind: if row.schedule {
            "schedule".to_string()
        } else {
            "event".to_string()
        },
        catch_up: row.catch_up.clone(),
        overlap: row.overlap.clone(),
        rate: row.rate.clone(),
        prompt: row.prompt.clone(),
        project: row.project.clone(),
        agent: row.agent.clone(),
        worktree: row.worktree,
        managed: row.schedule && row.owner == "user" && !row.prompt.is_empty(),
    };
    serde_json::to_value(&status).unwrap_or_else(|_| serde_json::json!({}))
}

fn render_job(draft: &JobDraft) -> Result<String, String> {
    if !valid_name(&draft.name) {
        return Err("invalid job name".to_string());
    }
    if draft.prompt.len() > 4_096 || draft.project.len() > 4_096 {
        return Err("a job field is too long".to_string());
    }
    if draft.project.contains(['\0', '\n', '\r']) || draft.prompt.contains('\0') {
        return Err("invalid session field".to_string());
    }
    let target_agent = if draft.agent.is_empty() {
        "mine"
    } else {
        draft.agent.as_str()
    };
    if !valid_job_target(target_agent) {
        return Err("invalid session agent".to_string());
    }
    let schedule = parse_when(&draft.when).map_err(|error| error.to_string())?;
    let catch_up = parse_catch_up(&draft.catch_up).map_err(|error| error.to_string())?;
    let overlap = parse_overlap(&draft.overlap).map_err(|error| error.to_string())?;
    let rate = parse_rate(&draft.rate).map_err(|error| error.to_string())?;
    Ok(format!(
        "-- @mancer managed\nmancer.every({}, {{\n  name = {},\n  catch_up = {},\n  overlap = {},\n  rate = {},\n}}, function(ctx)\n  ctx:session({{\n    agent = {},\n    project = {},\n    prompt = {},\n    worktree = {},\n  }})\nend)\n",
        lua_quote(&schedule_label(&schedule)),
        lua_quote(&draft.name),
        lua_quote(catch_up.as_str()),
        lua_quote(overlap.as_str()),
        lua_quote(&rate_label(rate)),
        lua_quote(target_agent),
        lua_quote(&draft.project),
        lua_quote(&draft.prompt),
        lua_bool(draft.worktree),
    ))
}

fn lua_bool(value: bool) -> &'static str {
    if value { "true" } else { "false" }
}

fn lua_quote(text: &str) -> String {
    let mut out = String::from("\"");
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

fn render_agent(draft: &AgentDraft) -> Result<String, String> {
    if !valid_name(&draft.name) || !valid_name(&draft.agent) {
        return Err("invalid job name".to_string());
    }
    let target_agent = if draft.target_agent.is_empty() {
        "mine"
    } else {
        draft.target_agent.as_str()
    };
    if !valid_job_target(target_agent) {
        return Err("invalid session agent".to_string());
    }
    if draft.prompt.len() > 4_096 || draft.project.len() > 4_096 || draft.reason.len() > 120 {
        return Err("a job field is too long".to_string());
    }
    if draft.project.contains(['\0', '\n', '\r'])
        || draft.prompt.contains('\0')
        || draft.reason.contains(['\0', '\n', '\r'])
    {
        return Err("invalid session field".to_string());
    }
    let header = format!(
        "-- @mancer created_by {}\n-- @mancer session mcp\n-- @mancer reason {}\n",
        draft.agent, draft.reason
    );
    let body = match draft.kind.as_str() {
        "schedule" => {
            let schedule = parse_when(&draft.when).map_err(|error| error.to_string())?;
            format!(
                "mancer.every({}, {{\n  name = {},\n  catch_up = \"once\",\n  overlap = \"skip\",\n  rate = \"1m\",\n}}, function(ctx)\n  ctx:session({{\n    agent = {},\n    project = {},\n    prompt = {},\n    worktree = {},\n  }})\nend)\n",
                lua_quote(&schedule_label(&schedule)),
                lua_quote(&draft.name),
                lua_quote(target_agent),
                lua_quote(&draft.project),
                lua_quote(&draft.prompt),
                lua_bool(draft.worktree),
            )
        }
        "event" => {
            if !valid_event_name(&draft.when) {
                return Err("invalid event name".to_string());
            }
            format!(
                "mancer.on({}, {{\n  name = {},\n}}, function(ctx, _ev)\n  ctx:session({{\n    agent = {},\n    project = {},\n    prompt = {},\n    worktree = {},\n  }})\nend)\n",
                lua_quote(&draft.when),
                lua_quote(&draft.name),
                lua_quote(target_agent),
                lua_quote(&draft.project),
                lua_quote(&draft.prompt),
                lua_bool(draft.worktree),
            )
        }
        _ => return Err("invalid job kind".to_string()),
    };
    Ok(format!("{header}{body}"))
}

fn agent_path(dir: &Path, name: &str) -> Result<PathBuf, String> {
    if !valid_name(name) {
        return Err("invalid job name".to_string());
    }
    Ok(dir
        .join("automations")
        .join("agent")
        .join(format!("{name}.lua")))
}

fn agent_count(dir: &Path, agent: &str) -> Result<usize, String> {
    let folder = dir.join("automations").join("agent");
    if !folder.is_dir() {
        return Ok(0);
    }
    let mut count = 0;
    for entry in fs::read_dir(&folder)
        .map_err(|error| format!("failed to read {}: {error}", folder.display()))?
    {
        let path = entry
            .map_err(|error| format!("failed to read {}: {error}", folder.display()))?
            .path();
        if path.extension().is_none_or(|ext| ext != "lua") {
            continue;
        }
        let text = fs::read_to_string(&path)
            .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
        if read_header(&text).created_by == agent {
            count += 1;
        }
    }
    Ok(count)
}

fn append_audit(dir: &Path, tool: &str, target: &str, ok: bool) -> Result<(), String> {
    let folder = dir.join("automations");
    fs::create_dir_all(&folder)
        .map_err(|error| format!("failed to write {}: {error}", folder.display()))?;
    let path = folder.join("audit.log");
    let flag = if ok { "ok" } else { "err" };
    let line = format!(
        "{} {flag} {} {}\n",
        now_unix(),
        one_token(tool),
        one_token(target)
    );
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|error| format!("failed to write {}: {error}", path.display()))?;
    file.write_all(line.as_bytes())
        .map_err(|error| format!("failed to write {}: {error}", path.display()))?;
    let mut permissions = fs::metadata(&path)
        .map_err(|error| format!("failed to write {}: {error}", path.display()))?
        .permissions();
    permissions.set_mode(0o600);
    fs::set_permissions(&path, permissions)
        .map_err(|error| format!("failed to write {}: {error}", path.display()))?;
    let length = fs::metadata(&path)
        .map_err(|error| format!("failed to write {}: {error}", path.display()))?
        .len();
    if length > AUDIT_CAP {
        trim_audit(&path)?;
    }
    Ok(())
}

fn one_token(text: &str) -> String {
    let flat: String = text
        .chars()
        .map(|ch| if ch.is_whitespace() { ' ' } else { ch })
        .take(64)
        .collect();
    if flat.is_empty() {
        "-".to_string()
    } else {
        flat
    }
}

fn trim_audit(path: &Path) -> Result<(), String> {
    let text = fs::read_to_string(path)
        .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
    let start = text.len().saturating_sub(32_768);
    let tail = text[start..]
        .split_once('\n')
        .map(|(_, rest)| rest)
        .unwrap_or("");
    write_job(path, tail)
}

#[cfg(test)]
mod tests;
