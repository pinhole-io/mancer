//! Socket operations on one agent thread log.

use std::path::PathBuf;
use std::sync::Mutex;

use mancer_protocol::{LogKind, TurnSource};
use serde_json::{Value, json};

use crate::agents::{self, Roster};
use crate::checkpoint::{self, Capture};
use crate::review;
use crate::thread_log::LogDraft;

pub(crate) enum ThreadOp {
    Log {
        agent: String,
        id: String,
        after: u64,
        limit: usize,
    },
    Rewind {
        agent: String,
        id: String,
        seq: u64,
    },
    Comment {
        agent: String,
        id: String,
        parent: u64,
        text: String,
    },
    Mount {
        agent: String,
        id: String,
    },
}

pub(crate) fn run(roster: &Mutex<Roster>, busy: bool, op: ThreadOp) -> Result<Value, String> {
    match op {
        ThreadOp::Log {
            agent,
            id,
            after,
            limit,
        } => {
            let log = agents::logs(roster);
            let view = log.page(&agent, &id, after, limit)?;
            Ok(json!({ "records": view.records, "head": view.head }))
        }
        ThreadOp::Rewind { agent, id, seq } => rewind(roster, busy, &agent, &id, seq),
        ThreadOp::Comment {
            agent,
            id,
            parent,
            text,
        } => comment(roster, &agent, &id, parent, &text),
        ThreadOp::Mount { agent, id } => mount(roster, &agent, &id),
    }
}

pub(crate) fn archive_for_review(roster: &Mutex<Roster>, review_id: &str) {
    let Some((agent, id)) = agents::thread_for_review(roster, review_id) else {
        return;
    };
    let log = agents::logs(roster);
    let _ = log.archive(&agent, &id);
}

fn rewind(
    roster: &Mutex<Roster>,
    busy: bool,
    agent: &str,
    id: &str,
    seq: u64,
) -> Result<Value, String> {
    if busy {
        return Err("a turn is running".to_string());
    }
    let (folder, review_id) = agents::thread_checkout(roster, agent, id)?;
    if review_id.is_empty() {
        return Err("the thread has no worktree".to_string());
    }
    let log = agents::logs(roster);
    let sha = match log.commit_at(agent, id, seq)? {
        Some(sha) => sha,
        None => head_sha(&folder)?,
    };
    checkpoint::restore(&folder, &review_id, &sha)?;
    log.truncate_after(agent, id, seq)?;
    Ok(json!({ "seq": seq, "commit": sha }))
}

fn comment(
    roster: &Mutex<Roster>,
    agent: &str,
    id: &str,
    parent: u64,
    text: &str,
) -> Result<Value, String> {
    let log = agents::logs(roster);
    if parent > 0 {
        let view = log.tail(agent, id, usize::MAX)?;
        if !view.records.iter().any(|row| row.seq == parent) {
            return Err("unknown seq".to_string());
        }
    }
    let row = log.append(
        agent,
        id,
        LogDraft {
            actor: "user".to_string(),
            kind: LogKind::Comment,
            text: text.to_string(),
            tool_id: String::new(),
            paths: Vec::new(),
            commit: String::new(),
            parent,
            changes: Vec::new(),
        },
    )?;
    serde_json::to_value(row).map_err(|error| error.to_string())
}

fn mount(roster: &Mutex<Roster>, agent: &str, id: &str) -> Result<Value, String> {
    let (folder, review_id) = agents::thread_checkout(roster, agent, id)?;
    if review_id.is_empty() {
        return Err("the thread has no worktree".to_string());
    }
    let repo =
        review::repo_of_worktree(&folder).ok_or_else(|| "worktree is missing".to_string())?;
    let path = if folder.join(".git").exists() {
        return Err("the worktree is already mounted".to_string());
    } else {
        review::mount(&repo, &review_id)?
    };
    let log = agents::logs(roster);
    log.restore_archive(agent, id)?;
    Ok(json!({
        "folder": path.display().to_string(),
        "review_id": review_id,
    }))
}

fn head_sha(folder: &PathBuf) -> Result<String, String> {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(folder)
        .args(["rev-parse", "HEAD"])
        .output()
        .map_err(|_| "git failed".to_string())?;
    if !output.status.success() {
        return Err("git could not read HEAD".to_string());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

pub(crate) fn record_capture(
    log: &crate::thread_log::ThreadLog,
    agent: &str,
    id: &str,
    captured: &Capture,
) -> Result<(), String> {
    log.append(
        agent,
        id,
        LogDraft {
            actor: agent.to_string(),
            kind: LogKind::Files,
            text: String::new(),
            tool_id: String::new(),
            paths: captured.paths.clone(),
            commit: captured.commit.clone(),
            parent: 0,
            changes: Vec::new(),
        },
    )?;
    log.append(
        agent,
        id,
        LogDraft {
            actor: agent.to_string(),
            kind: LogKind::Checkpoint,
            text: String::new(),
            tool_id: String::new(),
            paths: Vec::new(),
            commit: captured.commit.clone(),
            parent: 0,
            changes: Vec::new(),
        },
    )?;
    Ok(())
}

pub(crate) fn agent_of(source: &TurnSource) -> Result<(String, String), String> {
    match source {
        TurnSource::Agent { agent, thread_id } => Ok((agent.clone(), thread_id.clone())),
        TurnSource::Bot { .. } | TurnSource::Chief { .. } => {
            Err("the thread log is for an agent".to_string())
        }
    }
}
