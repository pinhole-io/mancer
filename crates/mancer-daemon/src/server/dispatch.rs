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

pub(super) fn dispatch(conn_id: ConnId, bytes: &[u8], parts: &SharedParts) {
    let hub = &parts.hub;
    match decode_client_frame(bytes) {
        ClientFrame::Start { id } => {
            hub.start_session(conn_id, id);
            if let Ok(issues) = parts.lua.config_issues()
                && !issues.is_empty()
            {
                hub.send_notice_to_conn(conn_id, lua_config_event(issues));
            }
        }
        ClientFrame::Prompt {
            id,
            session_id,
            target,
            text,
            resume_user,
        } => dispatch_prompt(conn_id, id, &session_id, target, text, resume_user, parts),
        ClientFrame::Cancel {
            id,
            session_id,
            target,
        } => dispatch_cancel(conn_id, id, &session_id, target, parts),
        ClientFrame::Decide {
            id,
            session_id,
            request_id,
            decision,
        } => hub.answer(conn_id, id, &session_id, &request_id, decision),
        ClientFrame::Answer {
            id,
            session_id,
            request_id,
            answer,
        } => hub.answer_question(conn_id, id, &session_id, &request_id, answer),
        ClientFrame::ApprovalList { id, session_id } => {
            if let Err((code, message)) = hub.check_session(conn_id, &session_id) {
                hub.send_error(conn_id, Some(id), code, message);
                return;
            }
            let list = hub.list_approvals();
            match serde_json::to_value(&list) {
                Ok(val) => hub.send_result(conn_id, id, &val),
                Err(err) => hub.send_error(conn_id, Some(id), CODE_INTERNAL, &err.to_string()),
            }
        }
        ClientFrame::QuestionList { id, session_id } => {
            if let Err((code, message)) = hub.check_session(conn_id, &session_id) {
                hub.send_error(conn_id, Some(id), code, message);
                return;
            }
            let list = hub.list_questions();
            match serde_json::to_value(&list) {
                Ok(val) => hub.send_result(conn_id, id, &val),
                Err(err) => hub.send_error(conn_id, Some(id), CODE_INTERNAL, &err.to_string()),
            }
        }
        ClientFrame::Threads { id, session_id } => desk(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.roster,
            &parts.bots,
            &parts.chief,
            DeskCall::Threads,
        ),
        ClientFrame::Open {
            id,
            session_id,
            target,
            folder,
            workspace,
        } => desk(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.roster,
            &parts.bots,
            &parts.chief,
            DeskCall::Open {
                target,
                folder,
                workspace,
            },
        ),
        ClientFrame::Models {
            id,
            session_id,
            target,
        } => desk(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.roster,
            &parts.bots,
            &parts.chief,
            DeskCall::Models { target },
        ),
        ClientFrame::Model {
            id,
            session_id,
            target,
            model,
        } => desk(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.roster,
            &parts.bots,
            &parts.chief,
            DeskCall::Model { target, model },
        ),
        ClientFrame::Thinking {
            id,
            session_id,
            target,
            level,
        } => desk(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.roster,
            &parts.bots,
            &parts.chief,
            DeskCall::Thinking { target, level },
        ),
        ClientFrame::Paths {
            id,
            session_id,
            folder,
            query,
        } => desk(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.roster,
            &parts.bots,
            &parts.chief,
            DeskCall::Paths { folder, query },
        ),
        ClientFrame::Delete {
            id,
            session_id,
            target,
        } => desk(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.roster,
            &parts.bots,
            &parts.chief,
            DeskCall::Delete { target },
        ),
        ClientFrame::Clear {
            id,
            session_id,
            target,
        } => desk(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.roster,
            &parts.bots,
            &parts.chief,
            DeskCall::Clear { target },
        ),
        ClientFrame::ConfigGet {
            id,
            session_id,
            section,
        } => config_get(hub, conn_id, id, &session_id, &parts.roster, &section),
        ClientFrame::ConfigSet {
            id,
            session_id,
            section,
            agents,
        } => config_set(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.roster,
            &section,
            agents,
        ),
        ClientFrame::FeaturesGet { id, session_id } => {
            if let Err((code, message)) = hub.check_session(conn_id, &session_id) {
                hub.send_error(conn_id, Some(id), code, message);
                return;
            }
            let flags = parts.features.get();
            let value = serde_json::to_value(flags).unwrap_or_else(|_| serde_json::json!({}));
            hub.send_result(conn_id, id, &value);
        }
        ClientFrame::FeaturesSet {
            id,
            session_id,
            flags,
        } => {
            if let Err((code, message)) = hub.check_session(conn_id, &session_id) {
                hub.send_error(conn_id, Some(id), code, message);
                return;
            }
            let features = Arc::clone(&parts.features);
            let services = Arc::clone(&parts.services);
            let jobs = Arc::clone(&parts.jobs);
            let bots = Arc::clone(&parts.bots);
            let lua = Arc::clone(&parts.lua);
            let hub = Arc::clone(hub);
            tokio::spawn(async move {
                if let Err(message) = features.store(flags) {
                    hub.send_error(conn_id, Some(id), CODE_INTERNAL, &message);
                    return;
                }
                crate::features::apply(flags, &services, &jobs, &bots, &lua).await;
                let value = serde_json::to_value(flags).unwrap_or_else(|_| serde_json::json!({}));
                hub.send_result(conn_id, id, &value);
            });
        }
        ClientFrame::PermissionsGet { id, session_id } => {
            if let Err((code, message)) = hub.check_session(conn_id, &session_id) {
                hub.send_error(conn_id, Some(id), code, message);
                return;
            }
            hub.send_result(conn_id, id, &mode_value(hub.ask_mode()));
        }
        ClientFrame::PermissionsSet {
            id,
            session_id,
            mode,
        } => {
            if let Err((code, message)) = hub.check_session(conn_id, &session_id) {
                hub.send_error(conn_id, Some(id), code, message);
                return;
            }
            if let Err(message) = parts.ask_modes.store(mode) {
                hub.send_error(conn_id, Some(id), CODE_INTERNAL, &message);
                return;
            }
            hub.set_ask_mode(mode);
            hub.send_result(conn_id, id, &mode_value(mode));
        }
        ClientFrame::RulesList { id, session_id } => {
            if let Err((code, message)) = hub.check_session(conn_id, &session_id) {
                hub.send_error(conn_id, Some(id), code, message);
                return;
            }
            match harn::list_prompt_rules() {
                Ok(rules) => hub.send_result(conn_id, id, &rules_value(rules)),
                Err(error) => hub.send_error(conn_id, Some(id), rule_code(error), error.as_str()),
            }
        }
        ClientFrame::RulesPut {
            id,
            session_id,
            rule_id,
            previous_id,
            mode,
            description,
            paths,
            body,
        } => {
            if let Err((code, message)) = hub.check_session(conn_id, &session_id) {
                hub.send_error(conn_id, Some(id), code, message);
                return;
            }
            let mode = harn_mode(mode);
            if let Err(error) = harn::put_prompt_rule(&rule_id, mode, &description, &paths, &body) {
                hub.send_error(conn_id, Some(id), rule_code(error), error.as_str());
                return;
            }
            if let Some(previous) = previous_id.filter(|previous| previous != &rule_id) {
                match harn::delete_prompt_rule(&previous) {
                    Ok(()) | Err(harn::RuleWriteError::NotFound) => {}
                    Err(error) => {
                        hub.send_error(conn_id, Some(id), rule_code(error), error.as_str());
                        return;
                    }
                }
            }
            match harn::list_prompt_rules() {
                Ok(rules) => hub.send_result(conn_id, id, &rules_value(rules)),
                Err(error) => hub.send_error(conn_id, Some(id), rule_code(error), error.as_str()),
            }
        }
        ClientFrame::RulesDelete {
            id,
            session_id,
            rule_id,
        } => {
            if let Err((code, message)) = hub.check_session(conn_id, &session_id) {
                hub.send_error(conn_id, Some(id), code, message);
                return;
            }
            if let Err(error) = harn::delete_prompt_rule(&rule_id) {
                hub.send_error(conn_id, Some(id), rule_code(error), error.as_str());
                return;
            }
            match harn::list_prompt_rules() {
                Ok(rules) => hub.send_result(conn_id, id, &rules_value(rules)),
                Err(error) => hub.send_error(conn_id, Some(id), rule_code(error), error.as_str()),
            }
        }
        ClientFrame::ServiceList { id, session_id } => service_call(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.services,
            &parts.lua,
            ServiceOp::List,
        ),
        ClientFrame::ServiceLogs {
            id,
            session_id,
            service_id,
        } => service_call(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.services,
            &parts.lua,
            ServiceOp::Logs(service_id),
        ),
        ClientFrame::ServiceStart {
            id,
            session_id,
            name,
            project,
            run,
        } => service_call(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.services,
            &parts.lua,
            ServiceOp::Start {
                session_id: session_id.as_str().to_string(),
                name,
                project,
                run,
            },
        ),
        ClientFrame::ServiceStop {
            id,
            session_id,
            service_id,
        } => service_call(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.services,
            &parts.lua,
            ServiceOp::Stop(service_id),
        ),
        ClientFrame::ServiceRestart {
            id,
            session_id,
            service_id,
        } => service_call(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.services,
            &parts.lua,
            ServiceOp::Restart(service_id),
        ),
        ClientFrame::ServicePersist {
            id,
            session_id,
            service_id,
        } => service_call(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.services,
            &parts.lua,
            ServiceOp::Persist(service_id),
        ),
        ClientFrame::JobList { id, session_id } => job_call(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.jobs,
            &parts.lua,
            JobOp::List,
        ),
        ClientFrame::JobRun {
            id,
            session_id,
            job_id,
        } => job_call(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.jobs,
            &parts.lua,
            JobOp::Run(job_id),
        ),
        ClientFrame::JobPause {
            id,
            session_id,
            job_id,
        } => job_call(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.jobs,
            &parts.lua,
            JobOp::Pause(job_id),
        ),
        ClientFrame::JobResume {
            id,
            session_id,
            job_id,
        } => job_call(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.jobs,
            &parts.lua,
            JobOp::Resume(job_id),
        ),
        ClientFrame::JobSave {
            id,
            session_id,
            draft,
        } => job_call(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.jobs,
            &parts.lua,
            JobOp::Save(JobDraft {
                name: draft.name,
                when: draft.when,
                catch_up: draft.catch_up,
                overlap: draft.overlap,
                rate: draft.rate,
                prompt: draft.prompt,
                project: draft.project,
                agent: draft.agent,
                worktree: draft.worktree,
                previous: draft.previous,
            }),
        ),
        ClientFrame::JobRemove {
            id,
            session_id,
            job_id,
        } => job_call(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.jobs,
            &parts.lua,
            JobOp::Remove(job_id),
        ),
        ClientFrame::BotList { id, session_id } => {
            bot_call(hub, conn_id, id, &session_id, &parts.bots, BotOp::List);
        }
        ClientFrame::BotSave {
            id,
            session_id,
            bot,
        } => bot_call(hub, conn_id, id, &session_id, &parts.bots, BotOp::Save(bot)),
        ClientFrame::BotDelete {
            id,
            session_id,
            bot_id,
        } => bot_call(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.bots,
            BotOp::Delete(bot_id),
        ),
        ClientFrame::BotWake {
            id,
            session_id,
            bot_id,
            prompt,
        } => bot_call(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.bots,
            BotOp::Wake { bot_id, prompt },
        ),
        ClientFrame::BotPause {
            id,
            session_id,
            bot_id,
        } => bot_call(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.bots,
            BotOp::Pause(bot_id),
        ),
        ClientFrame::BotLiveView {
            id,
            session_id,
            bot_id,
            interactive,
        } => bot_call(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.bots,
            BotOp::LiveView {
                bot_id,
                interactive,
            },
        ),
        ClientFrame::BotReleaseTakeover {
            id,
            session_id,
            bot_id,
        } => bot_call(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.bots,
            BotOp::ReleaseTakeover(bot_id),
        ),
        ClientFrame::ReviewList {
            id,
            session_id,
            folder,
        } => review_call(hub, conn_id, id, &session_id, folder, ReviewOp::List),
        ClientFrame::ReviewDiff {
            id,
            session_id,
            folder,
            review_id,
        } => {
            if reviews_off(parts) {
                hub.send_error(conn_id, Some(id), CODE_INTERNAL, "reviews are off");
            } else {
                review_call(
                    hub,
                    conn_id,
                    id,
                    &session_id,
                    folder,
                    ReviewOp::Diff(review_id),
                );
            }
        }
        ClientFrame::ReviewAccept {
            id,
            session_id,
            folder,
            review_id,
        } => {
            if reviews_off(parts) {
                hub.send_error(conn_id, Some(id), CODE_INTERNAL, "reviews are off");
            } else {
                review_call(
                    hub,
                    conn_id,
                    id,
                    &session_id,
                    folder,
                    ReviewOp::Accept(review_id),
                );
            }
        }
        ClientFrame::ReviewToss {
            id,
            session_id,
            folder,
            review_id,
        } => {
            if reviews_off(parts) {
                hub.send_error(conn_id, Some(id), CODE_INTERNAL, "reviews are off");
            } else {
                toss_review(
                    hub,
                    conn_id,
                    id,
                    &session_id,
                    &parts.roster,
                    folder,
                    review_id,
                );
            }
        }
        ClientFrame::ThreadLog {
            id,
            session_id,
            target,
            after,
            limit,
        } => thread_call(
            ThreadCall {
                hub,
                conn_id,
                id,
                session: &session_id,
                roster: &parts.roster,
                busy: false,
            },
            crate::thread_ops::ThreadOp::Log {
                agent: agent_name(&target),
                id: target.thread_id().to_string(),
                after,
                limit: limit as usize,
            },
            target,
        ),
        ClientFrame::ThreadRewind {
            id,
            session_id,
            target,
            seq,
        } => {
            let busy = hub.is_source_busy(&target);
            thread_call(
                ThreadCall {
                    hub,
                    conn_id,
                    id,
                    session: &session_id,
                    roster: &parts.roster,
                    busy,
                },
                crate::thread_ops::ThreadOp::Rewind {
                    agent: agent_name(&target),
                    id: target.thread_id().to_string(),
                    seq,
                },
                target,
            );
        }
        ClientFrame::ThreadComment {
            id,
            session_id,
            target,
            parent,
            text,
        } => thread_call(
            ThreadCall {
                hub,
                conn_id,
                id,
                session: &session_id,
                roster: &parts.roster,
                busy: false,
            },
            crate::thread_ops::ThreadOp::Comment {
                agent: agent_name(&target),
                id: target.thread_id().to_string(),
                parent,
                text,
            },
            target,
        ),
        ClientFrame::ThreadMount {
            id,
            session_id,
            target,
        } => thread_call(
            ThreadCall {
                hub,
                conn_id,
                id,
                session: &session_id,
                roster: &parts.roster,
                busy: false,
            },
            crate::thread_ops::ThreadOp::Mount {
                agent: agent_name(&target),
                id: target.thread_id().to_string(),
            },
            target,
        ),
        ClientFrame::GitRepos {
            id,
            session_id,
            folder,
        } => git_call(hub, conn_id, id, &session_id, folder, GitOp::Repos),
        ClientFrame::GitStatus {
            id,
            session_id,
            folder,
            repo,
        } => git_call(
            hub,
            conn_id,
            id,
            &session_id,
            folder,
            GitOp::Status { repo },
        ),
        ClientFrame::GitStage {
            id,
            session_id,
            folder,
            repo,
            paths,
        } => git_call(
            hub,
            conn_id,
            id,
            &session_id,
            folder,
            GitOp::Stage { repo, paths },
        ),
        ClientFrame::GitUnstage {
            id,
            session_id,
            folder,
            repo,
            paths,
        } => git_call(
            hub,
            conn_id,
            id,
            &session_id,
            folder,
            GitOp::Unstage { repo, paths },
        ),
        ClientFrame::GitDiscard {
            id,
            session_id,
            folder,
            repo,
            paths,
        } => git_call(
            hub,
            conn_id,
            id,
            &session_id,
            folder,
            GitOp::Discard { repo, paths },
        ),
        ClientFrame::GitDiff {
            id,
            session_id,
            folder,
            repo,
            path,
            staged,
            sha,
        } => git_call(
            hub,
            conn_id,
            id,
            &session_id,
            folder,
            GitOp::Diff {
                repo,
                path,
                staged,
                sha,
            },
        ),
        ClientFrame::GitCommit {
            id,
            session_id,
            folder,
            repo,
            message,
            amend,
            stage_all,
        } => git_call(
            hub,
            conn_id,
            id,
            &session_id,
            folder,
            GitOp::Commit {
                repo,
                message,
                amend,
                stage_all,
            },
        ),
        ClientFrame::GitSync {
            id,
            session_id,
            folder,
            repo,
        } => git_call(hub, conn_id, id, &session_id, folder, GitOp::Sync { repo }),
        ClientFrame::GitFetch {
            id,
            session_id,
            folder,
            repo,
        } => git_call(hub, conn_id, id, &session_id, folder, GitOp::Fetch { repo }),
        ClientFrame::GitPull {
            id,
            session_id,
            folder,
            repo,
        } => git_call(hub, conn_id, id, &session_id, folder, GitOp::Pull { repo }),
        ClientFrame::GitPush {
            id,
            session_id,
            folder,
            repo,
        } => git_call(hub, conn_id, id, &session_id, folder, GitOp::Push { repo }),
        ClientFrame::GitBranches {
            id,
            session_id,
            folder,
            repo,
        } => git_call(
            hub,
            conn_id,
            id,
            &session_id,
            folder,
            GitOp::Branches { repo },
        ),
        ClientFrame::GitCheckout {
            id,
            session_id,
            folder,
            repo,
            name,
            create,
        } => git_call(
            hub,
            conn_id,
            id,
            &session_id,
            folder,
            GitOp::Checkout { repo, name, create },
        ),
        ClientFrame::GitGraph {
            id,
            session_id,
            folder,
            repo,
            filter,
        } => git_call(
            hub,
            conn_id,
            id,
            &session_id,
            folder,
            GitOp::Graph { repo, filter },
        ),
        ClientFrame::GitGenerateCommitMessage {
            id,
            session_id,
            folder,
            repo,
        } => git_generate_call(hub, conn_id, id, &session_id, folder, repo),
        ClientFrame::FsList {
            id,
            session_id,
            folder,
            path,
        } => fs_call(hub, conn_id, id, &session_id, folder, FsOp::List(path)),
        ClientFrame::FsRead {
            id,
            session_id,
            folder,
            path,
        } => fs_call(hub, conn_id, id, &session_id, folder, FsOp::Read(path)),
        ClientFrame::FsWrite {
            id,
            session_id,
            folder,
            path,
            text,
            expected_version,
        } => fs_call(
            hub,
            conn_id,
            id,
            &session_id,
            folder,
            FsOp::Write {
                path,
                text,
                expected_version,
            },
        ),
        ClientFrame::TerminalOpen {
            id,
            session_id,
            folder,
            cols,
            rows,
        } => terminal_call(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.terminals,
            TerminalCall::Open { folder, cols, rows },
        ),
        ClientFrame::TerminalWrite {
            id,
            session_id,
            terminal_id,
            data,
        } => terminal_call(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.terminals,
            TerminalCall::Write { terminal_id, data },
        ),
        ClientFrame::TerminalResize {
            id,
            session_id,
            terminal_id,
            cols,
            rows,
        } => terminal_call(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.terminals,
            TerminalCall::Resize {
                terminal_id,
                cols,
                rows,
            },
        ),
        ClientFrame::TerminalClose {
            id,
            session_id,
            terminal_id,
        } => terminal_call(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.terminals,
            TerminalCall::Close { terminal_id },
        ),
        ClientFrame::WorktreeGet { id, session_id } => {
            if let Err((code, message)) = hub.check_session(conn_id, &session_id) {
                hub.send_error(conn_id, Some(id), code, message);
            } else {
                match serde_json::to_value(crate::worktree::settings()) {
                    Ok(value) => hub.send_result(conn_id, id, &value),
                    Err(error) => {
                        hub.send_error(conn_id, Some(id), CODE_INTERNAL, &error.to_string())
                    }
                }
            }
        }
        ClientFrame::WorktreeCleanup { id, session_id } => {
            if let Err((code, message)) = hub.check_session(conn_id, &session_id) {
                hub.send_error(conn_id, Some(id), code, message);
            } else {
                let worker = Arc::clone(hub);
                tokio::task::spawn_blocking(move || {
                    let busy = |key: &str| worker_busy(&worker, key);
                    match crate::worktree::cleanup(busy) {
                        Ok(removed) => worker.send_result(
                            conn_id,
                            id,
                            &serde_json::json!({ "removed": removed }),
                        ),
                        Err(message) => {
                            worker.send_error(conn_id, Some(id), CODE_INTERNAL, &message)
                        }
                    }
                });
            }
        }
        ClientFrame::SetupStatus { id, session_id } => {
            if let Err((code, message)) = hub.check_session(conn_id, &session_id) {
                hub.send_error(conn_id, Some(id), code, message);
                return;
            }
            let value = serde_json::json!({ "key_present": crate::credentials::key_present() });
            hub.send_result(conn_id, id, &value);
        }
        ClientFrame::SetupSaveKey {
            id,
            session_id,
            key,
        } => {
            if let Err((code, message)) = hub.check_session(conn_id, &session_id) {
                hub.send_error(conn_id, Some(id), code, message);
                return;
            }
            match crate::credentials::save(&key) {
                Ok(()) => {
                    let value = serde_json::json!({ "key_present": true });
                    hub.send_result(conn_id, id, &value);
                }
                Err(message) => {
                    hub.send_error(conn_id, Some(id), mancer_protocol::CODE_INVALID, message);
                }
            }
        }
        ClientFrame::Reject { id, code, message } => hub.send_error(conn_id, id, code, &message),
    }
}

