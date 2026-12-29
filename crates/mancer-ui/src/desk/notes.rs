//! Notes and streaming notices that arrive from the daemon.

use base64::Engine;
use gpui::{Context, SharedString};
use mancer_protocol::{
    BotId, BotPresence, BotSummary, ContextUsage, Decision, FileChange, LineRole, LiveViewOpened,
    LogKind, LogRecord, MemoryMarker, OpenTarget, OpenedThread, PermissionRequest, QuestionRequest,
    RequestId, ServerNotice, ServiceStatus, SlashCommand, ThreadRow, TranscriptLine, TurnSource,
    valid_host_folder,
};

use crate::session::{Link, Loaded, Note};

use super::actions::capped_lines;
use super::settings::{Pane, Section};
use super::transcript::{
    ToolCard, ToolFace, append_reply, append_thinking, ask_user_body_is_result, has_conversation,
    is_ask_user_title, plain_tool, tool_group_start,
};
use super::*;

fn store_opened_plan(desk: &mut Desk, target: &TurnSource, opened: &OpenedThread) {
    if opened.plan.is_empty() && opened.plan_body.is_empty() {
        return;
    }
    desk.plans.insert(
        target.clone(),
        ThreadPlan {
            title: opened.plan_title.clone(),
            body: opened.plan_body.clone(),
            steps: opened.plan.clone(),
        },
    );
}

fn store_opened_usage(desk: &mut Desk, target: &TurnSource, opened: &OpenedThread) {
    let Some(usage) = opened.usage else {
        return;
    };
    if usage.size == 0 {
        return;
    }
    desk.usages.insert(target.clone(), usage);
}

impl Desk {
    pub(super) fn apply(&mut self, notes: Vec<Note>, cx: &mut Context<Self>) {
        for note in notes {
            match note {
                Note::Status(message) => {
                    if message != "Connected." {
                        self.push_note(message);
                    }
                }
                Note::Notice(notice) => self.notice(notice, cx),
                Note::Approvals(list) => self.replace_approvals(list),
                Note::Questions(list) => self.replace_questions(list),
                Note::Decided {
                    request_id,
                    decision,
                } => self.resolve_approval(&request_id, decision),
                Note::DecideFailed {
                    request_id,
                    message,
                } => {
                    self.deciding.remove(&request_id);
                    self.push_note(message);
                }
                Note::Answered { request_id } => self.resolve_question(&request_id),
                Note::AnswerFailed {
                    request_id,
                    message,
                } => {
                    self.answering.remove(&request_id);
                    self.push_note(message);
                }
                Note::PromptDone { target } => {
                    if self.runs.contains_key(&target) {
                        self.on_turn_ended(target, cx);
                    } else {
                        self.link.refresh();
                    }
                }
                Note::PromptFailed { target, message } => {
                    self.runs.remove(&target);
                    if self.thread.target.as_ref() == Some(&target) {
                        self.push_note(message);
                    } else if let Some(seen) = self.thread.seen.get_mut(&target) {
                        seen.lines.push(Entry::Note(message.into()));
                    } else {
                        self.push_note(message);
                    }
                    self.notify_turn_failed(&target, cx);
                }
                Note::Cancelled { target } => {
                    self.turn_outcomes
                        .insert(target.clone(), TurnOutcome::Cancelled);
                    if let Some(mut run) = self.runs.remove(&target) {
                        run.tools.settle();
                        if run.parked && run.seeded_from_history {
                            save_finished_run(&mut self.thread, &target, run);
                        }
                    }
                    if self.thread.target.as_ref() == Some(&target) {
                        self.tools.settle();
                        self.push_note("Cancelled.");
                    }
                    self.link.refresh();
                }
                Note::Loaded(loaded) => {
                    self.load(loaded);
                    if self.terminal_open && self.terminal_folder().is_some() {
                        self.terminal
                            .update(cx, |terminal, cx| terminal.open_if_needed(cx));
                    }
                }
                Note::Threads(rows) => {
                    self.thread.threads = keep_titles(&self.thread.threads, rows);
                    self.align_open_title();
                }
                Note::Opened { opened, ticket } => {
                    if ticket != self.open_ticket {
                        continue;
                    }
                    self.opening = false;
                    if self.retargeting {
                        self.adopt(opened);
                    } else {
                        self.show_thread(opened);
                    }
                    self.after_open(ticket);
                }
                Note::OpenFailed { ticket, message } => {
                    if ticket != self.open_ticket {
                        continue;
                    }
                    self.opening = false;
                    self.queued = None;
                    self.fail_call(message);
                }
                Note::Models { target, list } => {
                    if matches!(target, TurnSource::Chief { .. } | TurnSource::Bot { .. }) {
                        self.bot_builder.models = list.models.clone();
                        self.bot_builder.catalog_levels = list.catalog_levels.clone();
                        self.bot_builder.pickers_dirty = true;
                    }
                    if self.thread.target.as_ref() == Some(&target) {
                        let changed = self.model != list.current
                            || self.thinking != list.thinking
                            || self.models != list.models
                            || self.levels != list.levels
                            || self.catalog_levels != list.catalog_levels;
                        self.model = list.current;
                        self.thinking = list.thinking;
                        self.models = list.models;
                        self.levels = list.levels;
                        self.catalog_levels = list.catalog_levels;
                        if changed {
                            self.pickers_dirty = true;
                        }
                    } else if let Some(seen) = self.thread.seen.get_mut(&target) {
                        seen.model = list.current;
                        seen.thinking = list.thinking;
                    }
                }
                Note::Thinking { target, level } => {
                    if self.thread.target.as_ref() == Some(&target) {
                        self.thinking = level;
                        self.pickers_dirty = true;
                    } else if let Some(seen) = self.thread.seen.get_mut(&target) {
                        seen.thinking = level;
                    }
                }
                Note::Paths {
                    folder,
                    query,
                    paths,
                } => {
                    if self.active_folder() == Some(folder.as_str())
                        && self.path_query.as_deref() == Some(query.as_str())
                    {
                        self.paths = paths;
                        self.clamp_suggestion();
                    }
                }
                Note::CallFailed(message) => self.fail_call(message),
                Note::Deleted { target, opened } => self.deleted(target, opened),
                Note::Cleared { previous, opened } => self.cleared(previous, opened),
                Note::Agents(section) => self.show_agents(section, cx),
                Note::Features(flags) => {
                    let changed = self.features != flags;
                    self.features = flags;
                    if changed {
                        cx.emit(DeskEvent::SyncFeatures);
                    }
                    cx.notify();
                }
                Note::FeaturesFailed(message) => {
                    cx.emit(DeskEvent::NotifyError(message.into()));
                }
                Note::AskMode(mode) => {
                    self.ask_mode = mode;
                    cx.notify();
                }
                Note::AskModeFailed(message) => {
                    cx.emit(DeskEvent::NotifyError(message.into()));
                }
                Note::Rules(rules) => {
                    self.rule_pane.rules = rules;
                    self.rule_pane.loaded = true;
                    self.rule_pane.error.clear();
                    cx.notify();
                }
                Note::RulesFailed(message) => {
                    self.rule_pane.loaded = true;
                    self.rule_pane.error = message;
                    cx.notify();
                }
                Note::SetupStatus { key_present } => {
                    self.key_present = key_present;
                    self.setup_checked = true;
                    if self.setup_saving {
                        self.setup_saving = false;
                        self.setup_error.clear();
                        self.advance_setup(cx);
                    } else if key_present && !self.setup_forced {
                        self.setup_open = false;
                    } else if super::setup::should_show(
                        crate::prefs::current().setup_done,
                        key_present,
                    ) {
                        self.setup_open = true;
                    }
                    cx.notify();
                }
                Note::SetupFailed(message) => {
                    self.setup_checked = true;
                    self.setup_saving = false;
                    self.setup_error = message;
                    if !crate::prefs::current().setup_done {
                        self.setup_open = true;
                    }
                    cx.notify();
                }
                Note::Bots(rows) => {
                    if matches!(self.thread.target, Some(TurnSource::Bot { .. })) {
                        self.start_error.clear();
                    }
                    sync_bots_and_takeovers(&mut self.bots, &mut self.takeovers, rows);
                }
                Note::BotSaved(summary) => {
                    upsert_bot(&mut self.bots, &mut self.takeovers, summary.clone());
                    self.bot_builder.selected_id = Some(summary.config.id.clone());
                    self.bot_builder.error.clear();
                    self.bot_builder.saved_note = "Saved.".to_string();
                    self.bot_builder.pickers_dirty = true;
                    cx.emit(DeskEvent::NotifySuccess("Bot saved.".into()));
                }
                Note::BotDeleted(bot_id) => self.on_bot_deleted(bot_id, cx),
                Note::BotFailed(message) => {
                    if self.pane == Pane::Settings && self.section == Section::Bots {
                        self.bot_builder.saved_note.clear();
                        self.bot_builder.error = message.clone();
                        cx.emit(DeskEvent::NotifyError(message.into()));
                    } else {
                        self.push_note(message);
                    }
                }
                Note::LiveViewOpened { bot_id, opened } => {
                    self.on_live_view_opened(bot_id, opened);
                }
                Note::TakeoverReleased(bot_id) => {
                    self.takeovers.remove(&bot_id);
                    self.live_views.remove(&bot_id);
                    self.link.bots();
                }
                Note::Services(rows) => replace_services(&mut self.service, rows),
                Note::Jobs(list) => self.show_jobs(list),
                Note::JobSaved(list) => {
                    self.show_jobs(list);
                    self.schedule.job_form = None;
                    cx.emit(DeskEvent::CloseDialog);
                    cx.emit(DeskEvent::NotifySuccess("Job saved.".into()));
                }
                Note::Worktrees(config) => self.show_worktrees(config),
                Note::WorktreeCleaned(removed) => {
                    self.worktree_notice = format!("{removed} worktrees removed");
                }
                Note::Reviews(rows) => {
                    if self
                        .review
                        .review_id
                        .as_ref()
                        .is_some_and(|id| !rows.iter().any(|row| &row.id == id))
                    {
                        self.review.review_id = None;
                        self.review.review_diff.clear();
                    }
                    if self.review.review_id.is_none() {
                        self.review.review_error.clear();
                    }
                    self.review.reviews = rows;
                }
                Note::ReviewDiff { id, text } => {
                    if self.review.review_id.as_deref() == Some(id.as_str()) {
                        self.review.review_diff = text;
                        self.review.review_error.clear();
                    }
                }
                Note::ReviewFailed { id, message } => {
                    if id.is_empty() || self.review.review_id.as_deref() == Some(id.as_str()) {
                        self.review.review_error = message;
                    }
                }
                Note::ServiceLogs { id, text } => {
                    if self.service.service_id.as_deref() == Some(id.as_str()) {
                        self.service.service_logs = text;
                    }
                }
                Note::FsListed {
                    root,
                    path,
                    entries,
                } => self.on_listed(root, path, entries, cx),
                Note::FsRead(file) => {
                    let folder = self.active_folder().unwrap_or("").to_string();
                    let path = file.path.clone();
                    self.editor.update(cx, |editor, cx| {
                        editor.open_file(&path, &file.text, &file.version, cx);
                        editor.set_folder(&path, &folder);
                    });
                    cx.emit(DeskEvent::OpenFile(path));
                }
                Note::FsWritten(written) => {
                    self.editor.update(cx, |editor, cx| {
                        editor.note_written(&written.path, &written.version, cx);
                    });
                }
                Note::FsFailed { path, message } => {
                    if path.is_empty()
                        || self.tree.expanded.contains(&path)
                        || self.tree.loading.contains(&path)
                    {
                        self.tree.loading.remove(&path);
                        self.tree.fail(message.clone());
                        self.tree.sync_state(cx);
                    }
                    self.editor
                        .update(cx, |editor, cx| editor.note_failed(&path, &message, cx));
                }
                Note::TerminalOpened { terminal_id, cwd } => {
                    self.terminal
                        .update(cx, |terminal, cx| terminal.mark_open(terminal_id, cwd, cx));
                }
                Note::TerminalFailed(message) => {
                    self.terminal
                        .update(cx, |terminal, cx| terminal.mark_failed(message, cx));
                }
                Note::GitRepos { folder, repos } => self.on_git_repos(folder, repos),
                Note::GitStatus(status) => self.on_git_status(status),
                Note::GitDiff(diff) => self.on_git_diff(diff),
                Note::GitBranches(list) => self.on_git_branches(list),
                Note::GitGraph(graph) => self.on_git_graph(graph),
                Note::GitMessage(message) => self.on_git_message(message),
                Note::GitFailed { repo, message } => self.on_git_failed(repo, message),
            }
        }
    }

