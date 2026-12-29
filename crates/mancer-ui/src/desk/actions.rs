//! Desk actions for prompts, menus, targets, and side lists.

use std::collections::BTreeMap;

use gpui::{AppContext as _, Context, Entity, Focusable as _, ScrollHandle, Window};
use gpui_kit::component::IndexPath;
use gpui_kit::component::combobox::ComboboxState;
use gpui_kit::component::diff::DiffState;
use gpui_kit::component::input::{InlineToken, InputEvent, InputState, TextareaState};
use gpui_kit::component::message_scroller::MessageScrollerState;
use gpui_kit::component::searchable_list::SearchableVec;
use mancer_protocol::{
    AgentConfig, BotId, BotSummary, Decision, JobList, JobSave, JobStatus, OpenTarget, PromptRule,
    RequestId, RuleApply, ThreadRow, TurnSource, valid_host_folder, valid_job_target,
};

use crate::mention::{active_mention, active_slash, command_matches, step_index};
use crate::session::Link;
use crate::workspace::{CodeEditor, FileTree, TerminalView};

use super::bot_builder::{BotBuilderFields, BotBuilderPane};
use super::schedule::{clock_from, open_job_dialog, open_runs_dialog, when_text};
use super::settings::Pane;
use super::settings::RulePane;
use super::settings::Section;
use super::transcript::{ToolFace, clip_preview, has_conversation};
use super::*;