fn dispatch_prompt(
    conn_id: ConnId,
    id: u64,
    session_id: &SessionId,
    target: TurnSource,
    text: String,
    resume_user: Option<u32>,
    parts: &SharedParts,
) {
    if let Err((code, message)) = parts.hub.check_session(conn_id, session_id) {
        parts.hub.send_error(conn_id, Some(id), code, message);
        return;
    }
    if resume_user.is_some() && matches!(target, TurnSource::Agent { .. }) {
        parts.hub.send_error(
            conn_id,
            Some(id),
            CODE_PARAMS,
            "resume_user is only supported on chief and bot threads",
        );
        return;
    }
    let shared = parts.clone();
    tokio::spawn(async move {
        let exec = match &target {
            TurnSource::Agent { agent, thread_id } => {
                wait_boot_async(&shared.roster).await;
                let agent_key = agent.clone();
                let thread_key = thread_id.clone();
                let prompt = text.clone();
                let made = tokio::task::spawn_blocking(move || {
                    crate::worktree::materialize(&agent_key, &thread_key, &prompt)
                })
                .await;
                if let Ok(Ok(Some(row))) = made {
                    agents::retarget_folder(
                        &shared.roster,
                        agent,
                        thread_id,
                        std::path::Path::new(&row.path),
                        &row.id,
                    );
                }
                let (name, brain, folder) = {
                    let mut guard = lock(&shared.roster);
                    let res = guard.thread_brain(Some(agent), thread_id);
                    if let Ok((ref n, _, _)) = res {
                        guard.touch(n, thread_id);
                    }
                    match res {
                        Ok(tuple) => tuple,
                        Err(message) => {
                            shared
                                .hub
                                .send_error(conn_id, Some(id), CODE_TURN, &message);
                            return;
                        }
                    }
                };
                TurnExec::Agent {
                    roster: Arc::clone(&shared.roster),
                    brain,
                    agent_name: name,
                    thread_id: thread_id.clone(),
                    folder,
                }
            }
            TurnSource::Bot { bot_id, thread_id } => TurnExec::Bot {
                bots: Arc::clone(&shared.bots),
                bot_id: bot_id.clone(),
                thread_id: thread_id.clone(),
                folder: None,
                unattended: false,
                resume_user,
            },
            TurnSource::Chief { thread_id } => TurnExec::Chief {
                chief: Arc::clone(&shared.chief),
                thread_id: thread_id.clone(),
                folder: None,
                unattended: false,
                resume_user,
            },
        };

        let cancel = match shared.hub.try_begin_turn(target.clone(), None) {
            Ok(token) => token,
            Err(message) => {
                shared.hub.send_error(conn_id, Some(id), CODE_TURN, message);
                return;
            }
        };

        spawn_turn_task(
            Arc::clone(&shared.hub),
            TurnJob {
                id,
                conn_id: Some(conn_id),
                source: target,
                text,
                lua: Arc::clone(&shared.lua),
                memory: Arc::clone(&shared.memory),
                porque: shared.porque.clone(),
                turn_runtime: shared.turn_runtime.clone(),
                job_run: None,
                job_name: None,
                jobs: Arc::clone(&shared.jobs),
                live: true,
                reply_tx: None,
                cancel,
                exec,
            },
        );
    });
}