    pub(super) fn notice(&mut self, notice: ServerNotice, cx: &mut Context<Self>) {
        match notice {
            ServerNotice::LuaConfig { issues } => {
                self.lua_issues = issues;
                cx.notify();
            }
            ServerNotice::TurnStarted { source, text } => {
                self.turn_outcomes.remove(&source);
                self.on_turn_started(source, &text);
            }
            ServerNotice::Assistant { source, text } => {
                self.turn_outcomes.remove(&source);
                self.on_assistant_chunk(source, &text);
            }
            ServerNotice::Thinking { source, text } => {
                self.turn_outcomes.remove(&source);
                self.on_thinking_chunk(source, &text);
            }
            ServerNotice::Tool {
                source,
                id,
                text,
                input,
                output,
                changes,
            } => {
                self.turn_outcomes.remove(&source);
                self.on_tool_chunk(source, id, text, input, output, changes);
            }
            ServerNotice::Memory { source, marker, .. } => self.on_memory_chunk(source, marker),
            ServerNotice::TurnEnded { source } => self.on_turn_ended(source, cx),
            ServerNotice::Error { source, message } => {
                if let Some(source) = source {
                    if self.thread.target.as_ref() == Some(&source) {
                        self.push_note(message);
                    } else if let Some(run) = self.runs.get_mut(&source) {
                        run.lines.push(Entry::Note(message.into()));
                        trim_entry_vec(&mut run.lines, &mut run.tools);
                    } else {
                        self.push_note(message);
                    }
                    self.notify_turn_failed(&source, cx);
                } else {
                    self.push_note(message);
                }
            }
            ServerNotice::PermissionRequested { request } => {
                self.deciding.remove(&request.id);
                let title = request
                    .source
                    .as_turn_source()
                    .as_ref()
                    .and_then(|source| self.thread_title_for(source));
                let notice = crate::notify::build_permission_notice(&request, title, &self.bots);
                self.approvals
                    .insert(ApprovalKey(request.id.clone()), request);
                self.emit_system_notice(notice, cx);
            }
            ServerNotice::ApprovalResolved {
                request_id,
                decision,
            } => self.resolve_approval(&request_id, decision),
            ServerNotice::QuestionRequested { request } => {
                self.answering.remove(&request.id);
                let title = request
                    .source
                    .as_turn_source()
                    .as_ref()
                    .and_then(|source| self.thread_title_for(source));
                let notice = crate::notify::build_question_notice(&request, title, &self.bots);
                self.questions
                    .insert(super::QuestionKey(request.id.clone()), request);
                self.emit_system_notice(notice, cx);
            }
            ServerNotice::QuestionResolved { request_id } => self.resolve_question(&request_id),
            ServerNotice::BotChanged { bot } => {
                upsert_bot(&mut self.bots, &mut self.takeovers, bot);
            }
            ServerNotice::TakeoverRequested {
                bot_id,
                thread_id,
                reason,
                view_url,
                ws_url,
            } => {
                let target = TurnSource::Bot {
                    bot_id: bot_id.clone(),
                    thread_id: if thread_id.is_empty() {
                        super::bots::MAIN_THREAD_ID.to_string()
                    } else {
                        thread_id.clone()
                    },
                };
                record_takeover_requested(
                    &mut self.bots,
                    &mut self.takeovers,
                    bot_id,
                    thread_id,
                    reason,
                    view_url,
                    ws_url,
                );
                let title = self.thread_title_for(&target);
                let notice = crate::notify::build_thread_notice(
                    crate::notify::NoticeKind::Takeover,
                    &target,
                    title,
                    &self.bots,
                );
                self.emit_system_notice(notice, cx);
            }
            ServerNotice::Job { .. } => self.link.jobs(),
            ServerNotice::Review { .. } => {
                if let Some(folder) = self.review_folder() {
                    refresh_reviews(&self.link, folder);
                }
            }
            ServerNotice::Service {
                id,
                name,
                state,
                on_crash,
            } => apply_service(&mut self.service, &self.link, id, name, state, on_crash),
            ServerNotice::TerminalOutput { terminal_id, data } => {
                let same = self.terminal.read(cx).session_id() == Some(terminal_id.as_str());
                if !same {
                    return;
                }
                let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data) else {
                    return;
                };
                self.terminal
                    .update(cx, |terminal, cx| terminal.push_bytes(&bytes, cx));
            }
            ServerNotice::TerminalExit { terminal_id, code } => {
                let same = self.terminal.read(cx).session_id() == Some(terminal_id.as_str());
                if same {
                    self.terminal
                        .update(cx, |terminal, cx| terminal.mark_exit(code, cx));
                }
            }
            ServerNotice::Commands { source, commands } => {
                self.store_commands(&source, commands);
                cx.notify();
            }
            ServerNotice::Usage {
                source,
                used,
                size,
                prompt,
                cached,
            } => {
                if size > 0 {
                    self.usages.insert(
                        source,
                        ContextUsage {
                            used,
                            size,
                            prompt,
                            cached,
                        },
                    );
                    cx.notify();
                }
            }
            ServerNotice::Plan {
                source,
                entries,
                title,
                body,
                replace_body,
                replace_steps,
            } => {
                let clear_all =
                    entries.is_empty() && body.is_empty() && !replace_body && !replace_steps;
                if clear_all {
                    self.plans.remove(&source);
                } else {
                    let mut saved = self.plans.remove(&source).unwrap_or_default();
                    if replace_steps || !entries.is_empty() {
                        saved.steps = entries;
                    }
                    if replace_body || !body.is_empty() {
                        saved.title = title;
                        saved.body = body;
                    }
                    if saved.steps.is_empty() && saved.body.is_empty() {
                        self.plans.remove(&source);
                    } else {
                        self.plans.insert(source.clone(), saved);
                    }
                }
                let show = self.thread.target.as_ref() == Some(&source)
                    && self
                        .plans
                        .get(&source)
                        .is_some_and(|plan| !plan.steps.is_empty() || !plan.body.is_empty());
                if show {
                    cx.emit(DeskEvent::OpenPlan);
                }
                cx.notify();
            }
        }
    }

    fn store_commands(&mut self, target: &TurnSource, commands: Vec<SlashCommand>) {
        if commands.is_empty() {
            self.commands.entry(target.clone()).or_default();
            return;
        }
        self.commands.insert(target.clone(), commands);
    }

    fn turn_router(&mut self) -> TurnRouter<'_> {
        TurnRouter {
            thread: &mut self.thread,
            preview: &self.preview,
            model: &self.model,
            thinking: &self.thinking,
            lines: &mut self.lines,
            tools: &mut self.tools,
            tool_open: &mut self.tool_open,
            open_tool: &mut self.open_tool,
            agent_open: &mut self.agent_open,
            runs: &mut self.runs,
            approvals: &mut self.approvals,
            deciding: &mut self.deciding,
        }
    }

    fn on_turn_started(&mut self, source: TurnSource, text: &str) {
        self.turn_router().on_turn_started(source, text);
    }

    fn on_assistant_chunk(&mut self, source: TurnSource, text: &str) {
        self.turn_router().on_assistant_chunk(source, text);
    }

    fn on_thinking_chunk(&mut self, source: TurnSource, text: &str) {
        self.turn_router().on_thinking_chunk(source, text);
    }

    fn on_tool_chunk(
        &mut self,
        source: TurnSource,
        id: String,
        title: String,
        input: String,
        output: String,
        changes: Vec<FileChange>,
    ) {
        self.turn_router()
            .on_tool_chunk(source, id, title, input, output, changes);
    }

    fn on_memory_chunk(&mut self, source: TurnSource, marker: MemoryMarker) {
        self.turn_router().on_memory_chunk(source, marker);
    }

    fn on_turn_ended(&mut self, source: TurnSource, cx: &mut Context<Self>) {
        let should_notify = !self.turn_outcomes.contains_key(&source);
        if should_notify {
            self.turn_outcomes.insert(source.clone(), TurnOutcome::Done);
        }
        self.turn_router().on_turn_ended(source.clone());
        self.link.refresh();
        if should_notify {
            let title = self.thread_title_for(&source);
            let notice = crate::notify::build_thread_notice(
                crate::notify::NoticeKind::Finished,
                &source,
                title,
                &self.bots,
            );
            self.emit_system_notice(notice, cx);
        }
    }

    fn notify_turn_failed(&mut self, source: &TurnSource, cx: &mut Context<Self>) {
        if self.turn_outcomes.contains_key(source) {
            return;
        }
        self.turn_outcomes
            .insert(source.clone(), TurnOutcome::Failed);
        let title = self.thread_title_for(source);
        let notice = crate::notify::build_thread_notice(
            crate::notify::NoticeKind::Failed,
            source,
            title,
            &self.bots,
        );
        self.emit_system_notice(notice, cx);
    }

    fn emit_system_notice(&self, notice: crate::notify::SystemNotice, cx: &mut Context<Self>) {
        if crate::notify::thread_is_focused(
            self.window_active,
            self.thread.target.as_ref(),
            notice.target.as_ref(),
        ) {
            return;
        }
        cx.emit(DeskEvent::SystemNotice(notice));
    }

    fn thread_title_for(&self, source: &TurnSource) -> Option<&str> {
        let open = (self.thread.target.as_ref() == Some(source))
            .then_some(self.preview.as_str())
            .filter(|title| real_title(title));
        let run = self
            .runs
            .get(source)
            .map(|run| run.title.as_str())
            .filter(|title| real_title(title));
        let seen = self
            .thread
            .seen
            .get(source)
            .map(|seen| seen.title.as_str())
            .filter(|title| real_title(title));
        let listed = crate::notify::thread_title_from_rows(&self.thread.threads, source)
            .filter(|title| real_title(title));
        open.or(run).or(seen).or(listed)
    }

    fn replace_approvals(&mut self, list: Vec<PermissionRequest>) {
        self.turn_router().replace_approvals(list);
    }

    fn resolve_approval(&mut self, request_id: &RequestId, decision: Decision) {
        self.turn_router().resolve_approval(request_id, decision);
    }

    fn replace_questions(&mut self, list: Vec<QuestionRequest>) {
        self.questions.clear();
        for request in list {
            self.questions
                .insert(super::QuestionKey(request.id.clone()), request);
        }
        self.answering
            .retain(|id| self.questions.contains_key(&super::QuestionKey(id.clone())));
    }

    fn resolve_question(&mut self, request_id: &RequestId) {
        self.answering.remove(request_id);
        self.questions
            .remove(&super::QuestionKey(request_id.clone()));
        if self.question_input_id.as_ref() == Some(request_id) {
            self.question_input_id = None;
        }
    }

    fn on_bot_deleted(&mut self, bot_id: BotId, cx: &mut Context<Self>) {
        self.bots.retain(|bot| bot.config.id != bot_id);
        self.takeovers.remove(&bot_id);
        self.live_views.remove(&bot_id);
        self.runs.retain(
            |target, _| !matches!(target, TurnSource::Bot { bot_id: id, .. } if id == &bot_id),
        );
        self.thread.seen.retain(
            |target, _| !matches!(target, TurnSource::Bot { bot_id: id, .. } if id == &bot_id),
        );
        self.thread.threads.retain(
            |row| !matches!(&row.target, TurnSource::Bot { bot_id: id, .. } if id == &bot_id),
        );
        if self.bot_builder.selected_id.as_ref() == Some(&bot_id) {
            self.bot_builder.selected_id = None;
            self.bot_builder.vm_mode = mancer_protocol::BotVmMode::Coding;
            self.bot_builder.model.clear();
            self.bot_builder.thinking.clear();
            self.bot_builder.error.clear();
            self.bot_builder.saved_note = "Deleted.".to_string();
            self.bot_builder.fields_dirty = true;
            self.bot_builder.pickers_dirty = true;
        }
        cx.emit(DeskEvent::NotifySuccess("Bot deleted.".into()));
        if self.active_bot_id().as_ref() == Some(&bot_id) {
            self.set_thread_target(None);
            self.thread.pending_target = None;
            self.thread.chosen = false;
            self.thread.folder = self.thread.default_project.clone();
            self.preview = "New thread".to_string();
            self.lines.clear();
            self.pickers_dirty = true;
            self.sync_workspace_after_target_change();
        }
    }

    fn on_live_view_opened(&mut self, bot_id: BotId, opened: LiveViewOpened) {
        if opened.interactive {
            let entry = self
                .takeovers
                .entry(bot_id.clone())
                .or_insert_with(|| TakeoverState {
                    bot_id: bot_id.clone(),
                    thread_id: None,
                    reason: "Interactive takeover".to_string(),
                    view_url: opened.view_url.clone(),
                    ws_url: Some(opened.ws_url.clone()),
                });
            entry.view_url = opened.view_url.clone();
            entry.ws_url = Some(opened.ws_url.clone());
        }
        self.live_views.insert(bot_id, opened);
        self.start_error.clear();
    }

    fn fail_call(&mut self, message: String) {
        if self.picking {
            self.picking = false;
            self.retargeting = false;
            self.queued = None;
            if let Some(previous) = self.retire.take() {
                self.set_thread_target(Some(previous.clone()));
                self.thread.pending_target = Some(OpenTarget::from(previous));
            }
            self.thread.chosen = false;
            self.thread.keep_choice = false;
        }
        if self.expect_roster {
            self.settings_error = message;
            self.expect_roster = false;
            self.saving_agents = false;
            self.setup_advance_agents = false;
        } else if !has_conversation(&self.lines) {
            self.start_error = message;
        } else {
            self.push_note(message);
        }
    }

    pub(super) fn load(&mut self, loaded: Loaded) {
        if self.worktree_config.is_none() {
            self.link.worktree_get();
        }
        if valid_host_folder(&loaded.default_project) {
            self.thread.default_project = Some(loaded.default_project);
        }
        if self.thread.target.is_none() && self.thread.folder.is_none() && self.can_pick_folder() {
            self.thread.folder = self.thread.default_project.clone();
        }
        self.thread.threads = keep_titles(&self.thread.threads, loaded.threads);
        if self.open_ticket == 0
            && let Some(opened) = loaded.opened
        {
            match opened {
                Ok(opened) => self.show_thread(opened),
                Err(message) if has_conversation(&self.lines) => self.push_note(message),
                Err(message) => self.start_error = message,
            }
        }
        if let Some(models) = loaded.models {
            match models {
                Ok(list) => {
                    self.model = list.current;
                    self.thinking = list.thinking;
                    self.models = list.models;
                    self.levels = list.levels;
                    self.pickers_dirty = true;
                }
                Err(message) if has_conversation(&self.lines) && self.model.is_empty() => {
                    self.push_note(message);
                }
                Err(_) => {}
            }
        }
    }

    pub(super) fn deleted(&mut self, target: TurnSource, opened: Option<OpenedThread>) {
        let quiet = self.quiet_delete.as_ref() == Some(&target);
        self.thread.threads.retain(|row| row.target != target);
        self.thread.seen.remove(&target);
        self.turn_outcomes.remove(&target);
        self.commands.remove(&target);
        self.plans.remove(&target);
        self.usages.remove(&target);
        if quiet {
            self.quiet_delete = None;
        }
        if quiet || self.thread.target.as_ref() != Some(&target) {
            return;
        }
        if let Some(opened) = opened {
            self.show_thread(opened);
            return;
        }
        self.set_thread_target(None);
        self.thread.pending_target = None;
        self.thread.chosen = false;
        self.thread.folder = self.thread.default_project.clone();
        self.preview = "New thread".to_string();
        self.lines.clear();
        self.pickers_dirty = true;
        self.sync_workspace_after_target_change();
    }

    pub(super) fn cleared(&mut self, previous: TurnSource, opened: OpenedThread) {
        self.runs.remove(&previous);
        self.thread.seen.remove(&previous);
        self.turn_outcomes.remove(&previous);
        self.commands.remove(&previous);
        self.plans.remove(&previous);
        self.usages.remove(&previous);
        self.thread.threads.retain(|row| row.target != previous);
        self.queued = None;
        self.lines.clear();
        self.tools.clear();
        self.tool_open = None;
        self.open_tool = None;
        self.agent_open = None;
        self.thinking_open.clear();
        self.show_thread(opened);
    }

    pub(super) fn adopt(&mut self, opened: OpenedThread) {
        self.picking = false;
        self.retargeting = false;
        let retire = self.retire.take();
        let previous = self.thread.target.clone();
        let target = opened.target.clone();
        self.store_commands(&target, opened.commands.clone());
        store_opened_plan(self, &target, &opened);
        store_opened_usage(self, &target, &opened);
        self.set_thread_target(Some(target.clone()));
        self.thread.pending_target = Some(OpenTarget::from(target.clone()));
        self.thread.chosen = true;
        if !opened.model.is_empty() {
            self.model = opened.model;
        }
        if !opened.thinking.is_empty() {
            self.thinking = opened.thinking;
        }
        self.levels = opened.levels;
        self.models = opened.models;
        self.pickers_dirty = true;
        self.thread.folder = resolve_opened_folder(
            &target,
            opened.folder.as_deref(),
            self.thread.default_project.as_deref(),
            &self.bots,
        );
        let updated_at = opened.updated_at;
        {
            if let Some(prev) = previous.as_ref()
                && let Some(row) = self
                    .thread
                    .threads
                    .iter_mut()
                    .find(|row| &row.target == prev)
            {
                row.target = target.clone();
                row.updated_at = updated_at;
                row.folder = self.thread.folder.clone();
            } else if let Some(row) = self
                .thread
                .threads
                .iter_mut()
                .find(|row| row.target == target)
            {
                row.updated_at = updated_at;
                row.folder = self.thread.folder.clone();
            } else {
                self.thread.threads.insert(
                    0,
                    ThreadRow {
                        target: target.clone(),
                        title: self.preview.clone(),
                        updated_at,
                        folder: self.thread.folder.clone(),
                        busy: false,
                    },
                );
            }
        }
        if let Some(retire_target) = retire
            && retire_target != target
        {
            self.quiet_delete = Some(retire_target.clone());
            self.link.delete(retire_target);
        }
        self.sync_workspace_after_target_change();
    }

    pub(super) fn show_thread(&mut self, opened: OpenedThread) {
        self.picking = false;
        let retire = self.retire.take();
        self.start_error.clear();
        let target = opened.target.clone();
        self.store_commands(&target, opened.commands.clone());
        store_opened_plan(self, &target, &opened);
        store_opened_usage(self, &target, &opened);
        let pending = self.thread.target.is_none() || self.thread.target.as_ref() == Some(&target);
        let keep_title = pending && real_title(&self.preview) && !real_title(&opened.title);
        self.set_thread_target(Some(target.clone()));
        self.thread.pending_target = Some(OpenTarget::from(target.clone()));
        if !keep_title {
            self.preview = if real_title(&opened.title) {
                opened.title
            } else if opened.title.is_empty() {
                default_title_for(&target, &self.bots)
            } else {
                opened.title
            };
        }
        if !opened.model.is_empty() {
            self.model = opened.model;
        }
        if !opened.thinking.is_empty() {
            self.thinking = opened.thinking;
        }
        self.levels = opened.levels.clone();
        self.models = opened.models.clone();
        self.pickers_dirty = true;
        self.thread.folder = resolve_opened_folder(
            &target,
            opened.folder.as_deref(),
            self.thread.default_project.as_deref(),
            &self.bots,
        );

        let mapped_history = history_entries(opened.lines, &opened.records);

        let keep_lines = (pending && mapped_history.is_empty() && !self.lines.is_empty())
            || self.queued.as_ref().is_some_and(|queued| {
                !self.lines.is_empty()
                    && ((queued.target.is_none() && queued.ticket == self.open_ticket)
                        || queued.target.as_ref() == Some(&target))
            });

        if self.runs.contains_key(&target) {
            let unseeded = self
                .runs
                .get(&target)
                .is_some_and(|run| !run.seeded_from_history);
            if unseeded {
                let mut combined = mapped_history;
                combined.append(&mut self.lines);
                self.lines = combined;
                self.trim_lines();
                if let Some(run) = self.runs.get_mut(&target) {
                    run.seeded_from_history = true;
                }
            }
        } else if !keep_lines {
            self.lines = mapped_history;
            self.tools.clear();
            self.tool_open = None;
            self.open_tool = None;
            self.agent_open = None;
            self.thinking_open.clear();
        }

        let updated_at = opened.updated_at;
        {
            if let Some(row) = self
                .thread
                .threads
                .iter_mut()
                .find(|row| row.target == target)
            {
                row.title = self.preview.clone();
                row.updated_at = updated_at;
                row.folder = self.thread.folder.clone();
            } else {
                self.thread.threads.insert(
                    0,
                    ThreadRow {
                        target: target.clone(),
                        title: self.preview.clone(),
                        updated_at,
                        folder: self.thread.folder.clone(),
                        busy: false,
                    },
                );
            }
        }

        let keep = self.thread.keep_choice;
        self.thread.keep_choice = false;
        self.thread.chosen = self.thread.chosen || keep || has_conversation(&self.lines);
        self.align_open_title();
        if !self.runs.contains_key(&target) {
            self.thread.seen.insert(
                target.clone(),
                SeenThread {
                    title: self.preview.clone(),
                    model: self.model.clone(),
                    thinking: self.thinking.clone(),
                    folder: self.thread.folder.clone(),
                    lines: capped_lines(&self.lines),
                },
            );
        }
        if let Some(retire_target) = retire
            && retire_target != target
        {
            self.quiet_delete = Some(retire_target.clone());
            self.link.delete(retire_target);
        }
        self.sync_workspace_after_target_change();
        self.link.models(target);
    }

    fn align_open_title(&mut self) {
        let Some(active) = self.thread.target.clone() else {
            return;
        };
        let Some(index) = self
            .thread
            .threads
            .iter()
            .position(|row| row.target == active)
        else {
            return;
        };
        let row_title = self.thread.threads[index].title.clone();
        if real_title(&row_title) {
            self.preview = row_title;
        } else if real_title(&self.preview) {
            self.thread.threads[index].title = self.preview.clone();
        }
        if let Some(seen) = self.thread.seen.get_mut(&active) {
            seen.title = self.preview.clone();
        }
    }

    pub(super) fn push_note(&mut self, text: impl Into<SharedString>) {
        self.lines.push(Entry::Note(text.into()));
        self.trim_lines();
    }

    pub(super) fn toggle_card(&mut self, id: String) {
        self.open_tool = if self.open_tool.as_deref() == Some(id.as_str()) {
            None
        } else {
            Some(id)
        };
    }

    pub(super) fn toggle_tools(&mut self, start: usize) {
        self.tool_open = if self.tool_open == Some(start) {
            None
        } else {
            Some(start)
        };
    }

    pub(super) fn toggle_agent(&mut self, start: usize, name: String) {
        self.agent_open = if self
            .agent_open
            .as_ref()
            .is_some_and(|(at, open)| *at == start && open == &name)
        {
            None
        } else {
            Some((start, name))
        };
    }

    pub(super) fn toggle_thinking(&mut self, index: usize) {
        if !self.thinking_open.remove(&index) {
            self.thinking_open.insert(index);
        }
    }

    pub(super) fn tick_tools(&mut self) -> bool {
        let mut changed = self.tools.tick();
        for run in self.runs.values_mut() {
            if run.parked && run.tools.tick() {
                changed = true;
            }
        }
        changed
    }

    pub(super) fn trim_lines(&mut self) {
        trim_active_lines(
            &mut self.lines,
            &mut self.tools,
            &mut self.tool_open,
            &mut self.open_tool,
            &mut self.agent_open,
        );
    }
}

