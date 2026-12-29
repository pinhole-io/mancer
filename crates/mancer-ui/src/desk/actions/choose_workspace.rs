use super::*;

impl Desk {
    pub(in super::super) fn choose_new_chat(
        &mut self,
        choice: NewChatChoice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pane = Pane::Chat;
        if self.picking || self.thread_start.is_some() {
            return;
        }
        let desired = choice.to_open_target();
        let picked = target_choice(
            self.thread.target.as_ref(),
            has_conversation(&self.lines),
            &desired,
        );
        let agent = matches!(choice, NewChatChoice::Agent(_));
        match picked {
            TargetChoice::Stay => self.thread.chosen = true,
            TargetChoice::Retarget { retire } if agent => {
                self.thread_start = Some(ThreadStart::Choice { choice, retire });
                self.load_workspace_choices();
                super::super::pane::open_thread_dialog(cx.entity(), window, cx);
            }
            TargetChoice::Retarget { retire } => {
                self.thread.chosen = true;
                self.start_error.clear();
                self.picking = true;
                self.retargeting = true;
                self.retire = retire;
                self.open_target(desired, None);
            }
            TargetChoice::Fresh if agent => {
                self.thread_start = Some(ThreadStart::Choice {
                    choice,
                    retire: None,
                });
                self.load_workspace_choices();
                super::super::pane::open_thread_dialog(cx.entity(), window, cx);
            }
            TargetChoice::Fresh => {
                self.picking = true;
                self.retargeting = false;
                self.thread.keep_choice = true;
                self.open_target(desired, None);
            }
        }
    }

    pub(in super::super) fn choose_model(&mut self, model: String) {
        let Some(target) = self.thread.target.clone() else {
            return;
        };
        if self.is_target_busy(&target) {
            self.pickers_dirty = true;
            return;
        }
        self.model = model.clone();
        self.pickers_dirty = true;
        self.link.set_model(target, model);
    }

    pub(in super::super) fn choose_thinking(&mut self, level: String) {
        let Some(target) = self.thread.target.clone() else {
            return;
        };
        if self.is_target_busy(&target) {
            self.pickers_dirty = true;
            return;
        }
        self.thinking = level.clone();
        self.pickers_dirty = true;
        self.link.set_thinking(target, level);
    }

    pub(in super::super) fn choose_approval(&mut self, request_id: RequestId, decision: Decision) {
        if !self
            .approvals
            .contains_key(&ApprovalKey(request_id.clone()))
        {
            return;
        }
        if !self.deciding.insert(request_id.clone()) {
            return;
        }
        self.link.decide(request_id, decision);
    }

    pub(in super::super) fn choose_question(&mut self, request_id: RequestId, value: String) {
        let Some(request) = self.questions.get(&QuestionKey(request_id.clone())) else {
            return;
        };
        if !request.choices.iter().any(|choice| choice.value == value) {
            return;
        }
        if !self.answering.insert(request_id.clone()) {
            return;
        }
        self.link
            .answer(request_id, mancer_protocol::QuestionAnswer::Text(value));
    }

    pub(super) fn load_workspace_choices(&mut self) {
        self.workspace_error.clear();
        if self.active_folder().is_none()
            && let Some(folder) = self
                .thread
                .default_project
                .clone()
                .filter(|folder| valid_host_folder(folder))
        {
            self.thread.folder = Some(folder);
        }
        self.refresh_git();
        if let Some(folder) = self.active_folder().map(str::to_owned) {
            self.link.git_branches(folder, String::new());
        }
    }

    pub(in super::super) fn set_workspace_mode(&mut self, mode: &str) {
        self.workspace_mode = mode.to_string();
        self.workspace_error.clear();
        if mode != "folder" {
            self.load_workspace_choices();
        }
    }

    pub(in super::super) fn toggle_workspace_remote(&mut self) {
        self.workspace_remote = !self.workspace_remote;
    }

    pub(in super::super) fn select_workspace_branch(&mut self, name: String) {
        self.workspace_branch = name;
        self.workspace_error.clear();
    }

    pub(in super::super) fn toggle_workspace_repo(&mut self, key: String) {
        self.workspace_touched = true;
        let keys: Vec<String> = self
            .git
            .repos
            .iter()
            .map(|repo| repo.repo.clone())
            .collect();
        if self.workspace_repos.is_empty() && keys.len() <= 8 {
            self.workspace_repos = keys;
        }
        if let Some(index) = self.workspace_repos.iter().position(|item| item == &key) {
            self.workspace_repos.remove(index);
        } else {
            self.workspace_repos.push(key);
        }
    }

    pub(super) fn workspace_plan(&self, prompt: &str) -> mancer_protocol::WorkspacePlan {
        let base = if self.workspace_mode == "branch" {
            self.git
                .status
                .get("")
                .map(|status| status.branch.clone())
                .unwrap_or_default()
        } else {
            String::new()
        };
        let branch = if self.workspace_mode == "checkout" || self.workspace_mode == "attach" {
            self.workspace_branch.clone()
        } else {
            String::new()
        };
        mancer_protocol::WorkspacePlan {
            mode: self.workspace_mode.clone(),
            base,
            start_from_origin: self.workspace_mode == "branch" && self.workspace_remote,
            branch,
            repos: self.workspace_repos.clone(),
            prompt: prompt.to_string(),
        }
    }
}
