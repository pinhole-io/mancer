//! Client frame router (`ConnId`-unicast replies) and headless queued job launcher.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use mancer_lua::Runtime;
use mancer_protocol::{
    AskMode, BotId, CODE_INTERNAL, CODE_PARAMS, CODE_TURN, ClientFrame, PromptRule, RuleApply,
    ServerNotice, SessionId, TurnSource, cap, decode_client_frame, valid_host_folder,
};

use crate::agents;
use crate::bots::BotHost;
use crate::fs::{self, FsOp};
use crate::git::{self, GitOp};
use crate::jobs::{JobDraft, JobHost, JobOp};
use crate::review::{self, ReviewOp};
use crate::services::{self, ServiceHost, ServiceOp};
use crate::terminal::TerminalHost;

use super::desk::{DeskCall, config_get, config_set, desk, wait_boot_async};
use super::hub::{ConnId, Hub, MAX_CONCURRENT_TURNS, lock};
use super::lua_config_event;
use super::socket::SharedParts;
use super::turn::{TurnExec, TurnJob, note_answer, open_job_thread_async, spawn_turn_task};

mod bot;
mod desk_frames;
mod frames;
mod git_review;
mod host_frames;
mod prompt;
mod settings_frames;
mod types;
mod workspace_frames;

use bot::bot_call;
pub(super) use frames::dispatch;
use git_review::{
    agent_name, fs_call, git_call, git_generate_call, job_call, review_call, reviews_off,
    service_call, terminal_call, thread_call, toss_review,
};
use prompt::{dispatch_cancel, dispatch_prompt};
use types::{BotOp, TerminalCall, ThreadCall};

pub(super) fn start_queued_job(parts: &SharedParts) {
    if parts.hub.active_turn_count() >= MAX_CONCURRENT_TURNS {
        return;
    }
    let Some(ask) = parts.jobs.take_ask() else {
        return;
    };
    let shared = parts.clone();
    tokio::spawn(async move {
        launch_queued_job_async(shared, ask).await;
    });
}

async fn launch_queued_job_async(parts: SharedParts, ask: crate::jobs::JobAsk) {
    let base_project = ask
        .project
        .as_deref()
        .filter(|p| valid_host_folder(p))
        .map(PathBuf::from)
        .unwrap_or_else(|| parts.hub.project.clone());

    let folder = if ask.worktree {
        let root = base_project.clone();
        let prompt = ask.prompt.clone();
        let opened = tokio::task::spawn_blocking(move || {
            crate::worktree::create_prompt(&root, &prompt, "", false, &[])
        })
        .await;
        match opened {
            Ok(Ok(row)) => {
                parts
                    .hub
                    .send_event(ServerNotice::Review { id: row.id.clone() });
                parts.hub.push_bus(
                    "review.opened",
                    mancer_lua::EventPayload {
                        review_id: row.id,
                        ..mancer_lua::EventPayload::default()
                    },
                );
                PathBuf::from(row.path)
            }
            Ok(Err(message)) => {
                report_job_start_failure(&parts.hub, &parts.jobs, ask.run, &ask.name, &message);
                return;
            }
            Err(_) => {
                report_job_start_failure(
                    &parts.hub,
                    &parts.jobs,
                    ask.run,
                    &ask.name,
                    "the review worktree call stopped",
                );
                return;
            }
        }
    } else {
        base_project
    };

    let target_raw = ask.agent.trim();
    if target_raw == "chief" {
        let thread_id = format!("job-{}", ask.run);
        let _ = parts.chief.open_thread(Some(&thread_id), folder.to_str());
        link_job_tree(&folder, "chief", &thread_id);
        let source = TurnSource::Chief {
            thread_id: thread_id.clone(),
        };
        let Ok(cancel) = parts.hub.try_begin_turn(source.clone(), None) else {
            parts.jobs.restore_ask(ask);
            return;
        };
        let _ = parts.jobs.bind_thread(ask.run, &thread_id);
        let _ = parts
            .jobs
            .set_target(ask.run, "chief", &folder.display().to_string());
        parts.hub.send_event(ServerNotice::Job {
            id: ask.name.clone(),
        });
        spawn_turn_task(
            Arc::clone(&parts.hub),
            TurnJob {
                id: 0,
                conn_id: None,
                source,
                text: ask.prompt,
                lua: Arc::clone(&parts.lua),
                memory: Arc::clone(&parts.memory),
                porque: parts.porque.clone(),
                turn_runtime: parts.turn_runtime.clone(),
                job_run: Some(ask.run),
                job_name: Some(ask.name),
                jobs: Arc::clone(&parts.jobs),
                live: false,
                reply_tx: None,
                cancel,
                exec: TurnExec::Chief {
                    chief: Arc::clone(&parts.chief),
                    thread_id,
                    folder: Some(folder),
                    unattended: true,
                    resume_user: None,
                },
            },
        );
        return;
    }

    if let Some(raw_bot_id) = target_raw.strip_prefix("bot:") {
        let Ok(bot_id) = BotId::new(raw_bot_id) else {
            report_job_start_failure(
                &parts.hub,
                &parts.jobs,
                ask.run,
                &ask.name,
                "invalid bot target",
            );
            return;
        };
        let thread_id = "main".to_string();
        let source = TurnSource::Bot {
            bot_id: bot_id.clone(),
            thread_id: thread_id.clone(),
        };
        let Ok(cancel) = parts.hub.try_begin_turn(source.clone(), None) else {
            parts.jobs.restore_ask(ask);
            return;
        };
        let _ = parts.jobs.bind_thread(ask.run, &thread_id);
        link_job_tree(&folder, bot_id.as_str(), &thread_id);
        let _ = parts.jobs.set_target(
            ask.run,
            &format!("bot:{bot_id}"),
            &folder.display().to_string(),
        );
        parts.hub.send_event(ServerNotice::Job {
            id: ask.name.clone(),
        });
        spawn_turn_task(
            Arc::clone(&parts.hub),
            TurnJob {
                id: 0,
                conn_id: None,
                source,
                text: ask.prompt,
                lua: Arc::clone(&parts.lua),
                memory: Arc::clone(&parts.memory),
                porque: parts.porque.clone(),
                turn_runtime: parts.turn_runtime.clone(),
                job_run: Some(ask.run),
                job_name: Some(ask.name),
                jobs: Arc::clone(&parts.jobs),
                live: false,
                reply_tx: None,
                cancel,
                exec: TurnExec::Bot {
                    bots: Arc::clone(&parts.bots),
                    bot_id,
                    thread_id,
                    folder: (ask.worktree || ask.project.is_some()).then_some(folder),
                    unattended: true,
                    resume_user: None,
                },
            },
        );
        return;
    }

    wait_boot_async(&parts.roster).await;
    let requested_agent = (!target_raw.is_empty() && target_raw != "mine").then_some(target_raw);
    let (agent_name, brain) =
        match agents::start_fresh(&parts.roster, requested_agent, &folder).await {
            Ok(pair) => pair,
            Err(message) => {
                report_job_start_failure(&parts.hub, &parts.jobs, ask.run, &ask.name, &message);
                return;
            }
        };
    let thread_id = match open_job_thread_async(&brain, &folder).await {
        Ok(id) => id,
        Err(message) => {
            agents::release_brain(brain).await;
            report_job_start_failure(&parts.hub, &parts.jobs, ask.run, &ask.name, &message);
            return;
        }
    };
    brain.set_thread_id(&thread_id);
    if let Err(message) = agents::store_thread(
        &parts.roster,
        agents::ThreadWrite {
            name: &agent_name,
            id: &thread_id,
            brain: Arc::clone(&brain),
            preview: "",
            updated_at: "",
            folder: &folder,
            lines: &[],
        },
    ) {
        report_job_start_failure(&parts.hub, &parts.jobs, ask.run, &ask.name, &message);
        return;
    }
    link_job_tree(&folder, &agent_name, &thread_id);

    let source = TurnSource::Agent {
        agent: agent_name.clone(),
        thread_id: thread_id.clone(),
    };
    let Ok(cancel) = parts.hub.try_begin_turn(source.clone(), None) else {
        parts.jobs.restore_ask(ask);
        return;
    };
    let _ = parts.jobs.bind_thread(ask.run, &thread_id);
    let _ = parts
        .jobs
        .set_target(ask.run, &agent_name, &folder.display().to_string());
    parts.hub.send_event(ServerNotice::Job {
        id: ask.name.clone(),
    });

    spawn_turn_task(
        Arc::clone(&parts.hub),
        TurnJob {
            id: 0,
            conn_id: None,
            source,
            text: ask.prompt,
            lua: Arc::clone(&parts.lua),
            memory: Arc::clone(&parts.memory),
            porque: parts.porque.clone(),
            turn_runtime: parts.turn_runtime.clone(),
            job_run: Some(ask.run),
            job_name: Some(ask.name),
            jobs: Arc::clone(&parts.jobs),
            live: false,
            reply_tx: None,
            cancel,
            exec: TurnExec::Agent {
                roster: Arc::clone(&parts.roster),
                brain,
                agent_name,
                thread_id,
                folder,
            },
        },
    );
}

