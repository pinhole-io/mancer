use super::*;

impl Desk {
    pub(in super::super) fn open_job_session(&mut self, agent_spec: &str, session_id: &str) {
        if session_id.is_empty() {
            return;
        }
        let target = open_target_from_job(agent_spec, session_id);
        self.open_target(target, None);
    }

    pub(in super::super) fn show_run(
        &mut self,
        run: mancer_protocol::JobRun,
        cx: &mut Context<Self>,
    ) {
        cx.emit(DeskEvent::CloseDialog);
        if !run.thread.is_empty() {
            self.open_job_session(&run.agent, &run.thread);
            return;
        }
        self.park_active_run();
        self.remember_view();
        self.lines.clear();
        self.tools.clear();
        self.tool_open = None;
        self.open_tool = None;
        self.agent_open = None;
        self.preview = run.name;
        self.set_thread_target(None);
        self.thread.pending_target = None;
        if !run.message.is_empty() {
            self.lines.push(Entry::User(run.message));
        }
        if !run.done {
            self.lines.push(Entry::Note("Running.".into()));
        } else if run.response.is_empty() {
            self.lines.push(Entry::Note("No response.".into()));
        } else {
            self.lines.push(Entry::Reply(run.response));
        }
    }

    pub(in super::super) fn delete_thread(&mut self, target: TurnSource) {
        if self.is_target_busy(&target) {
            return;
        }
        self.link.delete(target);
    }

    pub(in super::super) fn cancel_thread_start(&mut self) {
        self.thread_start = None;
        self.workspace_error.clear();
    }

    pub(in super::super) fn confirm_thread_open(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_folder().is_none() {
            self.workspace_error = "Choose a folder.".to_string();
            return;
        }
        if self.workspace_mode == "checkout" && self.workspace_branch.is_empty() {
            self.workspace_error = "Choose a branch.".to_string();
            return;
        }
        self.workspace_error.clear();
        self.workspace_touched = true;
        let Some(start) = self.thread_start.take() else {
            cx.emit(DeskEvent::CloseDialog);
            return;
        };
        match start {
            ThreadStart::Choice { choice, retire } => {
                let desired = choice.to_open_target();
                self.thread.chosen = true;
                self.start_error.clear();
                self.picking = true;
                self.retargeting = retire.is_some();
                self.retire = retire;
                self.thread.keep_choice = true;
                let plan = self.workspace_plan("");
                self.open_prepared(desired, None, Some(plan));
            }
            ThreadStart::Draft(text) => self.deliver_prompt(text, window, cx),
        }
        cx.emit(DeskEvent::CloseDialog);
    }

    pub(in super::super) fn show_service(&mut self, id: String) {
        if self.service.service_id.as_deref() == Some(id.as_str()) {
            self.service.service_id = None;
            self.service.service_logs.clear();
            self.trace_open = false;
            return;
        }
        self.service.service_logs.clear();
        self.trace_open = false;
        self.service.service_id = Some(id.clone());
        self.link.service_logs(id);
    }

    pub(in super::super) fn stop_service(&mut self, id: String) {
        self.link.service_stop(id);
    }

    pub(in super::super) fn restart_service(&mut self, id: String) {
        self.link.service_restart(id);
    }

    pub(in super::super) fn set_service_restart(
        &mut self,
        id: String,
        restart: mancer_protocol::ServiceRestart,
    ) {
        self.link.service_set(id, restart);
    }

    pub(in super::super) fn show_review(&mut self, id: String, cx: &mut Context<Self>) {
        if self.review.review_id.as_deref() == Some(id.as_str()) {
            self.review.review_id = None;
            self.review.review_diff.clear();
            self.review.review_error.clear();
            return;
        }
        let Some(folder) = self.review_folder() else {
            return;
        };
        self.review.review_id = Some(id.clone());
        self.review.review_diff.clear();
        self.review.review_error.clear();
        self.diff_source = DiffSource::Review;
        self.link.review_diff(folder, id);
        cx.emit(DeskEvent::OpenDiff);
    }

    pub(in super::super) fn attach_review_thread(&mut self, branch: String) {
        let Some(folder) = self.review_folder() else {
            return;
        };
        let target = OpenTarget::Agent {
            agent: self.saved_agent_names().into_iter().next(),
            thread_id: None,
        };
        self.workspace_branch = branch.clone();
        self.thread.pending_target = Some(target.clone());
        self.thread.folder = Some(folder.clone());
        self.opening = true;
        self.open_ticket = self.open_ticket.wrapping_add(1).max(1);
        self.link.open_plan(
            target,
            Some(folder),
            Some(mancer_protocol::WorkspacePlan {
                mode: "attach".to_string(),
                base: String::new(),
                start_from_origin: false,
                branch,
                repos: Vec::new(),
                prompt: String::new(),
            }),
            self.open_ticket,
        );
    }

