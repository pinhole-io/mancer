use super::*;

impl Desk {
    pub(in super::super) fn build_for_window(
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
    pub(in super::super) fn new(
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
            setup_step: super::super::setup::SetupStep::Welcome,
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
}