fn dispatch_cancel(
    conn_id: ConnId,
    id: u64,
    session_id: &SessionId,
    target: TurnSource,
    parts: &SharedParts,
) {
    if let Err((code, message)) = parts.hub.check_session(conn_id, session_id) {
        parts.hub.send_error(conn_id, Some(id), code, message);
        return;
    }
    let hub = Arc::clone(&parts.hub);
    let bots = Arc::clone(&parts.bots);
    hub.note_signal(Some(crate::porque::cancelled_turn_signal(&target)));
    tokio::spawn(async move {
        if let Some((_tok, acp_cancel)) = hub.cancel_turn_source(&target)
            && let Some((handle, tid)) = acp_cancel
        {
            let _ = handle.cancel_turn(Some(&tid)).await;
        }
        if let TurnSource::Bot { bot_id, .. } = &target {
            let _ = bots.cancel_turn(bot_id).await;
        }
        hub.send_result(conn_id, id, &serde_json::json!({}));
    });
}

enum BotOp {
    List,
    Save(mancer_protocol::BotConfig),
    Delete(BotId),
    Wake {
        bot_id: BotId,
        prompt: Option<String>,
    },
    Pause(BotId),
    LiveView {
        bot_id: BotId,
        interactive: bool,
    },
    ReleaseTakeover(BotId),
}