fn link_job_tree(folder: &std::path::Path, agent: &str, thread_id: &str) {
    if let Some(id) = crate::worktree::id_for_path(folder) {
        crate::worktree::remember_thread(&id, agent, thread_id);
    }
}

fn worker_busy(hub: &Hub, key: &str) -> bool {
    let Some((agent, thread_id)) = key.split_once('/') else {
        return false;
    };
    hub.is_source_busy(&TurnSource::Agent {
        agent: agent.to_string(),
        thread_id: thread_id.to_string(),
    })
}

fn report_job_start_failure(hub: &Hub, jobs: &JobHost, run: u64, name: &str, message: &str) {
    let source = TurnSource::Chief {
        thread_id: format!("job-{run}"),
    };
    note_answer(jobs, hub, &source, run, message);
    hub.send_event(ServerNotice::Job {
        id: name.to_string(),
    });
    hub.send_event(ServerNotice::Error {
        source: None,
        message: cap(message),
    });
}

fn mode_value(mode: AskMode) -> serde_json::Value {
    serde_json::json!({ "mode": mode.as_str() })
}

fn harn_mode(mode: RuleApply) -> harn::RuleMode {
    match mode {
        RuleApply::Always => harn::RuleMode::Always,
        RuleApply::Choice => harn::RuleMode::Choice,
        RuleApply::Paths => harn::RuleMode::Paths,
    }
}

fn rule_code(error: harn::RuleWriteError) -> i64 {
    match error {
        harn::RuleWriteError::Io => CODE_INTERNAL,
        _ => CODE_PARAMS,
    }
}

fn rules_value(rules: Vec<harn::PromptRule>) -> serde_json::Value {
    let rules: Vec<PromptRule> = rules
        .into_iter()
        .map(|rule| PromptRule {
            id: rule.id,
            mode: match rule.mode {
                harn::RuleMode::Always => RuleApply::Always,
                harn::RuleMode::Choice => RuleApply::Choice,
                harn::RuleMode::Paths => RuleApply::Paths,
            },
            description: rule.description,
            paths: rule.paths,
            body: rule.body,
            editable: rule.editable,
        })
        .collect();
    serde_json::json!({ "rules": rules })
}