    pub(in super::super) fn show_worktrees(&mut self, config: mancer_protocol::WorktreeConfig) {
        if !self.workspace_touched
            && (config.default_mode == "folder" || config.default_mode == "branch")
        {
            self.workspace_mode = config.default_mode.clone();
        }
        self.worktree_config = Some(config);
        self.worktree_notice.clear();
    }

    pub(in super::super) fn accept_review(&mut self, id: String) {
        let Some(folder) = self.review_folder() else {
            return;
        };
        self.link.review_accept(folder, id);
    }

    pub(in super::super) fn toss_review(&mut self, id: String) {
        let Some(folder) = self.review_folder() else {
            return;
        };
        self.link.review_toss(folder, id);
    }

    pub(in super::super) fn show_jobs(&mut self, list: JobList) {
        self.schedule.jobs = list.jobs;
        self.schedule.runs = list.runs;
    }

    pub(in super::super) fn open_runs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.schedule.job_form = None;
        open_runs_dialog(cx.entity(), window, cx);
    }

    pub(in super::super) fn run_job(&mut self, id: String) {
        self.link.run_job(id);
    }

    pub(in super::super) fn pause_job(&mut self, id: String) {
        self.link.pause_job(id);
    }

    pub(in super::super) fn resume_job(&mut self, id: String) {
        self.link.resume_job(id);
    }

    pub(in super::super) fn open_job_form(
        &mut self,
        job: Option<&JobStatus>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let previous = job.map(|job| job.id.clone()).unwrap_or_default();
        let clock = clock_from(job.map(|job| job.when.as_str()).unwrap_or("daily 08:00"));
        let catch_up = job
            .map(|job| job.catch_up.clone())
            .filter(|value| matches!(value.as_str(), "skip" | "once" | "all"))
            .unwrap_or_else(|| "once".to_string());
        let overlap = job
            .map(|job| job.overlap.clone())
            .filter(|value| matches!(value.as_str(), "skip" | "queue" | "parallel"))
            .unwrap_or_else(|| "skip".to_string());
        let rate = job
            .map(|job| job.rate.clone())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "1m".to_string());
        let agent = job
            .map(|job| job.agent.clone())
            .filter(|value| valid_job_target(value))
            .unwrap_or_else(|| "mine".to_string());
        let worktree = job.map(|job| job.worktree).unwrap_or(false);
        let default_project = self
            .active_folder()
            .map(str::to_owned)
            .or_else(|| self.thread.default_project.clone())
            .unwrap_or_default();
        let project_text = job
            .map(|job| job.project.clone())
            .unwrap_or(default_project);
        let prompt_text = job.map(|job| job.prompt.clone()).unwrap_or_default();

        self.schedule
            .job_fields
            .name
            .update(cx, |s, cx| s.set_value(previous.clone(), window, cx));
        self.schedule
            .job_fields
            .project
            .update(cx, |s, cx| s.set_value(project_text, window, cx));
        self.schedule
            .job_fields
            .prompt
            .update(cx, |s, cx| s.set_value(prompt_text, window, cx));
        if let Ok(time) = jiff::civil::Time::new(clock.hour as i8, clock.minute as i8, 0, 0) {
            self.schedule
                .job_fields
                .time
                .update(cx, |s, cx| s.set_time(time, window, cx));
        }

        self.schedule.job_form = Some(JobForm {
            previous,
            kind: clock.kind,
            hour: clock.hour,
            minute: clock.minute,
            every: clock.every,
            rate,
            catch_up,
            overlap,
            agent,
            worktree,
        });
        open_job_dialog(cx.entity(), window, cx);
        self.schedule
            .job_fields
            .name
            .focus_handle(cx)
            .focus(window, cx);
    }

    pub(in super::super) fn toggle_job_worktree(&mut self) {
        if let Some(form) = self.schedule.job_form.as_mut() {
            form.worktree = !form.worktree;
        }
    }

    pub(in super::super) fn save_job(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.schedule.job_form.clone() else {
            return;
        };
        let draft = JobSave {
            name: self
                .schedule
                .job_fields
                .name
                .read(cx)
                .value()
                .trim()
                .to_string(),
            when: when_text(&form),
            catch_up: form.catch_up,
            overlap: form.overlap,
            rate: form.rate,
            prompt: self
                .schedule
                .job_fields
                .prompt
                .read(cx)
                .value()
                .trim()
                .to_string(),
            project: self
                .schedule
                .job_fields
                .project
                .read(cx)
                .value()
                .trim()
                .to_string(),
            agent: form.agent,
            worktree: form.worktree,
            previous: form.previous,
        };
        self.link.save_job(draft);
    }

    pub(in super::super) fn remove_job(&mut self, id: String) {
        self.link.remove_job(id);
    }

    pub(in super::super) fn toggle_trace(&mut self) {
        self.trace_open = !self.trace_open;
    }
}
