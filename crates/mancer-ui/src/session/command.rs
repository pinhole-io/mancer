use super::*;

#[derive(Debug)]
pub(crate) enum Command {
    Prompt {
        target: TurnSource,
        text: String,
        resume_user: Option<u32>,
    },
    Cancel {
        target: TurnSource,
    },
    Decide(RequestId, Decision),
    Answer(RequestId, QuestionAnswer),
    Approvals,
    Questions,
    Open {
        target: OpenTarget,
        folder: Option<String>,
        workspace: Option<WorkspacePlan>,
        ticket: u64,
    },
    WorktreeGet,
    WorktreeCleanup,
    Refresh,
    Model {
        target: TurnSource,
        model: String,
    },
    /// Set `model` when it is not empty, then send `text` on the same thread.
    Build {
        target: TurnSource,
        model: String,
        text: String,
    },
    Thinking {
        target: TurnSource,
        level: String,
    },
    Models {
        target: TurnSource,
    },
    Paths {
        folder: String,
        query: String,
    },
    Delete {
        target: TurnSource,
    },
    Clear {
        target: TurnSource,
    },
    ConfigGet,
    ConfigSet(Vec<AgentConfig>),
    FeaturesGet,
    FeaturesSet(FeatureFlags),
    PermissionsGet,
    PermissionsSet(AskMode),
    RulesList,
    RulesPut {
        rule: PromptRule,
        previous_id: Option<String>,
    },
    RulesDelete(String),
    SetupSave(SetupKey),
    BotList,
    BotSave(BotConfig),
    BotDelete(BotId),
    BotWake {
        bot_id: BotId,
        prompt: Option<String>,
    },
    BotPause(BotId),
    BotLiveView {
        bot_id: BotId,
        interactive: bool,
    },
    BotReleaseTakeover(BotId),
    Services,
    ServiceLogs(String),
    ServiceStop(String),
    ServiceRestart(String),
    ServiceSet {
        id: String,
        restart: ServiceRestart,
    },
    ReviewDiff {
        folder: String,
        id: String,
    },
    ReviewAccept {
        folder: String,
        id: String,
    },
    ReviewToss {
        folder: String,
        id: String,
    },
    Reviews {
        folder: String,
    },
    Jobs,
    JobRun(String),
    JobPause(String),
    JobResume(String),
    JobSave(JobSave),
    JobRemove(String),
    FsList {
        folder: String,
        path: String,
    },
    FsRead {
        folder: String,
        path: String,
    },
    FsWrite {
        folder: String,
        path: String,
        text: String,
        version: Option<String>,
    },
    TerminalOpen {
        folder: String,
        cols: u16,
        rows: u16,
    },
    TerminalWrite {
        terminal_id: String,
        data: Vec<u8>,
    },
    TerminalResize {
        terminal_id: String,
        cols: u16,
        rows: u16,
    },
    TerminalClose(String),
    GitRepos {
        folder: String,
    },
    GitStatus {
        folder: String,
        repo: String,
    },
    GitStage {
        folder: String,
        repo: String,
        paths: Vec<String>,
    },
    GitUnstage {
        folder: String,
        repo: String,
        paths: Vec<String>,
    },
    GitDiscard {
        folder: String,
        repo: String,
        paths: Vec<String>,
    },
    GitDiff {
        folder: String,
        repo: String,
        path: String,
        staged: bool,
        sha: String,
    },
    GitCommit {
        folder: String,
        repo: String,
        message: String,
        amend: bool,
        stage_all: bool,
    },
    GitSync {
        folder: String,
        repo: String,
    },
    GitFetch {
        folder: String,
        repo: String,
    },
    GitPull {
        folder: String,
        repo: String,
    },
    GitPush {
        folder: String,
        repo: String,
    },
    GitBranches {
        folder: String,
        repo: String,
    },
    GitCheckout {
        folder: String,
        repo: String,
        name: String,
        create: bool,
    },
    GitGraph {
        folder: String,
        repo: String,
        filter: String,
    },
    GitGenerate {
        folder: String,
        repo: String,
    },
}

pub(crate) struct Slot {
    pub(in super::super) client: Mutex<Option<Arc<Client>>>,
    pub(in super::super) session: Mutex<Option<SessionId>>,
}