struct TurnRouter<'a> {
    thread: &'a mut ThreadPane,
    preview: &'a str,
    model: &'a str,
    thinking: &'a str,
    lines: &'a mut Vec<Entry>,
    tools: &'a mut ToolFace,
    tool_open: &'a mut Option<usize>,
    open_tool: &'a mut Option<String>,
    agent_open: &'a mut Option<(usize, String)>,
    runs: &'a mut HashMap<TurnSource, ActiveRun>,
    approvals: &'a mut BTreeMap<ApprovalKey, PermissionRequest>,
    deciding: &'a mut HashSet<RequestId>,
}

impl TurnRouter<'_> {
    fn has_approval_for(&self, target: &TurnSource) -> bool {
        self.approvals
            .values()
            .any(|req| req.source.as_turn_source().as_ref() == Some(target))
    }

    fn trim_active(&mut self) {
        trim_active_lines(
            self.lines,
            self.tools,
            self.tool_open,
            self.open_tool,
            self.agent_open,
        );
    }

    fn ensure_active_run_entry(&mut self, source: &TurnSource, active_view: bool) -> bool {
        if self.runs.contains_key(source) {
            return true;
        }
        if self.runs.len() >= MAX_CONCURRENT_RUNS {
            return false;
        }
        if active_view {
            self.runs.insert(
                source.clone(),
                ActiveRun {
                    title: self.preview.to_string(),
                    lines: Vec::new(),
                    tools: ToolFace::new(),
                    held: String::new(),
                    tool_open: None,
                    open_tool: None,
                    agent_open: None,
                    parked: false,
                    seeded_from_history: true,
                    received_chunk: false,
                },
            );
            return true;
        }
        let seeded = self.thread.seen.get(source);
        let title = seeded
            .map(|item| item.title.clone())
            .or_else(|| {
                self.thread
                    .threads
                    .iter()
                    .find(|row| &row.target == source)
                    .map(|row| row.title.clone())
            })
            .unwrap_or_else(|| "New thread".to_string());
        let lines = seeded.map(|item| item.lines.clone()).unwrap_or_default();
        self.runs.insert(
            source.clone(),
            ActiveRun {
                title,
                lines,
                tools: ToolFace::new(),
                held: String::new(),
                tool_open: None,
                open_tool: None,
                agent_open: None,
                parked: true,
                seeded_from_history: seeded.is_some(),
                received_chunk: false,
            },
        );
        true
    }

    fn on_turn_started(&mut self, source: TurnSource, text: &str) {
        let active_view = self.thread.target.as_ref() == Some(&source);
        if active_view {
            self.thread.chosen = true;
        }
        let _ = self.ensure_active_run_entry(&source, active_view);
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        if active_view {
            push_delegated_prompt(self.lines, text);
            self.trim_active();
        } else if let Some(run) = self.runs.get_mut(&source) {
            push_delegated_prompt(&mut run.lines, text);
            trim_entry_vec(&mut run.lines, &mut run.tools);
        }
    }

    fn on_assistant_chunk(&mut self, source: TurnSource, text: &str) {
        if text.is_empty() {
            return;
        }
        let active_view = self.thread.target.as_ref() == Some(&source);
        if !self.ensure_active_run_entry(&source, active_view) {
            return;
        }
        if let Some(run) = self.runs.get_mut(&source) {
            run.received_chunk = true;
        }
        let waiting_approval = self.has_approval_for(&source);
        if active_view {
            if waiting_approval {
                if let Some(run) = self.runs.get_mut(&source) {
                    run.held.push_str(text);
                }
            } else {
                append_reply(self.lines, true, text);
                self.trim_active();
            }
        } else if let Some(run) = self.runs.get_mut(&source) {
            if waiting_approval {
                run.held.push_str(text);
            } else {
                append_reply(&mut run.lines, true, text);
                trim_entry_vec(&mut run.lines, &mut run.tools);
            }
        }
    }

    fn on_thinking_chunk(&mut self, source: TurnSource, text: &str) {
        if text.is_empty() {
            return;
        }
        let active_view = self.thread.target.as_ref() == Some(&source);
        if !self.ensure_active_run_entry(&source, active_view) {
            return;
        }
        if let Some(run) = self.runs.get_mut(&source) {
            run.received_chunk = true;
        }
        if active_view {
            append_thinking(self.lines, true, text);
            self.trim_active();
        } else if let Some(run) = self.runs.get_mut(&source) {
            append_thinking(&mut run.lines, true, text);
            trim_entry_vec(&mut run.lines, &mut run.tools);
        }
    }

    fn on_tool_chunk(
        &mut self,
        source: TurnSource,
        id: String,
        title: String,
        input: String,
        output: String,
        changes: Vec<FileChange>,
    ) {
        if title.is_empty() && input.is_empty() && output.is_empty() && changes.is_empty() {
            return;
        }
        let active_view = self.thread.target.as_ref() == Some(&source);
        if !self.ensure_active_run_entry(&source, active_view) {
            return;
        }
        if let Some(run) = self.runs.get_mut(&source) {
            run.received_chunk = true;
        }
        if active_view {
            push_tool_entry(self.lines, self.tools, id, title, input, output, changes);
            self.trim_active();
        } else if let Some(run) = self.runs.get_mut(&source) {
            push_tool_entry(
                &mut run.lines,
                &mut run.tools,
                id,
                title,
                input,
                output,
                changes,
            );
            trim_entry_vec(&mut run.lines, &mut run.tools);
        }
    }

    fn on_memory_chunk(&mut self, source: TurnSource, marker: MemoryMarker) {
        let active_view = self.thread.target.as_ref() == Some(&source);
        if !self.ensure_active_run_entry(&source, active_view) {
            return;
        }
        if active_view {
            self.lines.push(Entry::Memory(marker));
            self.trim_active();
        } else if let Some(run) = self.runs.get_mut(&source) {
            run.lines.push(Entry::Memory(marker));
            trim_entry_vec(&mut run.lines, &mut run.tools);
        }
    }

    fn on_turn_ended(&mut self, source: TurnSource) {
        let removed = self.runs.remove(&source);
        let active_view = self.thread.target.as_ref() == Some(&source);
        if active_view {
            if let Some(run) = removed
                && !run.held.is_empty()
            {
                append_reply(self.lines, true, &run.held);
                self.trim_active();
            }
            self.tools.settle();
            self.thread.seen.insert(
                source,
                SeenThread {
                    title: self.preview.to_string(),
                    model: self.model.to_string(),
                    thinking: self.thinking.to_string(),
                    folder: self.thread.folder.clone(),
                    lines: capped_lines(self.lines),
                },
            );
        } else if let Some(mut run) = removed {
            if !run.held.is_empty() {
                append_reply(&mut run.lines, true, &run.held);
                trim_entry_vec(&mut run.lines, &mut run.tools);
            }
            run.tools.settle();
            if run.seeded_from_history {
                save_finished_run(self.thread, &source, run);
            } else {
                self.thread.seen.remove(&source);
            }
        }
    }

    fn replace_approvals(&mut self, list: Vec<PermissionRequest>) {
        self.approvals.clear();
        for request in list {
            self.approvals
                .insert(ApprovalKey(request.id.clone()), request);
        }
        self.deciding
            .retain(|id| self.approvals.contains_key(&ApprovalKey(id.clone())));
    }

    fn resolve_approval(&mut self, request_id: &RequestId, _decision: Decision) {
        self.deciding.remove(request_id);
        let Some(removed) = self.approvals.remove(&ApprovalKey(request_id.clone())) else {
            return;
        };
        let Some(target) = removed.source.as_turn_source() else {
            return;
        };
        if self.has_approval_for(&target) {
            return;
        }
        let active_view = self.thread.target.as_ref() == Some(&target);
        if let Some(run) = self.runs.get_mut(&target)
            && !run.held.is_empty()
        {
            let held = std::mem::take(&mut run.held);
            if active_view {
                append_reply(self.lines, true, &held);
                self.trim_active();
            } else {
                append_reply(&mut run.lines, true, &held);
                trim_entry_vec(&mut run.lines, &mut run.tools);
            }
        }
    }
}