fn bot_call(
    hub: &Arc<Hub>,
    conn_id: ConnId,
    id: u64,
    session: &SessionId,
    bots: &Arc<BotHost>,
    op: BotOp,
) {
    if let Err((code, message)) = hub.check_session(conn_id, session) {
        hub.send_error(conn_id, Some(id), code, message);
        return;
    }
    let worker = Arc::clone(hub);
    let bots = Arc::clone(bots);
    tokio::spawn(async move {
        let result: Result<serde_json::Value, String> = match op {
            BotOp::List => bots
                .list_bots()
                .await
                .and_then(|v| serde_json::to_value(v).map_err(|e| e.to_string())),
            BotOp::Save(cfg) => bots
                .save_bot(cfg)
                .await
                .and_then(|v| serde_json::to_value(v).map_err(|e| e.to_string())),
            BotOp::Delete(bot_id) => bots
                .delete_bot(&bot_id)
                .await
                .map(|()| serde_json::json!({})),
            BotOp::Wake { bot_id, prompt } => bots
                .wake_bot(&bot_id, prompt)
                .await
                .and_then(|v| serde_json::to_value(v).map_err(|e| e.to_string())),
            BotOp::Pause(bot_id) => bots
                .pause_bot(&bot_id)
                .await
                .and_then(|v| serde_json::to_value(v).map_err(|e| e.to_string())),
            BotOp::LiveView {
                bot_id,
                interactive,
            } => bots
                .open_live_view(&bot_id, interactive)
                .await
                .and_then(|v| serde_json::to_value(v).map_err(|e| e.to_string())),
            BotOp::ReleaseTakeover(bot_id) => bots
                .release_takeover(&bot_id)
                .await
                .map(|()| serde_json::json!({})),
        };
        match result {
            Ok(val) => worker.send_result(conn_id, id, &val),
            Err(message) => worker.send_error(conn_id, Some(id), CODE_INTERNAL, &message),
        }
    });
}

