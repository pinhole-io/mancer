use super::tool::replace_services;
use super::*;

impl Desk {
    pub(in super::super) fn apply(&mut self, notes: Vec<Note>, cx: &mut Context<Self>) {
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
                    // The daemon sends the cause first and then a generic reply.
                    if matches!(
                        self.turn_outcomes.get(&target),
                        Some(TurnOutcome::Failed(_))
                    ) {
                        continue;
                    }
                    let message = SharedString::from(message);
                    if self.thread.target.as_ref() == Some(&target) {
                        self.push_note(message.clone());
                    } else if let Some(seen) = self.thread.seen.get_mut(&target) {
                        seen.lines.push(Entry::Note(message.clone()));
                    } else {
                        self.push_note(message.clone());
                    }
                    self.notify_turn_failed(&target, message, cx);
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
                    } else if super::super::setup::should_show(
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
}