fn save_finished_run(thread: &mut ThreadPane, source: &TurnSource, run: ActiveRun) {
    let existing_model = thread
        .seen
        .get(source)
        .map(|seen| seen.model.clone())
        .unwrap_or_default();
    let existing_thinking = thread
        .seen
        .get(source)
        .map(|seen| seen.thinking.clone())
        .unwrap_or_default();
    let existing_folder = thread
        .seen
        .get(source)
        .and_then(|seen| seen.folder.clone())
        .or_else(|| {
            thread
                .threads
                .iter()
                .find(|row| &row.target == source)
                .and_then(|row| row.folder.clone())
        });
    thread.seen.insert(
        source.clone(),
        SeenThread {
            title: run.title,
            model: existing_model,
            thinking: existing_thinking,
            folder: existing_folder,
            lines: capped_lines(&run.lines),
        },
    );
}

fn push_delegated_prompt(lines: &mut Vec<Entry>, text: &str) {
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    if let Some(Entry::User(existing)) = lines.last()
        && existing == text
    {
        return;
    }
    lines.push(Entry::User(text.to_string()));
}

fn trim_active_lines(
    lines: &mut Vec<Entry>,
    tools: &mut ToolFace,
    tool_open: &mut Option<usize>,
    open_tool: &mut Option<String>,
    agent_open: &mut Option<(usize, String)>,
) {
    if lines.len() > 400 {
        let extra = lines.len() - 400;
        lines.drain(0..extra);
        tools.clear();
        *tool_open = None;
        *open_tool = None;
        *agent_open = None;
    }
}

