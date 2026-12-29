use super::*;

pub(in super::super) struct ReviewPane {
    pub(in super::super) reviews: Vec<ReviewRow>,
    pub(in super::super) review_id: Option<String>,
    pub(in super::super) review_diff: String,
    pub(in super::super) review_error: String,
    pub(in super::super) diff_state: Entity<DiffState>,
    pub(in super::super) diff_synced_sig: u64,
    pub(in super::super) diff_parse_error: Option<String>,
}

/// One thread's plan: the markdown document and the task list.
#[derive(Clone, Debug, Default)]
pub(in super::super) struct ThreadPlan {
    pub title: String,
    pub body: String,
    pub steps: Vec<PlanStep>,
}

/// A clicked `http` or `https` link, waiting for preview or the default browser.
#[derive(Clone, Debug)]
pub(in super::super) struct LinkChoice {
    pub(in super::super) url: String,
    pub(in super::super) position: Point<Pixels>,
}

pub(in super::super) struct Desk {
    pub(super) composer: Entity<TextareaState>,
    pub(super) search: Entity<InputState>,
    /// Search box on the Models settings page. This is not the thread filter.
    pub(super) model_query: Entity<InputState>,
    pub(super) model_combo: Entity<ComboboxState<SearchableVec<ChoiceItem>>>,
    pub(super) thinking_combo: Entity<ComboboxState<SearchableVec<ChoiceItem>>>,
    pub(super) build_combo: Entity<ComboboxState<SearchableVec<ChoiceItem>>>,
    /// Model chosen on the plan tab. Empty follows `model`.
    pub(super) build_model: String,
    pub(super) schedule: SchedulePane,
    pub(super) link: Link,
    pub(super) scroller: Entity<MessageScrollerState>,
    pub(super) reply_views: HashMap<usize, Entity<TextViewState>>,
    pub(super) scroller_target: Option<TurnSource>,
    pub(super) scroller_sigs: Vec<u64>,
    pub(super) preview: String,
    pub(super) thread: ThreadPane,
    pub(super) picking: bool,
    pub(super) retargeting: bool,
    pub(super) queued: Option<HeldPrompt>,
    pub(super) retire: Option<TurnSource>,
    pub(super) quiet_delete: Option<TurnSource>,
    pub(super) start_error: String,
    pub(super) roster: Vec<AgentConfig>,
    pub(super) drafts: Vec<AgentDraft>,
    pub(super) drafts_dirty: bool,
    pub(super) saving_agents: bool,
    pub(super) draft_seq: u64,
    pub(super) open_ticket: u64,
    pub(super) settings_error: String,
    pub(super) settings_from_cli: bool,
    pub(super) expect_roster: bool,
    pub(super) bots: Vec<BotSummary>,
    pub(super) takeovers: BTreeMap<BotId, TakeoverState>,
    pub(super) live_views: BTreeMap<BotId, LiveViewOpened>,
    pub(super) bot_builder: BotBuilderPane,
    pub(super) filter: String,
    pub(super) model: String,
    pub(super) thinking: String,
    pub(super) models: Vec<String>,
    pub(super) levels: Vec<String>,
    /// Reasoning levels for each catalog id. Empty until the server sends them.
    pub(super) catalog_levels: BTreeMap<String, Vec<String>>,
    pub(super) pickers_dirty: bool,
    pub(super) paths: Vec<String>,
    pub(super) service: ServicePane,
    pub(super) review: ReviewPane,
    pub(super) trace_open: bool,
    pub(super) path_query: Option<String>,
    pub(super) mention: Option<Mention>,
    pub(super) slash: Option<Mention>,
    /// The row the arrow keys highlight in the open `/` or `@` list.
    pub(super) suggest_index: usize,
    /// Row count from the previous list, used to ease the next height change.
    pub(super) suggest_rows: usize,
    /// How far the list moved, in pixels. Positive means it got shorter.
    pub(super) suggest_shift: f32,
    /// The list signature that started `suggest_shift`.
    pub(super) suggest_motion: String,
    pub(super) suggest_at: Instant,
    /// The token hidden by Escape. The list stays closed until that token changes.
    pub(super) suggest_dismissed: Option<Mention>,
    pub(super) suggest_scroll: ScrollHandle,
    pub(super) commands: HashMap<TurnSource, Vec<SlashCommand>>,
    pub(super) plans: HashMap<TurnSource, ThreadPlan>,
    pub(super) usages: HashMap<TurnSource, ContextUsage>,
    /// Markdown view for the open plan document.
    pub(super) plan_view: Option<(TurnSource, String, Entity<TextViewState>)>,
    pub(super) lines: Vec<Entry>,
    pub(super) lua_issues: Vec<String>,
    pub(super) tools: ToolFace,
    pub(super) tool_open: Option<usize>,
    pub(super) open_tool: Option<String>,
    pub(super) agent_open: Option<(usize, String)>,
    pub(super) thinking_open: HashSet<usize>,
    pub(super) approvals: BTreeMap<ApprovalKey, PermissionRequest>,
    pub(super) deciding: HashSet<RequestId>,
    pub(super) questions: BTreeMap<QuestionKey, QuestionRequest>,
    pub(super) answering: HashSet<RequestId>,
    pub(super) question_input: Entity<InputState>,
    pub(super) question_input_id: Option<RequestId>,
    pub(super) runs: HashMap<TurnSource, ActiveRun>,
    pub(super) turn_outcomes: HashMap<TurnSource, TurnOutcome>,
    pub(super) window_active: bool,
    pub(super) opening: bool,
    pub(super) phase: u8,
    pub(super) section: Section,
    pub(super) features: FeatureFlags,
    pub(super) ask_mode: AskMode,
    pub(super) rule_pane: RulePane,
    pub(super) thread_start: Option<ThreadStart>,
    pub(super) workspace_error: String,
    /// `folder`, `branch`, or `checkout`.
    pub(super) workspace_mode: String,
    pub(super) workspace_remote: bool,
    pub(super) workspace_branch: String,
    pub(super) workspace_repos: Vec<String>,
    pub(super) workspace_touched: bool,
    pub(super) worktree_config: Option<mancer_protocol::WorktreeConfig>,
    pub(super) worktree_notice: String,
    pub(super) pane: Pane,
    pub(super) setup_open: bool,
    pub(super) setup_focus: FocusHandle,
    /// Full-window image preview target when the user clicks an image in a reply.
    pub(super) lightbox_image: Option<String>,
    pub(super) lightbox_focus: FocusHandle,
    /// Choice card shown after the user clicks a link in a reply or plan.
    pub(super) link_choice: Option<LinkChoice>,
    pub(super) link_choice_focus: FocusHandle,
    pub(super) setup_checked: bool,
    pub(super) setup_saving: bool,
    pub(super) setup_advance_agents: bool,
    pub(super) setup_forced: bool,
    pub(super) setup_step: setup::SetupStep,
    pub(super) setup_error: String,
    pub(super) key_present: bool,
    pub(super) key_choice: String,
    pub(super) openai_key: Entity<InputState>,
    pub(super) gateway_url: Entity<InputState>,
    pub(super) gateway_key: Entity<InputState>,
    pub(super) code_open: bool,
    pub(super) terminal_open: bool,
    pub(super) git_open: bool,
    /// The surface list is open over the desk.
    pub(super) surface_open: bool,
    pub(super) diff_source: DiffSource,
    pub(crate) git: GitState,
    pub(super) tree: FileTree,
    pub(super) editor: Entity<CodeEditor>,
    pub(super) terminal: Entity<TerminalView>,
    pub(super) voice: voice::VoiceState,
    pub(super) voice_devices: Vec<String>,
    pub(super) voice_devices_loading: bool,
    pub(super) voice_devices_task: Option<gpui::Task<()>>,
    pub(super) voice_task: Option<gpui::Task<()>>,
    pub(crate) guide: Option<crate::guide::GuideShowcase>,
}

impl EventEmitter<DeskEvent> for Desk {}

pub(super) struct MancerAssets;

impl gpui::AssetSource for MancerAssets {
    fn load(&self, path: &str) -> gpui::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        if let Some(bytes) = ExtraIcons.load(path)? {
            return Ok(Some(bytes));
        }
        gpui_kit::assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        let mut items = gpui_kit::assets::Assets.list(path)?;
        items.extend(ExtraIcons.list(path)?);
        Ok(items)
    }
}
