use super::*;

impl Desk {
    pub(super) fn sync_question_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next = self
            .questions
            .values()
            .find(|request| {
                request.choices.is_empty()
                    && super::super::bots::question_is_focused(
                        request,
                        self.thread.target.as_ref(),
                        self.thread.pending_target.as_ref(),
                    )
            })
            .map(|request| request.id.clone());
        if self.question_input_id == next {
            return;
        }
        self.question_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        self.question_input_id = next;
    }

    pub(in super::super) fn has_approval_for(&self, target: &TurnSource) -> bool {
        self.approvals
            .values()
            .any(|req| req.source.as_turn_source().as_ref() == Some(target))
    }

    pub(super) fn bot_has_untracked_active_presence(&self, target: &TurnSource) -> bool {
        let TurnSource::Bot { bot_id, .. } = target else {
            return false;
        };
        let any_tracked_bot_run = self
            .runs
            .keys()
            .any(|source| matches!(source, TurnSource::Bot { bot_id: id, .. } if id == bot_id));
        if any_tracked_bot_run {
            return false;
        }
        self.bots.iter().any(|bot| {
            &bot.config.id == bot_id && super::super::bots::bot_is_running_presence(&bot.presence)
        })
    }

    pub(in super::super) fn active_folder(&self) -> Option<&str> {
        self.thread
            .folder
            .as_deref()
            .filter(|folder| valid_host_folder(folder))
    }

    pub(in super::super) fn can_pick_folder(&self) -> bool {
        matches!(self.thread.target, Some(TurnSource::Agent { .. }))
            || (self.thread.target.is_none()
                && matches!(
                    self.thread.pending_target,
                    None | Some(OpenTarget::Agent { .. })
                ))
    }

    pub(in super::super) fn review_folder(&self) -> Option<String> {
        self.active_folder().map(str::to_owned).or_else(|| {
            self.thread
                .default_project
                .as_deref()
                .filter(|folder| valid_host_folder(folder))
                .map(str::to_owned)
        })
    }

    /// Host folder for the terminal: the active thread folder, the default
    /// project, `$HOME`, or the process working directory.
    pub(in super::super) fn terminal_folder(&self) -> Option<String> {
        self.review_folder()
            .or_else(|| {
                std::env::var("HOME")
                    .ok()
                    .filter(|folder| valid_host_folder(folder))
            })
            .or_else(|| {
                std::env::current_dir()
                    .ok()
                    .and_then(|path| path.to_str().map(str::to_owned))
                    .filter(|folder| valid_host_folder(folder))
            })
    }

    pub(in super::super) fn pulse(&mut self) {
        self.phase = self.phase.wrapping_add(1) % 3;
    }

    pub(in super::super) fn park_active_run(&mut self) {
        let Some(active) = self.thread.target.clone() else {
            return;
        };
        let Some(run) = self.runs.get_mut(&active) else {
            return;
        };
        if run.parked {
            return;
        }
        run.title = self.preview.clone();
        run.lines = std::mem::take(&mut self.lines);
        run.tools = std::mem::replace(&mut self.tools, ToolFace::new());
        run.tool_open = self.tool_open.take();
        run.open_tool = self.open_tool.take();
        run.agent_open = self.agent_open.take();
        run.parked = true;
    }

    pub(in super::super) fn restore_active_run(&mut self, target: &TurnSource) -> bool {
        if !self.runs.contains_key(target) {
            return false;
        }
        self.set_thread_target(Some(target.clone()));
        let Some(run) = self.runs.get_mut(target) else {
            return false;
        };
        self.thread.pending_target = Some(OpenTarget::from(target.clone()));
        if !run.title.is_empty() {
            self.preview = run.title.clone();
        }
        if run.parked {
            self.lines = std::mem::take(&mut run.lines);
            self.tools = std::mem::replace(&mut run.tools, ToolFace::new());
            self.tool_open = run.tool_open.take();
            self.open_tool = run.open_tool.take();
            self.agent_open = run.agent_open.take();
            run.parked = false;
        }
        self.thread.chosen = true;
        run.seeded_from_history
    }

    pub(in super::super) fn remember_view(&mut self) {
        let Some(active) = self.thread.target.clone() else {
            return;
        };
        if self.runs.contains_key(&active) {
            return;
        }
        self.thread.seen.insert(
            active.clone(),
            SeenThread {
                title: self.preview.clone(),
                model: self.model.clone(),
                thinking: self.thinking.clone(),
                folder: self.thread.folder.clone(),
                lines: capped_lines(&self.lines),
            },
        );
        while self.thread.seen.len() > 12 {
            let extra = self.thread.seen.keys().find(|key| *key != &active).cloned();
            let Some(extra) = extra else {
                break;
            };
            self.thread.seen.remove(&extra);
        }
    }

    pub(in super::super) fn pick_folder(&mut self, cx: &mut Context<Self>) {
        if self.is_current_busy() || !self.can_pick_folder() {
            return;
        }
        if has_conversation(&self.lines) {
            self.push_note("This thread keeps its folder.");
            return;
        }
        let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose a folder".into()),
        });
        cx.spawn(async move |desk, cx| {
            let chosen = match receiver.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                _ => None,
            };
            let Some(path) = chosen else {
                return;
            };
            let text = path.to_string_lossy().into_owned();
            let _ = desk.update(cx, |desk, cx| {
                desk.thread.folder = Some(text.clone());
                if let Some(TurnSource::Agent { agent, .. }) = desk.thread.target.clone() {
                    desk.open_target(
                        OpenTarget::Agent {
                            agent: Some(agent),
                            thread_id: None,
                        },
                        Some(text),
                    );
                } else {
                    desk.sync_workspace_after_target_change();
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(in super::super) fn clear_chat(&mut self) {
        let Some(target) = self.thread.target.clone() else {
            return;
        };
        if self.opening || self.is_target_busy(&target) {
            return;
        }
        self.link.clear(target);
    }

    pub(in super::super) fn submit_question(
        &mut self,
        request_id: RequestId,
        cx: &mut Context<Self>,
    ) {
        if !self
            .questions
            .contains_key(&QuestionKey(request_id.clone()))
        {
            return;
        }
        let text = self.question_input.read(cx).value().trim().to_string();
        if !mancer_protocol::valid_question_answer(&text) {
            self.push_note("Enter an answer with no control characters.");
            return;
        }
        if !self.answering.insert(request_id.clone()) {
            return;
        }
        self.link
            .answer(request_id, mancer_protocol::QuestionAnswer::Text(text));
    }

    pub(in super::super) fn cancel_question(&mut self, request_id: RequestId) {
        if !self
            .questions
            .contains_key(&QuestionKey(request_id.clone()))
        {
            return;
        }
        if !self.answering.insert(request_id.clone()) {
            return;
        }
        self.link
            .answer(request_id, mancer_protocol::QuestionAnswer::Cancel);
    }

    pub(in super::super) fn pick_dialog_folder(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose a folder".into()),
        });
        cx.spawn(async move |desk, cx| {
            let chosen = match receiver.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                _ => None,
            };
            let Some(path) = chosen else {
                return;
            };
            let text = path.to_string_lossy().into_owned();
            if !valid_host_folder(&text) {
                return;
            }
            let _ = desk.update(cx, |desk, cx| {
                desk.thread.folder = Some(text);
                desk.workspace_branch.clear();
                desk.workspace_repos.clear();
                desk.load_workspace_choices();
                cx.notify();
            });
        })
        .detach();
    }
}