fn trim_entry_vec(lines: &mut Vec<Entry>, tools: &mut ToolFace) {
    if lines.len() > 400 {
        let extra = lines.len() - 400;
        lines.drain(0..extra);
        tools.clear();
    }
}

fn push_tool_entry(
    lines: &mut Vec<Entry>,
    tools: &mut ToolFace,
    id: String,
    title: String,
    input: String,
    output: String,
    changes: Vec<FileChange>,
) {
    if !id.is_empty() {
        for entry in lines.iter_mut().rev() {
            let Entry::Tool(card) = entry else {
                continue;
            };
            if card.id != id {
                continue;
            }
            if !title.is_empty() {
                card.title = title;
            }
            if !input.is_empty() {
                card.input = input;
            }
            if !output.is_empty() {
                card.output = output;
            }
            if !changes.is_empty() {
                card.changes = changes;
            }
            return;
        }
    }
    let group = tool_group_start(lines);
    let titled = if title.is_empty() { id.clone() } else { title };
    lines.push(Entry::Tool(ToolCard {
        id: id.clone(),
        title: titled,
        input,
        output,
        changes,
    }));
    if id.is_empty() {
        let latest = lines.len() - 1;
        tools.note(group, latest);
    }
}

fn default_title_for(target: &TurnSource, bots: &[BotSummary]) -> String {
    match target {
        TurnSource::Chief { .. } => "Chief".to_string(),
        TurnSource::Bot { bot_id, .. } => bots
            .iter()
            .find(|bot| &bot.config.id == bot_id)
            .map(|bot| {
                if bot.config.name.is_empty() {
                    format!("bot:{bot_id}")
                } else {
                    bot.config.name.clone()
                }
            })
            .unwrap_or_else(|| format!("bot:{bot_id}")),
        TurnSource::Agent { .. } => "New thread".to_string(),
    }
}