enum TerminalCall {
    Open {
        folder: String,
        cols: u16,
        rows: u16,
    },
    Write {
        terminal_id: String,
        data: Vec<u8>,
    },
    Resize {
        terminal_id: String,
        cols: u16,
        rows: u16,
    },
    Close {
        terminal_id: String,
    },
}

fn git_call(
    hub: &Arc<Hub>,
    conn_id: ConnId,
    id: u64,
    session: &SessionId,
    folder: String,
    op: GitOp,
) {
    if let Err((code, message)) = hub.check_session(conn_id, session) {
        hub.send_error(conn_id, Some(id), code, message);
        return;
    }
    let root = PathBuf::from(folder);
    let worker = Arc::clone(hub);
    tokio::task::spawn_blocking(move || match git::run(&root, op) {
        Ok(value) => worker.send_result(conn_id, id, &value),
        Err(message) => worker.send_error(conn_id, Some(id), CODE_INTERNAL, &message),
    });
}

fn git_generate_call(
    hub: &Arc<Hub>,
    conn_id: ConnId,
    id: u64,
    session: &SessionId,
    folder: String,
    repo: String,
) {
    if let Err((code, message)) = hub.check_session(conn_id, session) {
        hub.send_error(conn_id, Some(id), code, message);
        return;
    }
    let worker = Arc::clone(hub);
    tokio::spawn(async move {
        let root = PathBuf::from(folder);
        let repo_key = repo.clone();
        let diff = tokio::task::spawn_blocking(move || git::message_diff(&root, &repo_key)).await;
        let message = match diff {
            Ok(Ok(text)) => git::ask_commit_message(&text).await,
            Ok(Err(message)) => Err(message),
            Err(_) => Err("the commit message call stopped".to_string()),
        };
        match message {
            Ok(text) => {
                let value = serde_json::json!({ "repo": repo, "message": text });
                worker.send_result(conn_id, id, &value);
            }
            Err(message) => worker.send_error(conn_id, Some(id), CODE_INTERNAL, &message),
        }
    });
}