impl Desk {
    pub(super) fn build_for_window(
        link: Link,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let composer = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 8)
                .submit_on_enter(true)
                .placeholder("Message...")
        });
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search threads"));
        let model_combo = cx.new(|cx| {
            ComboboxState::new(SearchableVec::new(Vec::new()), vec![], window, cx).searchable(true)
        });
        let thinking_combo = cx.new(|cx| {
            ComboboxState::new(
                string_choice_vec(&pane::shown_levels(&[])),
                vec![],
                window,
                cx,
            )
            .searchable(true)
        });
        let job_fields = JobFields {
            name: cx.new(|cx| InputState::new(window, cx).placeholder("name")),
            project: cx.new(|cx| InputState::new(window, cx).placeholder("project")),
            prompt: cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(3, 8)
                    .placeholder("prompt")
            }),
            time: cx.new(|cx| TimeFieldState::new(window, cx)),
        };
        let bot_fields = BotBuilderFields {
            id: cx.new(|cx| InputState::new(window, cx).placeholder("bot-id (a-z, 0-9, -)")),
            name: cx.new(|cx| InputState::new(window, cx).placeholder("Display name")),
            role_prompt: cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(4, 10)
                    .placeholder("Role instructions (Enter for newline)")
            }),
            profile_id: cx
                .new(|cx| InputState::new(window, cx).placeholder("profile id (optional)")),
            credential_aliases: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("credential aliases, comma-separated (optional)")
            }),
            project: cx
                .new(|cx| InputState::new(window, cx).placeholder("/abs/host/project (optional)")),
            model_combo: cx.new(|cx| {
                ComboboxState::new(
                    choice_vec(bot_builder::filtered_model_choices(&[], "", "")),
                    vec![IndexPath::default()],
                    window,
                    cx,
                )
                .searchable(true)
            }),
            thinking_combo: cx.new(|cx| {
                ComboboxState::new(
                    choice_vec(bot_builder::thinking_choices(&[], "")),
                    vec![IndexPath::default()],
                    window,
                    cx,
                )
            }),
        };
        Self::new(
            composer,
            search,
            model_combo,
            thinking_combo,
            job_fields,
            bot_fields,
            link,
            window,
            cx,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        composer: Entity<TextareaState>,
        search: Entity<InputState>,
        model_combo: Entity<ComboboxState<SearchableVec<ChoiceItem>>>,
        thinking_combo: Entity<ComboboxState<SearchableVec<ChoiceItem>>>,
        job_fields: JobFields,
        bot_fields: BotBuilderFields,
        link: Link,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor = cx.new(CodeEditor::new);
        let terminal = cx.new(TerminalView::new);
        let scroller = cx.new(|cx| MessageScrollerState::new(0, cx));
        let diff_state = cx.new(|cx| DiffState::new(Vec::new(), cx));
        let tree = FileTree::new(cx);
        let build_combo = cx.new(|cx| {
            ComboboxState::new(SearchableVec::new(Vec::new()), vec![], window, cx).searchable(true)
        });
        let model_query = cx.new(|cx| InputState::new(window, cx).placeholder("Search models"));
        let question_input = cx.new(|cx| InputState::new(window, cx).placeholder("Your answer"));
        let openai_key = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("OpenAI API key")
        });
        let gateway_url =
            cx.new(|cx| InputState::new(window, cx).placeholder("https://gateway.example"));
        let gateway_key = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("Gateway key")
        });
        cx.subscribe(&model_query, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        Self {
            composer,
            search,
            model_query,
            model_combo,
            thinking_combo,
            build_combo,
            build_model: String::new(),
            schedule: SchedulePane {
                job_fields,
                job_form: None,
                jobs: Vec::new(),
                runs: Vec::new(),
            },
            link,
            scroller,
            reply_views: HashMap::new(),
            scroller_target: None,
            scroller_sigs: Vec::new(),
            preview: "New thread".to_string(),
            thread: ThreadPane {
                default_project: None,
                threads: Vec::new(),
                target: None,
                pending_target: None,
                chosen: false,
                keep_choice: false,
                folder: None,
                seen: HashMap::new(),
            },
            picking: false,
            retargeting: false,
            queued: None,
            retire: None,
            quiet_delete: None,
            start_error: String::new(),
            roster: Vec::new(),
            drafts: Vec::new(),
            drafts_dirty: false,
            saving_agents: false,
            draft_seq: 0,
            open_ticket: 0,
            settings_error: String::new(),
            settings_from_cli: false,
            expect_roster: false,
            bots: Vec::new(),
            takeovers: BTreeMap::new(),
            live_views: BTreeMap::new(),
            bot_builder: BotBuilderPane::new(bot_fields),
            filter: String::new(),
            model: String::new(),
            thinking: String::new(),
            models: Vec::new(),
            levels: Vec::new(),
            catalog_levels: BTreeMap::new(),
            pickers_dirty: true,
            paths: Vec::new(),
            service: ServicePane {
                services: Vec::new(),
                service_id: None,
                service_logs: String::new(),
            },
            review: ReviewPane {
                reviews: Vec::new(),
                review_id: None,
                review_diff: String::new(),
                review_error: String::new(),
                diff_state,
                diff_synced_sig: 0,
                diff_parse_error: None,
            },
            trace_open: false,
            path_query: None,
            mention: None,
            slash: None,
            suggest_index: 0,
            suggest_rows: 0,
            suggest_shift: 0.0,
            suggest_motion: String::new(),
            suggest_at: std::time::Instant::now(),
            suggest_dismissed: None,
            suggest_scroll: ScrollHandle::new(),
            commands: HashMap::new(),
            plans: HashMap::new(),
            usages: HashMap::new(),
            plan_view: None,
            lines: Vec::new(),
            lua_issues: Vec::new(),
            tools: ToolFace::new(),
            tool_open: None,
            open_tool: None,
            agent_open: None,
            thinking_open: HashSet::new(),
            approvals: BTreeMap::new(),
            deciding: HashSet::new(),
            questions: BTreeMap::new(),
            answering: HashSet::new(),
            question_input,
            question_input_id: None,
            runs: HashMap::new(),
            turn_outcomes: HashMap::new(),
            window_active: window.is_window_active(),
            opening: false,
            phase: 0,
            section: if std::env::var_os("MANCER_STYLEGUIDE").is_some() {
                Section::Style
            } else {
                Section::Appearance
            },
            features: mancer_protocol::FeatureFlags::default(),
            ask_mode: mancer_protocol::AskMode::Everything,
            rule_pane: RulePane::new(window, cx),
            thread_start: None,
            workspace_error: String::new(),
            workspace_mode: "folder".to_string(),
            workspace_remote: false,
            workspace_branch: String::new(),
            workspace_repos: Vec::new(),
            workspace_touched: false,
            worktree_config: None,
            worktree_notice: String::new(),
            pane: if std::env::var_os("MANCER_STYLEGUIDE").is_some() {
                Pane::Settings
            } else {
                Pane::Chat
            },
            setup_open: false,
            setup_focus: cx.focus_handle(),
            lightbox_image: None,
            lightbox_focus: cx.focus_handle(),
            link_choice: None,
            link_choice_focus: cx.focus_handle(),
            setup_checked: crate::prefs::current().setup_done,
            setup_saving: false,
            setup_advance_agents: false,
            setup_forced: false,
            setup_step: super::setup::SetupStep::Welcome,
            setup_error: String::new(),
            key_present: false,
            key_choice: "openai".to_string(),
            openai_key,
            gateway_url,
            gateway_key,
            code_open: false,
            terminal_open: false,
            git_open: false,
            surface_open: false,
            diff_source: DiffSource::Review,
            git: GitState::new(window, cx),
            tree,
            editor,
            terminal,
            voice: voice::VoiceState::Idle,
            voice_devices: Vec::new(),
            voice_devices_loading: false,
            voice_devices_task: None,
            voice_task: None,
            guide: None,
        }
    }

    pub(super) fn open_image_lightbox(&mut self, url: String, cx: &mut Context<Self>) {
        if let Some(clean) = super::transcript::safe_image_lightbox_url(&url) {
            self.lightbox_image = Some(clean);
            cx.notify();
        }
    }

    pub(super) fn close_image_lightbox(&mut self, cx: &mut Context<Self>) {
        if self.lightbox_image.take().is_some() {
            cx.notify();
        }
    }

    /// Ask where to open a clicked `http` or `https` link.
    pub(super) fn offer_link_choice(
        &mut self,
        url: String,
        position: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(clean) = crate::session::safe_browser_url(&url) else {
            return;
        };
        self.link_choice = Some(super::LinkChoice {
            url: clean,
            position,
        });
        cx.notify();
    }

    pub(super) fn close_link_choice(&mut self, cx: &mut Context<Self>) {
        if self.link_choice.take().is_some() {
            cx.notify();
        }
    }

    /// Open the pending link in the built-in browser tab.
    pub(super) fn open_link_in_preview(&mut self, cx: &mut Context<Self>) {
        let Some(choice) = self.link_choice.take() else {
            return;
        };
        cx.emit(super::DeskEvent::OpenPreview(choice.url));
        cx.notify();
    }

    /// Open the pending link in the user default browser.
    pub(super) fn open_link_in_default_browser(&mut self, cx: &mut Context<Self>) {
        let Some(choice) = self.link_choice.take() else {
            return;
        };
        cx.open_url(&choice.url);
        cx.notify();
    }

    pub(super) fn sync_ui_states(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pickers_dirty {
            self.pickers_dirty = false;
            if !self.levels.is_empty()
                && !self.thinking.is_empty()
                && !self.levels.iter().any(|level| level == &self.thinking)
            {
                self.thinking = self.levels[0].clone();
            }
            let agent = matches!(self.thread.target, Some(TurnSource::Agent { .. }));
            let allowed = pane::models_for_picker(
                &self.models,
                &crate::prefs::current().picker_models,
                agent,
            );
            let models =
                pane::menu_models(&self.model, &allowed, &self.catalog_levels, &self.thinking);
            let current_model = self.model.clone();
            self.model_combo.update(cx, |combo, cx| {
                combo.set_items(string_choice_vec(&models), window, cx);
                if current_model.is_empty() || !models.iter().any(|model| model == &current_model) {
                    combo.set_selected_values(&[], window, cx);
                } else {
                    combo.set_selected_values(&[current_model], window, cx);
                }
            });

            let levels = pane::shown_levels(&self.levels);
            let current_thinking = self.thinking.clone();
            self.thinking_combo.update(cx, |combo, cx| {
                combo.set_items(string_choice_vec(&levels), window, cx);
                if current_thinking.is_empty()
                    || !levels.iter().any(|level| level == &current_thinking)
                {
                    combo.set_selected_values(&[], window, cx);
                } else {
                    combo.set_selected_values(&[current_thinking], window, cx);
                }
            });

            let build_selected = if self.build_model.is_empty() {
                self.model.clone()
            } else {
                self.build_model.clone()
            };
            let build_names = pane::menu_models(
                &build_selected,
                &allowed,
                &self.catalog_levels,
                &self.thinking,
            );
            self.build_combo.update(cx, |combo, cx| {
                combo.set_items(string_choice_vec(&build_names), window, cx);
                if build_selected.is_empty()
                    || !build_names.iter().any(|model| model == &build_selected)
                {
                    combo.set_selected_values(&[], window, cx);
                } else {
                    combo.set_selected_values(&[build_selected], window, cx);
                }
            });
        }
        if self.drafts_dirty {
            self.drafts_dirty = false;
            let roster = self.roster.clone();
            self.fill_drafts(&roster, window, cx);
        }
        self.sync_bot_builder_states(window, cx);
        self.sync_question_input(window, cx);
    }

    fn sync_question_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next = self
            .questions
            .values()
            .find(|request| {
                request.choices.is_empty()
                    && super::bots::question_is_focused(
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

    pub(super) fn has_approval_for(&self, target: &TurnSource) -> bool {
        self.approvals
            .values()
            .any(|req| req.source.as_turn_source().as_ref() == Some(target))
    }

    fn bot_has_untracked_active_presence(&self, target: &TurnSource) -> bool {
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
            &bot.config.id == bot_id && super::bots::bot_is_running_presence(&bot.presence)
        })
    }

    pub(super) fn is_target_running(&self, target: &TurnSource) -> bool {
        (self.runs.contains_key(target) || self.bot_has_untracked_active_presence(target))
            && !self.has_approval_for(target)
    }

    pub(super) fn is_target_busy(&self, target: &TurnSource) -> bool {
        self.runs.contains_key(target)
            || self.bot_has_untracked_active_presence(target)
            || self.has_approval_for(target)
    }

    pub(super) fn is_current_running(&self) -> bool {
        self.thread
            .target
            .as_ref()
            .is_some_and(|target| self.is_target_running(target))
    }

    pub(super) fn is_current_busy(&self) -> bool {
        self.opening
            || self.queued.is_some()
            || self
                .thread
                .target
                .as_ref()
                .is_some_and(|target| self.is_target_busy(target))
    }

    pub(super) fn thinking(&self) -> bool {
        self.thread
            .target
            .as_ref()
            .is_some_and(|target| self.is_target_running(target))
    }

    pub(super) fn generating(&self) -> bool {
        self.runs
            .keys()
            .any(|target| !self.has_approval_for(target))
            || self
                .bots
                .iter()
                .any(|bot| super::bots::bot_is_running_presence(&bot.presence))
    }

    pub(super) fn chief_running_phase(&self) -> Option<u8> {
        self.runs
            .keys()
            .any(|target| {
                matches!(target, TurnSource::Chief { .. }) && !self.has_approval_for(target)
            })
            .then_some(self.phase)
    }

    pub(super) fn active_folder(&self) -> Option<&str> {
        self.thread
            .folder
            .as_deref()
            .filter(|folder| valid_host_folder(folder))
    }

    pub(super) fn can_pick_folder(&self) -> bool {
        matches!(self.thread.target, Some(TurnSource::Agent { .. }))
            || (self.thread.target.is_none()
                && matches!(
                    self.thread.pending_target,
                    None | Some(OpenTarget::Agent { .. })
                ))
    }

    pub(super) fn review_folder(&self) -> Option<String> {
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
    pub(super) fn terminal_folder(&self) -> Option<String> {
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

    pub(super) fn pulse(&mut self) {
        self.phase = self.phase.wrapping_add(1) % 3;
    }

    fn current_open_target(&self) -> OpenTarget {
        if let Some(target) = &self.thread.target {
            return OpenTarget::from(target.clone());
        }
        if let Some(pending) = &self.thread.pending_target {
            return pending.clone();
        }
        OpenTarget::Agent {
            agent: self.saved_agent_names().into_iter().next(),
            thread_id: None,
        }
    }

    pub(super) fn send_prompt(
        &mut self,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_current_busy() || self.voice.is_active() {
            return;
        }
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        let text = text.to_string();
        let opens_agent = (self.thread.target.is_none() || self.retargeting) && !self.opening;
        if opens_agent && matches!(self.current_open_target(), OpenTarget::Agent { .. }) {
            if self.thread_start.is_none() {
                self.thread_start = Some(ThreadStart::Draft(text));
                self.load_workspace_choices();
                super::pane::open_thread_dialog(cx.entity(), window, cx);
            }
            cx.notify();
            return;
        }
        self.composer
            .update(cx, |composer, cx| composer.set_value("", window, cx));
        self.mention = None;
        self.slash = None;
        self.suggest_index = 0;
        self.suggest_dismissed = None;
        self.path_query = None;
        self.paths.clear();
        self.lines.push(Entry::User(text.clone()));
        self.thread.chosen = true;
        if self.preview == "New thread" {
            self.preview = clip_preview(&text);
            if let Some(active) = &self.thread.target
                && let Some(row) = self
                    .thread
                    .threads
                    .iter_mut()
                    .find(|row| &row.target == active)
            {
                row.title = self.preview.clone();
            }
        }
        self.trim_lines();
        if let Some(target) = self.thread.target.clone()
            && !self.retargeting
        {
            self.begin_prompt(target, text);
            cx.notify();
            return;
        }
        let open_target = self.current_open_target();
        if !self.opening {
            let folder = resolve_folder_for_open(
                &open_target,
                None,
                self.thread.folder.as_deref(),
                self.thread.default_project.as_deref(),
                &self.thread.threads,
                &self.thread.seen,
                &self.bots,
            );
            self.thread.pending_target = Some(open_target.clone());
            self.thread.folder = folder.clone();
            self.opening = true;
            self.open_ticket = self.open_ticket.wrapping_add(1).max(1);
            let plan = self.workspace_plan(&text);
            self.link
                .open_plan(open_target.clone(), folder, Some(plan), self.open_ticket);
        }
        self.queued = Some(HeldPrompt {
            target: self.thread.target.clone(),
            ticket: self.open_ticket,
            text,
        });
        cx.notify();
    }

    fn begin_prompt(&mut self, target: TurnSource, text: String) {
        self.start_run(&target);
        self.link.prompt(target, text);
    }

    pub(super) fn retry_from(&mut self, line_index: usize, cx: &mut Context<Self>) {
        if self.is_current_busy() {
            return;
        }
        let Some(target) = self.thread.target.clone() else {
            return;
        };
        if !matches!(target, TurnSource::Chief { .. } | TurnSource::Bot { .. }) {
            return;
        }
        let Some((user_line_index, text, resume_user)) = retry_target(&self.lines, line_index)
        else {
            return;
        };
        self.lines.truncate(user_line_index);
        self.reply_views.retain(|idx, _| *idx < user_line_index);
        self.thinking_open.retain(|idx| *idx < user_line_index);
        self.tools.clear();
        self.tool_open = self.tool_open.filter(|idx| *idx < user_line_index);
        self.agent_open = self
            .agent_open
            .take()
            .filter(|(idx, _)| *idx < user_line_index);
        self.open_tool = None;
        self.start_error.clear();
        self.lines.push(Entry::User(text.clone()));
        self.thread.chosen = true;
        self.trim_lines();
        self.start_run(&target);
        self.link.prompt_from(target, text, Some(resume_user));
        cx.notify();
    }

    fn start_run(&mut self, target: &TurnSource) {
        self.turn_outcomes.remove(target);
        if self.runs.len() < MAX_CONCURRENT_RUNS || self.runs.contains_key(target) {
            self.runs.insert(
                target.clone(),
                ActiveRun {
                    title: self.preview.clone(),
                    lines: Vec::new(),
                    tools: ToolFace::new(),
                    held: String::new(),
                    tool_open: None,
                    open_tool: None,
                    agent_open: None,
                    parked: false,
                    seeded_from_history: true,
                    received_chunk: true,
                },
            );
        }
        self.phase = 0;
    }

    pub(super) fn set_thread_target(&mut self, next: Option<TurnSource>) {
        if self.thread.target != next {
            self.build_model.clear();
            self.pickers_dirty = true;
        }
        self.thread.target = next;
    }

    pub(super) fn build_plan(&mut self, cx: &mut Context<Self>) {
        if self.is_current_busy() {
            return;
        }
        let Some(target) = self.thread.target.clone() else {
            return;
        };
        let Some(plan) = self.plans.get(&target).cloned() else {
            return;
        };
        if plan.body.is_empty() && plan.steps.is_empty() {
            return;
        }
        let text = super::dock::build_prompt(&plan);
        let chosen = if self.build_model.is_empty() || self.build_model == self.model {
            String::new()
        } else {
            let chosen = self.build_model.clone();
            self.model = chosen.clone();
            self.pickers_dirty = true;
            chosen
        };
        self.lines.push(Entry::User(text.clone()));
        self.thread.chosen = true;
        if self.preview == "New thread" {
            self.preview = clip_preview(&text);
            if let Some(row) = self
                .thread
                .threads
                .iter_mut()
                .find(|row| row.target == target)
            {
                row.title = self.preview.clone();
            }
        }
        self.trim_lines();
        self.start_run(&target);
        self.link.build(target, chosen, text);
        cx.emit(DeskEvent::ShowChat);
        cx.notify();
    }

    pub(super) fn cancel_current_turn(&mut self) {
        let Some(target) = self.thread.target.clone() else {
            return;
        };
        if self.runs.contains_key(&target) || self.bot_has_untracked_active_presence(&target) {
            self.turn_outcomes
                .insert(target.clone(), TurnOutcome::Cancelled);
            self.link.cancel(target);
        }
    }

    pub(super) fn after_open(&mut self, ticket: u64) {
        if let Some(queued) = self.queued.as_mut()
            && queued.target.is_none()
            && queued.ticket == ticket
        {
            queued.target = self.thread.target.clone();
        }
        self.flush_queued();
    }

    fn flush_queued(&mut self) {
        if self.opening {
            return;
        }
        let Some(active) = self.thread.target.clone() else {
            return;
        };
        if self.is_target_busy(&active) {
            return;
        }
        let matches = self
            .queued
            .as_ref()
            .is_some_and(|queued| queued.target.as_ref() == Some(&active));
        if !matches {
            return;
        }
        if let Some(queued) = self.queued.take() {
            self.begin_prompt(active, queued.text);
        }
    }

    pub(super) fn on_draft(&mut self, text: &str, cursor: usize, cx: &mut Context<Self>) {
        let slash = active_slash(text, cursor);
        let mention = if slash.is_some() {
            None
        } else {
            active_mention(text, cursor)
        };
        let next = slash.clone().or(mention.clone());
        if self.suggest_dismissed.is_some() && self.suggest_dismissed == next {
            self.slash = None;
            self.mention = None;
            cx.notify();
            return;
        }
        self.suggest_dismissed = None;
        let prev = self.slash.clone().or(self.mention.clone());
        let prev_key = prev.as_ref().map(|item| (item.start, item.query.clone()));
        let next_key = next.as_ref().map(|item| (item.start, item.query.clone()));
        if prev_key != next_key {
            self.suggest_index = 0;
        }
        self.slash = slash;
        let query = mention.as_ref().map(|item| item.query.clone());
        self.mention = mention;
        if query == self.path_query {
            cx.notify();
            return;
        }
        self.path_query = query.clone();
        self.paths.clear();
        if let (Some(folder), Some(query)) = (self.active_folder().map(str::to_owned), query) {
            self.link.paths(folder, query);
        }
        cx.notify();
    }

    pub(super) fn add_context(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_folder().is_none() {
            return;
        }
        self.insert_mark("@", window, cx);
    }

    pub(super) fn insert_slash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.insert_mark("/", window, cx);
    }

    pub(super) fn insert_mark(&mut self, mark: &str, window: &mut Window, cx: &mut Context<Self>) {
        let mark = mark.to_string();
        self.composer.update(cx, |composer, cx| {
            composer.insert(&mark, window, cx);
            composer.focus(window, cx);
        });
    }

    pub(super) fn refresh_voice_devices(&mut self, cx: &mut Context<Self>) {
        if self.voice_devices_loading {
            return;
        }
        self.voice_devices_loading = true;
        let background = cx.background_executor().clone();
        self.voice_devices_task = Some(cx.spawn(async move |desk, cx| {
            let devices = background
                .spawn(async { skald::list_input_devices() })
                .await;
            let _ = desk.update(cx, |desk, cx| {
                desk.voice_devices = devices;
                desk.voice_devices_loading = false;
                desk.voice_devices_task = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn toggle_voice(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match std::mem::replace(&mut self.voice, voice::VoiceState::Idle) {
            voice::VoiceState::Idle => {
                let device = voice::selected_device_name(&crate::prefs::current().voice_device);
                match skald::VoiceCapture::start(device) {
                    Ok(capture) => {
                        self.voice = voice::VoiceState::Recording(capture);
                        cx.notify();
                    }
                    Err(error) => {
                        self.push_note(voice::capture_error_message(&error));
                        cx.notify();
                    }
                }
            }
            voice::VoiceState::Recording(capture) => {
                self.voice = voice::VoiceState::Transcribing;
                let desk = cx.weak_entity();
                let background = cx.background_executor().clone();
                self.voice_task = Some(window.spawn(cx, async move |async_cx| {
                    let outcome = background
                        .spawn(async move { voice::stop_and_transcribe(capture) })
                        .await;
                    let _ = async_cx.update(|window, cx| {
                        let _ = desk.update(cx, |desk, cx| {
                            desk.finish_voice(outcome, window, cx);
                        });
                    });
                }));
                cx.notify();
            }
            voice::VoiceState::Transcribing => {
                self.voice = voice::VoiceState::Transcribing;
            }
        }
    }

    fn finish_voice(
        &mut self,
        outcome: Result<voice::VoiceResult, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.voice = voice::VoiceState::Idle;
        self.voice_task = None;
        match outcome {
            Ok(result) => {
                if result.text.is_empty() {
                    self.push_note("No speech was transcribed.");
                } else {
                    self.insert_transcript(&result.text, window, cx);
                    if result.truncated {
                        self.push_note(
                            "Voice recording reached the maximum length and was truncated.",
                        );
                    }
                }
            }
            Err(message) => {
                self.push_note(message);
            }
        }
        cx.notify();
    }

    pub(super) fn insert_transcript(
        &mut self,
        transcript: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let existing = self.composer.read(cx).value().to_string();
        let insertion = voice::transcript_insertion(&existing, transcript);
        if insertion.is_empty() {
            return;
        }
        self.composer.update(cx, |composer, cx| {
            let end = composer.text().len();
            composer.set_selected_range(end..end, cx);
            composer.insert(&insertion, window, cx);
            composer.focus(window, cx);
        });
    }

    pub(super) fn send_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).value().to_string();
        self.send_prompt(text, window, cx);
    }

    pub(super) fn on_suggest_key(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.composer.read(cx).focus_handle(cx).is_focused(window) {
            return false;
        }
        if self.suggestion_count() == 0 {
            return false;
        }
        match key {
            "up" => {
                self.step_suggestion(-1);
                cx.notify();
                true
            }
            "down" => {
                self.step_suggestion(1);
                cx.notify();
                true
            }
            "enter" => {
                self.accept_suggestion(window, cx);
                true
            }
            "escape" => {
                self.dismiss_suggestion(cx);
                true
            }
            _ => false,
        }
    }

    pub(super) fn hover_suggestion(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.suggest_index == index {
            return;
        }
        self.suggest_index = index;
        cx.notify();
    }

    fn step_suggestion(&mut self, delta: isize) {
        let count = self.suggestion_count();
        self.suggest_index = step_index(self.suggest_index, count, delta);
    }

    fn accept_suggestion(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clamp_suggestion();
        if self.slash.is_some() {
            let Some(name) = self
                .filtered_commands()
                .get(self.suggest_index)
                .map(|command| command.name.clone())
            else {
                return;
            };
            self.pick_command(name, window, cx);
            return;
        }
        if self.mention.is_some() {
            let Some(path) = self.paths.get(self.suggest_index).cloned() else {
                return;
            };
            self.pick_path(path, window, cx);
        }
    }

    fn dismiss_suggestion(&mut self, cx: &mut Context<Self>) {
        self.suggest_dismissed = self.slash.clone().or(self.mention.clone());
        self.slash = None;
        self.mention = None;
        self.suggest_index = 0;
        cx.notify();
    }

    pub(super) fn clamp_suggestion(&mut self) {
        let count = self.suggestion_count();
        if self.suggest_index >= count {
            self.suggest_index = count.saturating_sub(1);
        }
    }

    pub(super) fn suggestion_count(&self) -> usize {
        if self.slash.is_some() {
            self.filtered_commands().len()
        } else if self.mention.is_some() {
            self.paths.len()
        } else {
            0
        }
    }

    pub(super) fn filtered_commands(&self) -> Vec<mancer_protocol::SlashCommand> {
        let Some(query) = self.slash.as_ref().map(|item| item.query.as_str()) else {
            return Vec::new();
        };
        let Some(stored) = self
            .thread
            .target
            .as_ref()
            .and_then(|target| self.commands.get(target))
        else {
            return Vec::new();
        };
        stored
            .iter()
            .filter(|command| command_matches(&command.name, query))
            .cloned()
            .collect()
    }

    pub(super) fn pick_command(
        &mut self,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(slash) = self.slash.take() else {
            return;
        };
        self.suggest_index = 0;
        self.suggest_dismissed = None;
        self.composer.update(cx, |composer, cx| {
            let token = InlineToken::new(name.clone(), format!("/{name}"));
            let _ = composer.replace_range_with_token(slash.start..slash.end, token, window, cx);
            composer.insert(" ", window, cx);
            composer.focus(window, cx);
        });
    }

    pub(super) fn pick_path(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mention) = self.mention.take() else {
            return;
        };
        self.suggest_index = 0;
        self.suggest_dismissed = None;
        self.path_query = None;
        self.paths.clear();
        self.composer.update(cx, |composer, cx| {
            let token = InlineToken::new(path.clone(), format!("@{path}"));
            let _ =
                composer.replace_range_with_token(mention.start..mention.end, token, window, cx);
            composer.insert(" ", window, cx);
            composer.focus(window, cx);
        });
    }

    pub(super) fn open_job_session(&mut self, agent_spec: &str, session_id: &str) {
        if session_id.is_empty() {
            return;
        }
        let target = open_target_from_job(agent_spec, session_id);
        self.open_target(target, None);
    }

    pub(super) fn show_run(&mut self, run: mancer_protocol::JobRun, cx: &mut Context<Self>) {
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

    pub(super) fn open_target(&mut self, target: OpenTarget, explicit_folder: Option<String>) {
        let resolved_folder = resolve_folder_for_open(
            &target,
            explicit_folder.as_deref(),
            self.thread.folder.as_deref(),
            self.thread.default_project.as_deref(),
            &self.thread.threads,
            &self.thread.seen,
            &self.bots,
        );
        let matched_source = match_turn_source(&target, &self.runs);
        if let Some(turn_source) = &matched_source
            && self.thread.target.as_ref() == Some(turn_source)
            && !self.opening
        {
            self.pane = Pane::Chat;
            return;
        }

        self.park_active_run();
        self.remember_view();
        self.pane = Pane::Chat;
        self.thread.folder = resolved_folder.clone();
        self.thread.pending_target = Some(target.clone());

        if let Some(turn_source) = matched_source
            && self.runs.contains_key(&turn_source)
        {
            let seeded = self.restore_active_run(&turn_source);
            self.pickers_dirty = true;
            self.sync_workspace_after_target_change();
            if seeded {
                self.open_ticket = self.open_ticket.wrapping_add(1).max(1);
                self.opening = false;
                return;
            }
        } else {
            self.show_known_target(&target);
            self.pickers_dirty = true;
            self.sync_workspace_after_target_change();
        }

        self.opening = true;
        self.open_ticket = self.open_ticket.wrapping_add(1).max(1);
        self.link.open(target, resolved_folder, self.open_ticket);
    }

    fn open_prepared(
        &mut self,
        target: OpenTarget,
        explicit_folder: Option<String>,
        plan: Option<mancer_protocol::WorkspacePlan>,
    ) {
        let resolved_folder = resolve_folder_for_open(
            &target,
            explicit_folder.as_deref(),
            self.thread.folder.as_deref(),
            self.thread.default_project.as_deref(),
            &self.thread.threads,
            &self.thread.seen,
            &self.bots,
        );
        self.park_active_run();
        self.remember_view();
        self.pane = Pane::Chat;
        self.thread.folder = resolved_folder.clone();
        self.thread.pending_target = Some(target.clone());
        self.show_known_target(&target);
        self.pickers_dirty = true;
        self.sync_workspace_after_target_change();
        self.opening = true;
        self.open_ticket = self.open_ticket.wrapping_add(1).max(1);
        self.link
            .open_plan(target, resolved_folder, plan, self.open_ticket);
    }

    pub(super) fn park_active_run(&mut self) {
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

    pub(super) fn restore_active_run(&mut self, target: &TurnSource) -> bool {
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

    pub(super) fn remember_view(&mut self) {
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

    fn show_known_target(&mut self, target: &OpenTarget) {
        let exact = exact_turn_source(target);
        self.tools.clear();
        self.tool_open = None;
        self.open_tool = None;
        self.agent_open = None;
        self.thread.chosen = true;

        let Some(turn_source) = exact else {
            self.set_thread_target(None);
            self.lines.clear();
            self.preview = match target {
                OpenTarget::Chief { .. } => "Chief".to_string(),
                OpenTarget::Bot { bot_id, .. } => self
                    .bots
                    .iter()
                    .find(|bot| bot.config.id == *bot_id)
                    .map(|bot| {
                        if bot.config.name.is_empty() {
                            format!("bot:{bot_id}")
                        } else {
                            bot.config.name.clone()
                        }
                    })
                    .unwrap_or_else(|| format!("bot:{bot_id}")),
                OpenTarget::Agent { .. } => "New thread".to_string(),
            };
            return;
        };

        self.set_thread_target(Some(turn_source.clone()));
        if let Some(seen) = self.thread.seen.get(&turn_source) {
            self.preview = seen.title.clone();
            self.model = seen.model.clone();
            self.thinking = seen.thinking.clone();
            self.thread.folder = seen.folder.clone();
            self.lines = seen.lines.clone();
            self.pickers_dirty = true;
            return;
        }
        if let Some(row) = self
            .thread
            .threads
            .iter()
            .find(|row| row.target == turn_source)
        {
            self.preview = row.title.clone();
            if let Some(folder) = &row.folder
                && !folder.is_empty()
            {
                self.thread.folder = Some(folder.clone());
            }
        } else {
            self.preview = "New thread".to_string();
        }
        self.lines.clear();
    }

    pub(super) fn pick_folder(&mut self, cx: &mut Context<Self>) {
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

    pub(super) fn clear_chat(&mut self) {
        let Some(target) = self.thread.target.clone() else {
            return;
        };
        if self.opening || self.is_target_busy(&target) {
            return;
        }
        self.link.clear(target);
    }

    pub(super) fn delete_thread(&mut self, target: TurnSource) {
        if self.is_target_busy(&target) {
            return;
        }
        self.link.delete(target);
    }

    pub(super) fn choose_new_chat(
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
                super::pane::open_thread_dialog(cx.entity(), window, cx);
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
                super::pane::open_thread_dialog(cx.entity(), window, cx);
            }
            TargetChoice::Fresh => {
                self.picking = true;
                self.retargeting = false;
                self.thread.keep_choice = true;
                self.open_target(desired, None);
            }
        }
    }

    pub(super) fn cancel_thread_start(&mut self) {
        self.thread_start = None;
        self.workspace_error.clear();
    }

    pub(super) fn confirm_thread_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    fn deliver_prompt(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.composer
            .update(cx, |composer, cx| composer.set_value("", window, cx));
        self.mention = None;
        self.slash = None;
        self.suggest_index = 0;
        self.suggest_dismissed = None;
        self.path_query = None;
        self.paths.clear();
        self.lines.push(Entry::User(text.clone()));
        self.thread.chosen = true;
        if self.preview == "New thread" {
            self.preview = clip_preview(&text);
        }
        self.trim_lines();
        let open_target = self.current_open_target();
        if !self.opening {
            let folder = resolve_folder_for_open(
                &open_target,
                None,
                self.thread.folder.as_deref(),
                self.thread.default_project.as_deref(),
                &self.thread.threads,
                &self.thread.seen,
                &self.bots,
            );
            self.thread.pending_target = Some(open_target.clone());
            self.thread.folder = folder.clone();
            self.opening = true;
            self.open_ticket = self.open_ticket.wrapping_add(1).max(1);
            let plan = self.workspace_plan(&text);
            self.link
                .open_plan(open_target, folder, Some(plan), self.open_ticket);
        }
        self.queued = Some(HeldPrompt {
            target: self.thread.target.clone(),
            ticket: self.open_ticket,
            text,
        });
        cx.notify();
    }

    pub(super) fn saved_agent_names(&self) -> Vec<String> {
        saved_agent_names(&self.roster)
    }

    pub(super) fn new_chat_choices(&self) -> Vec<NewChatChoice> {
        let bots = if self.features.bots {
            self.bots.as_slice()
        } else {
            &[]
        };
        build_new_chat_choices(&self.roster, bots)
    }

    pub(super) fn refresh_models_if_needed(&self) {
        if let Some(target) = self.thread.target.clone() {
            self.link.models(target);
        }
    }

    pub(super) fn choose_model(&mut self, model: String) {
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

    pub(super) fn choose_thinking(&mut self, level: String) {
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

    pub(super) fn choose_approval(&mut self, request_id: RequestId, decision: Decision) {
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

    pub(super) fn submit_question(&mut self, request_id: RequestId, cx: &mut Context<Self>) {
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

    pub(super) fn choose_question(&mut self, request_id: RequestId, value: String) {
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

    pub(super) fn cancel_question(&mut self, request_id: RequestId) {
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

    pub(super) fn show_service(&mut self, id: String) {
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

    pub(super) fn stop_service(&mut self, id: String) {
        self.link.service_stop(id);
    }

    pub(super) fn restart_service(&mut self, id: String) {
        self.link.service_restart(id);
    }

    pub(super) fn show_review(&mut self, id: String, cx: &mut Context<Self>) {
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

    fn load_workspace_choices(&mut self) {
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

    pub(super) fn pick_dialog_folder(&mut self, cx: &mut Context<Self>) {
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

    pub(super) fn set_workspace_mode(&mut self, mode: &str) {
        self.workspace_mode = mode.to_string();
        self.workspace_error.clear();
        if mode != "folder" {
            self.load_workspace_choices();
        }
    }

    pub(super) fn toggle_workspace_remote(&mut self) {
        self.workspace_remote = !self.workspace_remote;
    }

    pub(super) fn select_workspace_branch(&mut self, name: String) {
        self.workspace_branch = name;
        self.workspace_error.clear();
    }

    pub(super) fn toggle_workspace_repo(&mut self, key: String) {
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

    fn workspace_plan(&self, prompt: &str) -> mancer_protocol::WorkspacePlan {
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

    pub(super) fn attach_review_thread(&mut self, branch: String) {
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

    pub(super) fn show_worktrees(&mut self, config: mancer_protocol::WorktreeConfig) {
        if !self.workspace_touched
            && (config.default_mode == "folder" || config.default_mode == "branch")
        {
            self.workspace_mode = config.default_mode.clone();
        }
        self.worktree_config = Some(config);
        self.worktree_notice.clear();
    }

    pub(super) fn accept_review(&mut self, id: String) {
        let Some(folder) = self.review_folder() else {
            return;
        };
        self.link.review_accept(folder, id);
    }

    pub(super) fn toss_review(&mut self, id: String) {
        let Some(folder) = self.review_folder() else {
            return;
        };
        self.link.review_toss(folder, id);
    }

    pub(super) fn show_jobs(&mut self, list: JobList) {
        self.schedule.jobs = list.jobs;
        self.schedule.runs = list.runs;
    }

    pub(super) fn open_runs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.schedule.job_form = None;
        open_runs_dialog(cx.entity(), window, cx);
    }

    pub(super) fn run_job(&mut self, id: String) {
        self.link.run_job(id);
    }

    pub(super) fn pause_job(&mut self, id: String) {
        self.link.pause_job(id);
    }

    pub(super) fn resume_job(&mut self, id: String) {
        self.link.resume_job(id);
    }

    pub(super) fn open_job_form(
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

    pub(super) fn toggle_job_worktree(&mut self) {
        if let Some(form) = self.schedule.job_form.as_mut() {
            form.worktree = !form.worktree;
        }
    }

    pub(super) fn save_job(&mut self, cx: &mut Context<Self>) {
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

    pub(super) fn remove_job(&mut self, id: String) {
        self.link.remove_job(id);
    }

    pub(super) fn toggle_trace(&mut self) {
        self.trace_open = !self.trace_open;
    }
}

pub(super) fn saved_agent_names(roster: &[AgentConfig]) -> Vec<String> {
    roster.iter().map(|row| row.name.clone()).collect()
}

pub(super) fn build_new_chat_choices(
    roster: &[AgentConfig],
    bots: &[BotSummary],
) -> Vec<NewChatChoice> {
    let mut choices = vec![NewChatChoice::Chief];
    for bot in bots {
        choices.push(NewChatChoice::Bot {
            bot_id: bot.config.id.clone(),
            name: bot.config.name.clone(),
        });
    }
    for agent in roster {
        choices.push(NewChatChoice::Agent(agent.name.clone()));
    }
    choices
}

pub(super) fn open_target_from_job(agent_spec: &str, session_id: &str) -> OpenTarget {
    if agent_spec == "chief" {
        return OpenTarget::Chief {
            thread_id: Some(session_id.to_string()),
        };
    }
    if let Some(raw_bot) = agent_spec.strip_prefix("bot:")
        && let Ok(bot_id) = BotId::new(raw_bot)
    {
        return OpenTarget::Bot {
            bot_id,
            thread_id: Some(session_id.to_string()),
        };
    }
    let agent = (!agent_spec.is_empty() && agent_spec != "mine").then(|| agent_spec.to_string());
    OpenTarget::Agent {
        agent,
        thread_id: Some(session_id.to_string()),
    }
}

pub(super) fn exact_turn_source(target: &OpenTarget) -> Option<TurnSource> {
    match target {
        OpenTarget::Agent {
            agent: Some(agent),
            thread_id: Some(thread_id),
        } => Some(TurnSource::Agent {
            agent: agent.clone(),
            thread_id: thread_id.clone(),
        }),
        OpenTarget::Bot {
            bot_id,
            thread_id: Some(thread_id),
        } => Some(TurnSource::Bot {
            bot_id: bot_id.clone(),
            thread_id: thread_id.clone(),
        }),
        OpenTarget::Chief {
            thread_id: Some(thread_id),
        } => Some(TurnSource::Chief {
            thread_id: thread_id.clone(),
        }),
        _ => None,
    }
}

fn match_turn_source(
    target: &OpenTarget,
    runs: &HashMap<TurnSource, ActiveRun>,
) -> Option<TurnSource> {
    if let Some(exact) = exact_turn_source(target) {
        return Some(exact);
    }
    match target {
        OpenTarget::Chief { thread_id: None } => runs
            .keys()
            .find(|source| matches!(source, TurnSource::Chief { .. }))
            .cloned(),
        OpenTarget::Bot {
            bot_id,
            thread_id: None,
        } => runs
            .keys()
            .find(|source| matches!(source, TurnSource::Bot { bot_id: id, .. } if id == bot_id))
            .cloned(),
        _ => None,
    }
}

pub(super) fn resolve_folder_for_open(
    target: &OpenTarget,
    explicit_folder: Option<&str>,
    current_folder: Option<&str>,
    default_project: Option<&str>,
    threads: &[ThreadRow],
    seen: &HashMap<TurnSource, SeenThread>,
    bots: &[BotSummary],
) -> Option<String> {
    let clean = |value: Option<&str>| {
        value
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    match target {
        OpenTarget::Chief { .. } => None,
        OpenTarget::Bot { bot_id, .. } => {
            if let Some(explicit) = clean(explicit_folder) {
                return Some(explicit);
            }
            if let Some(exact) = exact_turn_source(target) {
                if let Some(seen_entry) = seen.get(&exact)
                    && let Some(folder) = clean(seen_entry.folder.as_deref())
                {
                    return Some(folder);
                }
                if let Some(row) = threads.iter().find(|row| row.target == exact)
                    && let Some(folder) = clean(row.folder.as_deref())
                {
                    return Some(folder);
                }
            }
            bots.iter()
                .find(|bot| &bot.config.id == bot_id)
                .and_then(|bot| clean(bot.config.project.as_deref()))
        }
        OpenTarget::Agent { .. } => {
            if let Some(explicit) = clean(explicit_folder) {
                return Some(explicit);
            }
            if let Some(exact) = exact_turn_source(target) {
                if let Some(seen_entry) = seen.get(&exact)
                    && let Some(folder) = clean(seen_entry.folder.as_deref())
                {
                    return Some(folder);
                }
                if let Some(row) = threads.iter().find(|row| row.target == exact)
                    && let Some(folder) = clean(row.folder.as_deref())
                {
                    return Some(folder);
                }
            }
            clean(current_folder).or_else(|| clean(default_project))
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum TargetChoice {
    Stay,
    Retarget { retire: Option<TurnSource> },
    Fresh,
}

pub(super) fn target_choice(
    current: Option<&TurnSource>,
    has_messages: bool,
    desired: &OpenTarget,
) -> TargetChoice {
    if has_messages {
        return TargetChoice::Fresh;
    }
    let Some(current) = current else {
        return TargetChoice::Retarget { retire: None };
    };
    let same_kind = match (current, desired) {
        (TurnSource::Chief { .. }, OpenTarget::Chief { .. }) => true,
        (TurnSource::Bot { bot_id: a, .. }, OpenTarget::Bot { bot_id: b, .. }) => a == b,
        (TurnSource::Agent { agent: a, .. }, OpenTarget::Agent { agent: Some(b), .. }) => a == b,
        _ => false,
    };
    if same_kind {
        TargetChoice::Stay
    } else {
        TargetChoice::Retarget {
            retire: Some(current.clone()),
        }
    }
}

pub(super) fn capped_lines(lines: &[Entry]) -> Vec<Entry> {
    const MAX: usize = 256 * 1024;
    let mut total = 0usize;
    let mut start = 0usize;
    for (index, line) in lines.iter().enumerate().rev() {
        total = total.saturating_add(entry_bytes(line));
        if total > MAX {
            start = index.saturating_add(1);
            break;
        }
        start = index;
    }
    lines[start.min(lines.len())..].to_vec()
}

impl Desk {
    pub(super) fn open_rule(
        &mut self,
        rule: &PromptRule,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.rule_pane.open = true;
        self.rule_pane.mode = rule.mode;
        self.rule_pane.origin = rule.id.clone();
        self.rule_pane.editable = rule.editable;
        let extra = match rule.mode {
            RuleApply::Choice => rule.description.clone(),
            RuleApply::Paths => rule.paths.join(", "),
            RuleApply::Always => String::new(),
        };
        self.rule_pane
            .id
            .update(cx, |state, cx| state.set_value(rule.id.clone(), window, cx));
        self.rule_pane
            .extra
            .update(cx, |state, cx| state.set_value(extra, window, cx));
        self.rule_pane.body.update(cx, |state, cx| {
            state.set_value(rule.body.clone(), window, cx)
        });
    }

    pub(super) fn add_rule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.rule_pane.open = true;
        self.rule_pane.mode = RuleApply::Always;
        self.rule_pane.origin.clear();
        self.rule_pane.editable = true;
        self.rule_pane
            .id
            .update(cx, |state, cx| state.set_value(String::new(), window, cx));
        self.rule_pane
            .extra
            .update(cx, |state, cx| state.set_value(String::new(), window, cx));
        self.rule_pane
            .body
            .update(cx, |state, cx| state.set_value(String::new(), window, cx));
    }

    pub(super) fn save_rule(&mut self, cx: &mut Context<Self>) {
        if !self.rule_pane.editable {
            return;
        }
        let id = self.rule_pane.id.read(cx).value().trim().to_string();
        let extra = self.rule_pane.extra.read(cx).value().trim().to_string();
        let body = self.rule_pane.body.read(cx).value().trim().to_string();
        let mode = self.rule_pane.mode;
        let (description, paths) = match mode {
            RuleApply::Choice => (extra, Vec::new()),
            RuleApply::Paths => (
                String::new(),
                extra
                    .split(',')
                    .map(|path| path.trim().to_string())
                    .filter(|path| !path.is_empty())
                    .collect(),
            ),
            RuleApply::Always => (String::new(), Vec::new()),
        };
        let previous = {
            let origin = self.rule_pane.origin.clone();
            if origin.is_empty() || origin == id {
                None
            } else {
                Some(origin)
            }
        };
        self.link.rules_put(
            PromptRule {
                id,
                mode,
                description,
                paths,
                body,
                editable: true,
            },
            previous,
        );
    }

    pub(super) fn remove_rule(&mut self) {
        if !self.rule_pane.editable || self.rule_pane.origin.is_empty() {
            return;
        }
        let id = self.rule_pane.origin.clone();
        self.rule_pane.open = false;
        self.rule_pane.origin.clear();
        self.link.rules_delete(id);
    }
}

fn entry_bytes(line: &Entry) -> usize {
    match line {
        Entry::User(text) | Entry::Reply(text) | Entry::Thinking(text) => text.len(),
        Entry::Note(text) => text.len(),
        Entry::Tool(_) | Entry::Memory(_) => 64,
    }
}

pub(super) fn retry_target(lines: &[Entry], line_index: usize) -> Option<(usize, String, u32)> {
    let (user_line_index, user_text) = match lines.get(line_index)? {
        Entry::User(text) => (line_index, text.clone()),
        Entry::Reply(_) => (0..line_index).rev().find_map(|idx| match lines.get(idx) {
            Some(Entry::User(text)) => Some((idx, text.clone())),
            _ => None,
        })?,
        _ => return None,
    };
    let ordinal = lines[..user_line_index]
        .iter()
        .filter(|entry| matches!(entry, Entry::User(_)))
        .count();
    let ordinal = u32::try_from(ordinal).ok()?;
    Some((user_line_index, user_text, ordinal))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mancer_protocol::{BotConfig, BotPresence, BotVmMode};

    fn row(name: &str, state: &str) -> AgentConfig {
        AgentConfig {
            name: name.to_string(),
            argv: vec![name.to_string()],
            state: state.to_string(),
            error: String::new(),
        }
    }

    fn bot(id: &str, project: Option<&str>) -> Result<BotSummary, String> {
        Ok(BotSummary {
            config: BotConfig {
                id: BotId::new(id).map_err(|err| err.to_string())?,
                name: "QA".to_string(),
                role_prompt: String::new(),
                vm_mode: BotVmMode::Browser,
                model: String::new(),
                thinking: String::new(),
                profile_id: None,
                credential_aliases: Vec::new(),
                project: project.map(str::to_owned),
            },
            presence: BotPresence::Idle,
        })
    }

    #[test]
    fn new_chat_picker_includes_chief_bots_and_agents() -> Result<(), String> {
        let agents = vec![row("harn", "running"), row("claude-code", "failed")];
        let bots = vec![bot("qa-1", None)?];
        let choices = build_new_chat_choices(&agents, &bots);
        assert_eq!(choices[0].menu_label(), "Chief");
        assert_eq!(choices[1].menu_label(), "QA (bot:qa-1)");
        assert_eq!(choices[2].menu_label(), "harn");
        assert_eq!(choices[3].menu_label(), "claude-code");
        Ok(())
    }

    #[test]
    fn folder_resolution_respects_chief_bot_and_agent_defaults() -> Result<(), String> {
        let qa_vm = bot("qa-vm", None)?;
        let qa_host = bot("qa-host", Some("/tmp/bot-proj"))?;
        let bots = vec![qa_vm.clone(), qa_host.clone()];

        assert_eq!(
            resolve_folder_for_open(
                &OpenTarget::Chief { thread_id: None },
                None,
                Some("/tmp/current"),
                Some("/tmp/default"),
                &[],
                &HashMap::new(),
                &bots,
            ),
            None
        );
        assert_eq!(
            resolve_folder_for_open(
                &OpenTarget::Bot {
                    bot_id: qa_vm.config.id,
                    thread_id: None,
                },
                None,
                Some("/tmp/current"),
                Some("/tmp/default"),
                &[],
                &HashMap::new(),
                &bots,
            ),
            None
        );
        assert_eq!(
            resolve_folder_for_open(
                &OpenTarget::Bot {
                    bot_id: qa_host.config.id,
                    thread_id: None,
                },
                None,
                None,
                Some("/tmp/default"),
                &[],
                &HashMap::new(),
                &bots,
            )
            .as_deref(),
            Some("/tmp/bot-proj")
        );
        assert_eq!(
            resolve_folder_for_open(
                &OpenTarget::Agent {
                    agent: Some("harn".to_string()),
                    thread_id: None,
                },
                None,
                None,
                Some("/tmp/default"),
                &[],
                &HashMap::new(),
                &bots,
            )
            .as_deref(),
            Some("/tmp/default")
        );
        Ok(())
    }

    #[test]
    fn target_choice_retargets_empty_threads_and_starts_fresh_on_messages() -> Result<(), String> {
        let current = TurnSource::Agent {
            agent: "claude-code".to_string(),
            thread_id: "c1".to_string(),
        };
        assert_eq!(
            target_choice(
                Some(&current),
                false,
                &OpenTarget::Agent {
                    agent: Some("claude-code".to_string()),
                    thread_id: None,
                },
            ),
            TargetChoice::Stay
        );
        assert_eq!(
            target_choice(
                Some(&current),
                false,
                &OpenTarget::Chief { thread_id: None },
            ),
            TargetChoice::Retarget {
                retire: Some(current.clone()),
            }
        );
        assert_eq!(
            target_choice(Some(&current), true, &OpenTarget::Chief { thread_id: None },),
            TargetChoice::Fresh
        );
        Ok(())
    }

    #[test]
    fn retry_target_counts_user_rows_and_skips_notes() {
        let lines = vec![
            Entry::User("first ask".to_string()),
            Entry::Note("missing API key".into()),
            Entry::Note("the turn failed".into()),
            Entry::Reply("missing API key".to_string()),
            Entry::User("try again".to_string()),
            Entry::Reply("What would you like me to try again?".to_string()),
            Entry::User("second ask".to_string()),
        ];

        assert_eq!(
            retry_target(&lines, 0),
            Some((0, "first ask".to_string(), 0))
        );
        assert_eq!(retry_target(&lines, 1), None);
        assert_eq!(retry_target(&lines, 2), None);
        assert_eq!(
            retry_target(&lines, 3),
            Some((0, "first ask".to_string(), 0))
        );
        assert_eq!(
            retry_target(&lines, 4),
            Some((4, "try again".to_string(), 1))
        );
        assert_eq!(
            retry_target(&lines, 5),
            Some((4, "try again".to_string(), 1))
        );
        assert_eq!(
            retry_target(&lines, 6),
            Some((6, "second ask".to_string(), 2))
        );
    }
}