fn resolve_opened_folder(
    target: &TurnSource,
    opened_folder: Option<&str>,
    default_project: Option<&str>,
    bots: &[BotSummary],
) -> Option<String> {
    let clean = |value: Option<&str>| {
        value
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    match target {
        TurnSource::Chief { .. } => None,
        TurnSource::Bot { bot_id, .. } => clean(opened_folder).or_else(|| {
            bots.iter()
                .find(|bot| &bot.config.id == bot_id)
                .and_then(|bot| clean(bot.config.project.as_deref()))
        }),
        TurnSource::Agent { .. } => clean(opened_folder).or_else(|| clean(default_project)),
    }
}

pub(super) fn sync_bots_and_takeovers(
    bots: &mut Vec<BotSummary>,
    takeovers: &mut BTreeMap<BotId, TakeoverState>,
    incoming: Vec<BotSummary>,
) {
    *bots = incoming;
    let mut active_ids = HashSet::new();
    for bot in bots.iter() {
        if let BotPresence::HumanTakeover { view_url, reason } = &bot.presence {
            active_ids.insert(bot.config.id.clone());
            let entry = takeovers
                .entry(bot.config.id.clone())
                .or_insert_with(|| TakeoverState {
                    bot_id: bot.config.id.clone(),
                    thread_id: None,
                    reason: reason.clone(),
                    view_url: view_url.clone(),
                    ws_url: None,
                });
            if !reason.is_empty() {
                entry.reason = reason.clone();
            }
            if !view_url.is_empty() {
                entry.view_url = view_url.clone();
            }
        }
    }
    takeovers.retain(|bot_id, _| active_ids.contains(bot_id));
}

pub(super) fn upsert_bot(
    bots: &mut Vec<BotSummary>,
    takeovers: &mut BTreeMap<BotId, TakeoverState>,
    bot: BotSummary,
) {
    let bot_id = bot.config.id.clone();
    match &bot.presence {
        BotPresence::HumanTakeover { view_url, reason } => {
            let entry = takeovers
                .entry(bot_id.clone())
                .or_insert_with(|| TakeoverState {
                    bot_id: bot_id.clone(),
                    thread_id: None,
                    reason: reason.clone(),
                    view_url: view_url.clone(),
                    ws_url: None,
                });
            if !reason.is_empty() {
                entry.reason = reason.clone();
            }
            if !view_url.is_empty() {
                entry.view_url = view_url.clone();
            }
        }
        _ => {
            takeovers.remove(&bot_id);
        }
    }
    if let Some(existing) = bots.iter_mut().find(|row| row.config.id == bot_id) {
        *existing = bot;
    } else {
        bots.push(bot);
    }
}

pub(super) fn record_takeover_requested(
    bots: &mut [BotSummary],
    takeovers: &mut BTreeMap<BotId, TakeoverState>,
    bot_id: BotId,
    thread_id: String,
    reason: String,
    view_url: String,
    ws_url: String,
) {
    if let Some(bot) = bots.iter_mut().find(|row| row.config.id == bot_id) {
        bot.presence = BotPresence::HumanTakeover {
            view_url: view_url.clone(),
            reason: reason.clone(),
        };
    }
    takeovers.insert(
        bot_id.clone(),
        TakeoverState {
            bot_id,
            thread_id: (!thread_id.is_empty()).then_some(thread_id),
            reason,
            view_url,
            ws_url: (!ws_url.is_empty()).then_some(ws_url),
        },
    );
}

fn keep_titles(current: &[ThreadRow], incoming: Vec<ThreadRow>) -> Vec<ThreadRow> {
    let rows: Vec<ThreadRow> = incoming
        .into_iter()
        .map(|mut row| {
            if !real_title(&row.title)
                && let Some(old) = current.iter().find(|old| old.target == row.target)
                && real_title(&old.title)
            {
                row.title = old.title.clone();
            }
            if row.folder.as_deref().unwrap_or("").is_empty()
                && let Some(old) = current.iter().find(|old| old.target == row.target)
                && old
                    .folder
                    .as_deref()
                    .is_some_and(|folder| !folder.is_empty())
            {
                row.folder = old.folder.clone();
            }
            row
        })
        .collect();
    let mut held = Vec::new();
    for old in current {
        if rows.iter().any(|row| row.target == old.target) {
            continue;
        }
        if old.updated_at.is_empty() {
            held.push(old.clone());
        }
    }
    held.extend(rows);
    held
}

fn real_title(title: &str) -> bool {
    let title = title.trim();
    !title.is_empty() && title != "New thread" && !is_marker(title)
}

fn is_marker(title: &str) -> bool {
    mancer_protocol::is_memory_marker(title)
}

/// History the desk draws. A memory block is model context, so it stays off the screen.
fn history_entries(lines: Vec<TranscriptLine>, records: &[LogRecord]) -> Vec<Entry> {
    if records.is_empty() {
        lines
            .into_iter()
            .filter_map(|line| match line.role {
                LineRole::User => user_entry(&line.text),
                LineRole::Assistant => Some(Entry::Reply(line.text)),
                LineRole::Thinking => Some(Entry::Thinking(line.text)),
                LineRole::Tool => Some(plain_tool(&line.text)),
            })
            .collect()
    } else {
        let mut entries = Vec::new();
        let mut tool_at: std::collections::HashMap<String, usize> =
            std::collections::HashMap::new();
        for record in records {
            match record.kind {
                LogKind::User => {
                    if let Some(entry) = user_entry(&record.text) {
                        entries.push(entry);
                    }
                }
                LogKind::Assistant => append_reply(&mut entries, true, &record.text),
                LogKind::Thinking => entries.push(Entry::Thinking(record.text.clone())),
                LogKind::Comment => entries.push(Entry::Note(record.text.clone().into())),
                LogKind::Files | LogKind::Checkpoint => {}
                LogKind::Tool if !record.tool_id.is_empty() => {
                    if let Some(&index) = tool_at.get(&record.tool_id) {
                        if let Entry::Tool(card) = &mut entries[index] {
                            merge_tool_card(card, record);
                        }
                    } else {
                        tool_at.insert(record.tool_id.clone(), entries.len());
                        entries.push(tool_history_entry(record));
                    }
                }
                LogKind::Tool => entries.push(tool_history_entry(record)),
            }
        }
        entries
    }
}

fn merge_tool_card(card: &mut ToolCard, record: &LogRecord) {
    if let Some(title) = tool_title_line(&record.text) {
        card.title = title;
    }
    if let Some(body) = tool_body_after_title(&record.text) {
        if is_ask_user_title(&card.title) {
            store_ask_user_body(card, body);
        } else {
            card.output = body;
        }
    }
    if !record.changes.is_empty() {
        card.changes = record.changes.clone();
    }
}

fn store_ask_user_body(card: &mut ToolCard, body: String) {
    if ask_user_body_is_result(&body) {
        card.output = body;
    } else if card.input.is_empty() {
        card.input = body;
    } else {
        card.output = body;
    }
}

fn tool_body_after_title(text: &str) -> Option<String> {
    let mut lines = text.lines().skip_while(|line| line.is_empty());
    lines.next()?;
    let body = lines.collect::<Vec<_>>().join("\n");
    (!body.trim().is_empty()).then_some(body)
}

fn tool_title_line(text: &str) -> Option<String> {
    text.lines()
        .find(|line| !line.is_empty())
        .map(str::to_string)
}

fn tool_history_entry(record: &LogRecord) -> Entry {
    if record.tool_id.is_empty() && record.changes.is_empty() {
        return plain_tool(if record.text.is_empty() {
            &record.tool_id
        } else {
            &record.text
        });
    }
    let title = tool_title_line(&record.text)
        .or_else(|| record.changes.first().map(|change| change.path.clone()))
        .unwrap_or_else(|| record.tool_id.clone());
    let id = if record.tool_id.is_empty() {
        format!("log-{}", record.seq)
    } else {
        record.tool_id.clone()
    };
    let mut card = ToolCard {
        id,
        title,
        input: String::new(),
        output: String::new(),
        changes: record.changes.clone(),
    };
    if is_ask_user_title(&card.title)
        && let Some(body) = tool_body_after_title(&record.text)
    {
        store_ask_user_body(&mut card, body);
    }
    Entry::Tool(card)
}

fn user_entry(text: &str) -> Option<Entry> {
    let text = mancer_protocol::visible_user_text(text);
    if text.is_empty() {
        None
    } else {
        Some(Entry::User(text))
    }
}

fn apply_service(
    pane: &mut ServicePane,
    link: &Link,
    id: String,
    name: String,
    state: String,
    on_crash: String,
) {
    if let Some(row) = pane.services.iter_mut().find(|row| row.id == id) {
        row.name = name;
        row.state = state;
        row.on_crash = on_crash;
    } else {
        pane.services.push(ServiceStatus {
            id: id.clone(),
            name,
            state,
            port: 0,
            on_crash,
        });
    }
    link.services();
    if pane.service_id.as_deref() == Some(id.as_str()) {
        link.service_logs(id);
    }
}

fn refresh_reviews(link: &Link, folder: String) {
    link.reviews(folder);
}

fn replace_services(pane: &mut ServicePane, rows: Vec<ServiceStatus>) {
    if pane
        .service_id
        .as_ref()
        .is_some_and(|id| !rows.iter().any(|row| &row.id == id))
    {
        pane.service_id = None;
        pane.service_logs.clear();
    }
    pane.services = rows;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{Command, Link};
    use mancer_protocol::{BotConfig, BotVmMode};

    fn user_record(text: &str) -> LogRecord {
        LogRecord {
            seq: 1,
            actor: "user".into(),
            kind: LogKind::User,
            text: text.into(),
            tool_id: String::new(),
            paths: Vec::new(),
            commit: String::new(),
            parent: 0,
            changes: Vec::new(),
        }
    }

    #[test]
    fn a_reopened_tool_record_keeps_the_diff() {
        let record = LogRecord {
            seq: 4,
            actor: "cursor".into(),
            kind: LogKind::Tool,
            text: "Edit src/main.rs\n{\"path\":\"src/main.rs\"}".into(),
            tool_id: "call-9".into(),
            paths: Vec::new(),
            commit: String::new(),
            parent: 0,
            changes: vec![mancer_protocol::FileChange {
                path: "src/main.rs".into(),
                diff: "-old\n+new\n".into(),
            }],
        };
        let entries = history_entries(Vec::new(), &[record]);
        let Entry::Tool(card) = entries.first().unwrap_or_else(|| panic!("card")) else {
            panic!("the record was not a tool card");
        };
        assert_eq!(card.id, "call-9");
        assert_eq!(card.title, "Edit src/main.rs");
        assert_eq!(card.changes.len(), 1);
        assert!(card.changes[0].diff.contains("+new"));
    }

    #[test]
    fn a_reopened_ask_user_card_keeps_the_options_and_the_answer() {
        let call = LogRecord {
            seq: 6,
            actor: "harn".into(),
            kind: LogKind::Tool,
            text: "ask_user\n{\n  \"kind\": \"select\",\n  \"options\": [\n    {\"value\": \"red\", \"label\": \"Red\"},\n    {\"value\": \"green\", \"label\": \"Green\"},\n    {\"value\": \"blue\", \"label\": \"Blue\"}\n  ],\n  \"prompt\": \"Pick a color\"\n}".into(),
            tool_id: "call-3".into(),
            paths: Vec::new(),
            commit: String::new(),
            parent: 0,
            changes: Vec::new(),
        };
        let result = LogRecord {
            seq: 7,
            text: "ask_user\n{\"ok\":true,\"kind\":\"select\",\"value\":\"green\"}".into(),
            ..call.clone()
        };
        let entries = history_entries(Vec::new(), &[call, result]);
        assert_eq!(entries.len(), 1);
        let Entry::Tool(card) = entries.first().unwrap_or_else(|| panic!("card")) else {
            panic!("the question was split");
        };
        assert_eq!(card.title, "ask_user");
        assert!(card.input.contains("\"label\": \"Green\""));
        assert!(card.output.contains("\"value\":\"green\""));
        let Some(view) = super::super::transcript::ask_user_view(card) else {
            panic!("the reopened card had no question view");
        };
        assert_eq!(view.prompt, "Pick a color");
        assert_eq!(view.answer.as_deref(), Some("Green"));
        assert_eq!(view.choices.len(), 3);
    }

    #[test]
    fn a_tool_call_and_its_result_reopen_as_one_card() {
        let call = LogRecord {
            seq: 2,
            actor: "harn".into(),
            kind: LogKind::Tool,
            text: "Create test.txt: Write test.txt".into(),
            tool_id: "agent-abc-call-1".into(),
            paths: Vec::new(),
            commit: String::new(),
            parent: 0,
            changes: Vec::new(),
        };
        let result = LogRecord {
            seq: 3,
            text: "Create test.txt: Write test.txt\n{\"ok\":true}".into(),
            changes: vec![mancer_protocol::FileChange {
                path: "test.txt".into(),
                diff: "@@ -0,0 +1,1 @@\n+hello\n".into(),
            }],
            ..call.clone()
        };
        let entries = history_entries(Vec::new(), &[call, result]);
        assert_eq!(entries.len(), 1);
        let Entry::Tool(card) = entries.first().unwrap_or_else(|| panic!("card")) else {
            panic!("the write was split");
        };
        assert_eq!(card.id, "agent-abc-call-1");
        assert_eq!(card.changes.len(), 1);
        assert!(card.changes[0].diff.contains("+hello"));
    }

    #[test]
    fn reopened_history_splits_post_spawn_reply_and_joins_streamed_chunks() {
        let record = |seq: u64, kind: LogKind, tool_id: &str, text: &str| LogRecord {
            seq,
            actor: "harn".into(),
            kind,
            text: text.into(),
            tool_id: tool_id.into(),
            paths: Vec::new(),
            commit: String::new(),
            parent: 0,
            changes: Vec::new(),
        };
        let records = vec![
            record(1, LogKind::Assistant, "", "Spawning the wave."),
            record(
                2,
                LogKind::Tool,
                "call-11",
                "Started swarm-fixtures, swarm-readme\n{\"action\":\"spawn\"}",
            ),
            record(3, LogKind::Tool, "agent-88", "swarm-fixtures"),
            record(4, LogKind::Tool, "agent-29", "swarm-readme"),
            record(5, LogKind::Assistant, "", "Wave two is launched"),
            record(
                6,
                LogKind::Tool,
                "agent-29-call-12",
                "swarm-readme: Read README.md\n{\"path\":\"README.md\"}",
            ),
            record(7, LogKind::Assistant, "", " — three chunks."),
            record(8, LogKind::Tool, "agent-29", "swarm-readme\nDone"),
            record(9, LogKind::Tool, "agent-88", "swarm-fixtures\nDone"),
            record(10, LogKind::Assistant, "", "Wave two returned."),
        ];
        let entries = history_entries(Vec::new(), &records);
        let replies: Vec<&str> = entries
            .iter()
            .filter_map(|entry| match entry {
                Entry::Reply(text) => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            replies,
            vec![
                "Spawning the wave.",
                "Wave two is launched — three chunks.",
                "Wave two returned.",
            ]
        );
    }

    #[test]
    fn a_reopened_user_record_hides_the_memory_block() {
        let stored = format!(
            "{}\n## Porque reference\n\nNick\n{}\n\nhi",
            mancer_protocol::MEMORY_OPEN,
            mancer_protocol::MEMORY_CLOSE,
        );
        let records = vec![user_record(&stored)];
        let entries = history_entries(Vec::new(), &records);
        assert!(matches!(entries.as_slice(), [Entry::User(text)] if text == "hi"));
    }

    #[test]
    fn a_reopened_user_line_hides_the_memory_block() {
        let stored = format!(
            "{}\nnote\n{}\n\nhi",
            mancer_protocol::MEMORY_OPEN,
            mancer_protocol::MEMORY_CLOSE,
        );
        let lines = vec![TranscriptLine {
            role: LineRole::User,
            text: stored,
        }];
        let entries = history_entries(lines, &[]);
        assert!(matches!(entries.as_slice(), [Entry::User(text)] if text == "hi"));
    }

    #[test]
    fn a_delegated_prompt_is_shown_once() {
        let mut lines = vec![Entry::User("hi harn".to_string())];
        push_delegated_prompt(&mut lines, "hi harn");
        assert_eq!(lines.len(), 1);
        push_delegated_prompt(&mut lines, "  tell me one fact  ");
        assert!(matches!(lines.last(), Some(Entry::User(text)) if text == "tell me one fact"));
        lines.push(Entry::Reply("Octopuses have three hearts.".to_string()));
        push_delegated_prompt(&mut lines, "tell me one fact");
        assert_eq!(lines.len(), 4);
        push_delegated_prompt(&mut lines, "   ");
        assert_eq!(lines.len(), 4);
    }

    #[test]
    fn a_service_notice_reloads_the_list_for_an_existing_row() {
        let (link, rx) = Link::pair();
        let mut pane = ServicePane {
            services: vec![ServiceStatus {
                id: "local/api".into(),
                name: "api".into(),
                state: "running".into(),
                port: 41000,
                on_crash: "report".into(),
            }],
            service_id: Some("local/api".into()),
            service_logs: "old".into(),
        };
        apply_service(
            &mut pane,
            &link,
            "local/api".into(),
            "api".into(),
            "starting".into(),
            "report".into(),
        );
        let commands: Vec<Command> = rx.try_iter().collect();
        assert!(commands.iter().any(|cmd| matches!(cmd, Command::Services)));
        assert!(
            commands
                .iter()
                .any(|cmd| matches!(cmd, Command::ServiceLogs(id) if id == "local/api"))
        );
        assert_eq!(pane.services[0].state, "starting");
        replace_services(&mut pane, Vec::new());
        assert!(pane.service_id.is_none());
    }

    #[test]
    fn a_review_notice_reloads_the_list_with_explicit_folder() {
        let (link, rx) = Link::pair();
        refresh_reviews(&link, "/tmp/work".to_string());
        let commands: Vec<Command> = rx.try_iter().collect();
        assert!(
            commands
                .iter()
                .any(|cmd| matches!(cmd, Command::Reviews { folder } if folder == "/tmp/work"))
        );
    }

    #[test]
    fn a_memory_marker_does_not_replace_a_title() {
        let target = TurnSource::Agent {
            agent: "harn".into(),
            thread_id: "t".into(),
        };
        let current = vec![ThreadRow {
            target: target.clone(),
            title: "Nick says hello".into(),
            updated_at: String::new(),
            folder: None,
            busy: false,
        }];
        let incoming = vec![ThreadRow {
            target,
            title: "<!-- mancer-memory --> ## Mode".into(),
            updated_at: "now".into(),
            folder: None,
            busy: false,
        }];
        let rows = keep_titles(&current, incoming);
        assert_eq!(rows[0].title, "Nick says hello");
        assert_eq!(rows[0].updated_at, "now");
        assert!(is_marker("<!-- mancer-memory"));
        assert!(real_title("Nick says hello"));
        assert!(!real_title("New thread"));
    }

    #[test]
    fn keep_titles_keeps_a_saved_chief_thread() {
        let incoming = vec![ThreadRow {
            target: TurnSource::Chief {
                thread_id: "main".into(),
            },
            title: "Chief".into(),
            updated_at: "2026-12-02T18:38:33Z".into(),
            folder: Some("/work".into()),
            busy: false,
        }];
        let rows = keep_titles(&[], incoming);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title, "Chief");
        assert!(matches!(rows[0].target, TurnSource::Chief { .. }));
    }

    #[test]
    fn takeover_and_bot_changed_notices_stay_in_sync() -> Result<(), String> {
        let bot_id = BotId::new("qa-1").map_err(|err| err.to_string())?;
        let mut bots = vec![BotSummary {
            config: BotConfig {
                id: bot_id.clone(),
                name: "QA".into(),
                role_prompt: String::new(),
                vm_mode: BotVmMode::Browser,
                model: String::new(),
                thinking: String::new(),
                profile_id: None,
                credential_aliases: Vec::new(),
                project: None,
            },
            presence: BotPresence::Working,
        }];
        let mut takeovers = BTreeMap::new();

        record_takeover_requested(
            &mut bots,
            &mut takeovers,
            bot_id.clone(),
            "t-1".into(),
            "Solve SSO".into(),
            "http://127.0.0.1:42000/view".into(),
            "ws://127.0.0.1:42000/ws".into(),
        );
        assert!(takeovers.contains_key(&bot_id));
        assert!(matches!(
            bots[0].presence,
            BotPresence::HumanTakeover { .. }
        ));

        let cfg = bots[0].config.clone();
        upsert_bot(
            &mut bots,
            &mut takeovers,
            BotSummary {
                config: cfg,
                presence: BotPresence::Working,
            },
        );
        assert!(!takeovers.contains_key(&bot_id));
        assert!(matches!(bots[0].presence, BotPresence::Working));
        Ok(())
    }

    #[test]
    fn concurrent_turns_route_by_source_and_approvals_release_held_chunks() -> Result<(), String> {
        use mancer_protocol::{RequestSource, ToolKind};

        let agent = TurnSource::Agent {
            agent: "harn".into(),
            thread_id: "t-agent".into(),
        };
        let bot_id = BotId::new("scout").map_err(|err| err.to_string())?;
        let bot = TurnSource::Bot {
            bot_id: bot_id.clone(),
            thread_id: "t-bot".into(),
        };
        let chief = TurnSource::Chief {
            thread_id: "main".into(),
        };

        let mut thread = ThreadPane {
            default_project: Some("/tmp".into()),
            threads: Vec::new(),
            target: Some(agent.clone()),
            pending_target: None,
            chosen: true,
            keep_choice: false,
            folder: Some("/tmp".into()),
            seen: HashMap::from([(
                chief.clone(),
                SeenThread {
                    title: "Chief".into(),
                    model: "gpt".into(),
                    thinking: "low".into(),
                    folder: None,
                    lines: Vec::new(),
                },
            )]),
        };
        let mut lines = Vec::new();
        let mut tools = ToolFace::new();
        let mut tool_open = None;
        let mut open_tool = None;
        let mut agent_open = None;
        let mut runs = HashMap::new();
        let mut approvals = BTreeMap::new();
        let mut deciding = HashSet::new();

        let req_id = RequestId::new("req-bot-1").map_err(|err| err.to_string())?;
        approvals.insert(
            ApprovalKey(req_id.clone()),
            PermissionRequest {
                id: req_id.clone(),
                source: RequestSource::Bot {
                    bot_id,
                    thread_id: "t-bot".into(),
                },
                kind: ToolKind::Execute,
                title: "Run smoke suite".into(),
                command: Some("cargo test".into()),
                path: None,
                project: None,
                resource: None,
                input: String::new(),
                expires_unix: None,
                requires_human: false,
            },
        );
        deciding.insert(req_id.clone());

        {
            let mut router = TurnRouter {
                thread: &mut thread,
                preview: "Agent chat",
                model: "claude",
                thinking: "medium",
                lines: &mut lines,
                tools: &mut tools,
                tool_open: &mut tool_open,
                open_tool: &mut open_tool,
                agent_open: &mut agent_open,
                runs: &mut runs,
                approvals: &mut approvals,
                deciding: &mut deciding,
            };
            router.on_assistant_chunk(agent.clone(), "Agent reply.");
            router.on_assistant_chunk(bot.clone(), "Held until approved.");
            router.on_assistant_chunk(chief.clone(), "Chief coordination.");
            router.on_thinking_chunk(chief.clone(), "Planning.");
        }

        // Focused Agent receives live text directly; Bot and Chief stay isolated in `runs`.
        assert_eq!(lines.len(), 1);
        assert!(matches!(&lines[0], Entry::Reply(text) if text == "Agent reply."));
        assert_eq!(runs.len(), 3);

        let bot_run = runs
            .get(&bot)
            .ok_or_else(|| "missing bot run".to_string())?;
        assert!(bot_run.lines.is_empty());
        assert_eq!(bot_run.held, "Held until approved.");

        let chief_run = runs
            .get(&chief)
            .ok_or_else(|| "missing chief run".to_string())?;
        assert_eq!(chief_run.lines.len(), 2);

        // Resolving the Bot's approval clears `deciding` + `approvals` and flushes `held`.
        {
            let mut router = TurnRouter {
                thread: &mut thread,
                preview: "Agent chat",
                model: "claude",
                thinking: "medium",
                lines: &mut lines,
                tools: &mut tools,
                tool_open: &mut tool_open,
                open_tool: &mut open_tool,
                agent_open: &mut agent_open,
                runs: &mut runs,
                approvals: &mut approvals,
                deciding: &mut deciding,
            };
            router.resolve_approval(&req_id, Decision::Allow);
            router.on_turn_ended(chief.clone());
        }

        assert!(!approvals.contains_key(&ApprovalKey(req_id.clone())));
        assert!(!deciding.contains(&req_id));
        let bot_run_after = runs
            .get(&bot)
            .ok_or_else(|| "missing bot run after resolve".to_string())?;
        assert!(bot_run_after.held.is_empty());
        assert!(
            matches!(bot_run_after.lines.first(), Some(Entry::Reply(text)) if text == "Held until approved.")
        );

        // Ending Chief removes only Chief from `runs` and caches its seeded transcript in `seen`.
        assert!(!runs.contains_key(&chief));
        assert!(runs.contains_key(&agent));
        assert!(runs.contains_key(&bot));
        let chief_seen = thread
            .seen
            .get(&chief)
            .ok_or_else(|| "missing chief seen entry".to_string())?;
        assert_eq!(chief_seen.lines.len(), 2);
        Ok(())
    }
}