fn fs_call(
    hub: &Arc<Hub>,
    conn_id: ConnId,
    id: u64,
    session: &SessionId,
    folder: String,
    op: FsOp,
) {
    if let Err((code, message)) = hub.check_session(conn_id, session) {
        hub.send_error(conn_id, Some(id), code, message);
        return;
    }
    let root = PathBuf::from(folder);
    let worker = Arc::clone(hub);
    tokio::task::spawn_blocking(move || match fs::run(&root, op) {
        Ok(value) => worker.send_result(conn_id, id, &value),
        Err(message) => worker.send_error(conn_id, Some(id), CODE_INTERNAL, &message),
    });
}

fn terminal_call(
    hub: &Arc<Hub>,
    conn_id: ConnId,
    id: u64,
    session: &SessionId,
    terminals: &Arc<TerminalHost>,
    call: TerminalCall,
) {
    if let Err((code, message)) = hub.check_session(conn_id, session) {
        hub.send_error(conn_id, Some(id), code, message);
        return;
    }
    let result = match call {
        TerminalCall::Open { folder, cols, rows } => {
            terminals.open(session, &PathBuf::from(folder), cols, rows)
        }
        TerminalCall::Write { terminal_id, data } => terminals.write(session, &terminal_id, &data),
        TerminalCall::Resize {
            terminal_id,
            cols,
            rows,
        } => terminals.resize(session, &terminal_id, cols, rows),
        TerminalCall::Close { terminal_id } => terminals.close(session, &terminal_id),
    };
    match result {
        Ok(value) => hub.send_result(conn_id, id, &value),
        Err(message) => hub.send_error(conn_id, Some(id), CODE_INTERNAL, &message),
    }
}

fn job_call(
    hub: &Arc<Hub>,
    conn_id: ConnId,
    id: u64,
    session: &SessionId,
    jobs: &Arc<JobHost>,
    lua: &Arc<Runtime>,
    op: JobOp,
) {
    if let Err((code, message)) = hub.check_session(conn_id, session) {
        hub.send_error(conn_id, Some(id), code, message);
        return;
    }
    let worker = Arc::clone(hub);
    let jobs = Arc::clone(jobs);
    let lua = Arc::clone(lua);
    tokio::task::spawn_blocking(move || match jobs.run(&lua, op) {
        Ok(value) => worker.send_result(conn_id, id, &value),
        Err(message) => worker.send_error(conn_id, Some(id), CODE_INTERNAL, &message),
    });
}

fn agent_name(target: &TurnSource) -> String {
    match target {
        TurnSource::Agent { agent, .. } => agent.clone(),
        TurnSource::Bot { bot_id, .. } => bot_id.as_str().to_string(),
        TurnSource::Chief { .. } => "chief".to_string(),
    }
}

struct ThreadCall<'a> {
    hub: &'a Arc<Hub>,
    conn_id: ConnId,
    id: u64,
    session: &'a SessionId,
    roster: &'a Arc<Mutex<crate::agents::Roster>>,
    busy: bool,
}

fn thread_call(call: ThreadCall<'_>, op: crate::thread_ops::ThreadOp, target: TurnSource) {
    let ThreadCall {
        hub,
        conn_id,
        id,
        session,
        roster,
        busy,
    } = call;
    if let Err((code, message)) = hub.check_session(conn_id, session) {
        hub.send_error(conn_id, Some(id), code, message);
        return;
    }
    if let Err(message) = crate::thread_ops::agent_of(&target) {
        hub.send_error(conn_id, Some(id), CODE_INTERNAL, &message);
        return;
    }
    let worker = Arc::clone(hub);
    let roster = Arc::clone(roster);
    tokio::task::spawn_blocking(move || match crate::thread_ops::run(&roster, busy, op) {
        Ok(value) => worker.send_result(conn_id, id, &value),
        Err(message) => worker.send_error(conn_id, Some(id), CODE_INTERNAL, &message),
    });
}

fn toss_review(
    hub: &Arc<Hub>,
    conn_id: ConnId,
    id: u64,
    session: &SessionId,
    roster: &Arc<Mutex<crate::agents::Roster>>,
    folder: String,
    review_id: String,
) {
    if let Err((code, message)) = hub.check_session(conn_id, session) {
        hub.send_error(conn_id, Some(id), code, message);
        return;
    }
    let worker = Arc::clone(hub);
    let roster = Arc::clone(roster);
    let root = PathBuf::from(folder);
    let tossed = review_id.clone();
    tokio::task::spawn_blocking(
        move || match review::run(&root, ReviewOp::Toss(review_id)) {
            Ok(value) => {
                crate::thread_ops::archive_for_review(&roster, &tossed);
                worker.push_bus(
                    "review.tossed",
                    mancer_lua::EventPayload {
                        review_id: tossed,
                        ..mancer_lua::EventPayload::default()
                    },
                );
                worker.send_result(conn_id, id, &value)
            }
            Err(message) => worker.send_error(conn_id, Some(id), CODE_INTERNAL, &message),
        },
    );
}

fn reviews_off(parts: &SharedParts) -> bool {
    !parts.services.reviews_enabled()
}

fn review_call(
    hub: &Arc<Hub>,
    conn_id: ConnId,
    id: u64,
    session: &SessionId,
    folder: String,
    op: ReviewOp,
) {
    if let Err((code, message)) = hub.check_session(conn_id, session) {
        hub.send_error(conn_id, Some(id), code, message);
        return;
    }
    let event = match &op {
        ReviewOp::Accept(review_id) => Some(("review.accepted", review_id.clone())),
        ReviewOp::Toss(review_id) => Some(("review.tossed", review_id.clone())),
        ReviewOp::List | ReviewOp::Diff(_) | ReviewOp::Open => None,
    };
    let worker = Arc::clone(hub);
    let root = PathBuf::from(folder);
    tokio::task::spawn_blocking(move || match review::run(&root, op) {
        Ok(value) => {
            if let Some((name, review_id)) = event {
                worker.push_bus(
                    name,
                    mancer_lua::EventPayload {
                        review_id,
                        ..mancer_lua::EventPayload::default()
                    },
                );
            }
            worker.send_result(conn_id, id, &value)
        }
        Err(message) => worker.send_error(conn_id, Some(id), CODE_INTERNAL, &message),
    });
}

fn service_call(
    hub: &Arc<Hub>,
    conn_id: ConnId,
    id: u64,
    session: &SessionId,
    services: &Arc<ServiceHost>,
    lua: &Arc<Runtime>,
    op: ServiceOp,
) {
    if let Err((code, message)) = hub.check_session(conn_id, session) {
        hub.send_error(conn_id, Some(id), code, message);
        return;
    }
    let worker = Arc::clone(hub);
    let services = Arc::clone(services);
    let lua = Arc::clone(lua);
    tokio::task::spawn_blocking(move || match services::run(&services, &lua, op) {
        Ok(value) => worker.send_result(conn_id, id, &value),
        Err(message) => worker.send_error(conn_id, Some(id), CODE_INTERNAL, &message),
    });
}
