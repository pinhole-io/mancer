//! Socket link. The window sends commands and reads notes.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use mancer_protocol::{
    AgentConfig, AgentSection, AskMode, BotConfig, BotId, BotSummary, Client, Decision,
    FeatureFlags, FsEntry, FsFile, FsWritten, GitBranchList, GitCommitMessage, GitDiff, GitGraph,
    GitRepoInfo, GitStatus, JobList, JobSave, LiveViewOpened, LogRecord, MAX_LOG_PAGE, ModelList,
    OpenTarget, OpenedThread, PermissionRequest, PromptRule, QuestionAnswer, QuestionRequest,
    RequestId, ReviewRow, ServerNotice, ServiceStatus, SessionId, SetupKey, ThreadLogPage,
    ThreadRow, TurnSource, WorkspacePlan, WorktreeConfig, valid_host_folder,
};

pub(crate) struct Loaded {
    pub(crate) default_project: String,
    pub(crate) threads: Vec<ThreadRow>,
    pub(crate) opened: Option<Result<OpenedThread, String>>,
    pub(crate) models: Option<Result<ModelList, String>>,
}

pub(crate) enum Note {
    Status(String),
    Notice(ServerNotice),
    Approvals(Vec<PermissionRequest>),
    Questions(Vec<QuestionRequest>),
    Decided {
        request_id: RequestId,
        decision: Decision,
    },
    Answered {
        request_id: RequestId,
    },
    AnswerFailed {
        request_id: RequestId,
        message: String,
    },
    DecideFailed {
        request_id: RequestId,
        message: String,
    },
    PromptDone {
        target: TurnSource,
    },
    PromptFailed {
        target: TurnSource,
        message: String,
    },
    Cancelled {
        target: TurnSource,
    },
    Loaded(Loaded),
    Threads(Vec<ThreadRow>),
    Opened {
        opened: OpenedThread,
        ticket: u64,
    },
    OpenFailed {
        ticket: u64,
        message: String,
    },
    Models {
        target: TurnSource,
        list: ModelList,
    },
    Thinking {
        target: TurnSource,
        level: String,
    },
    Paths {
        folder: String,
        query: String,
        paths: Vec<String>,
    },
    CallFailed(String),
    Deleted {
        target: TurnSource,
        opened: Option<OpenedThread>,
    },
    Cleared {
        previous: TurnSource,
        opened: OpenedThread,
    },
    Agents(AgentSection),
    Bots(Vec<BotSummary>),
    BotSaved(BotSummary),
    BotDeleted(BotId),
    BotFailed(String),
    LiveViewOpened {
        bot_id: BotId,
        opened: LiveViewOpened,
    },
    TakeoverReleased(BotId),
    Services(Vec<ServiceStatus>),
    ServiceLogs {
        id: String,
        text: String,
    },
    Reviews(Vec<ReviewRow>),
    Worktrees(WorktreeConfig),
    WorktreeCleaned(u32),
    Jobs(JobList),
    JobSaved(JobList),
    ReviewDiff {
        id: String,
        text: String,
    },
    ReviewFailed {
        id: String,
        message: String,
    },
    FsListed {
        root: String,
        path: String,
        entries: Vec<FsEntry>,
    },
    FsRead(FsFile),
    FsWritten(FsWritten),
    FsFailed {
        path: String,
        message: String,
    },
    TerminalOpened {
        terminal_id: String,
        cwd: String,
    },
    TerminalFailed(String),
    Features(FeatureFlags),
    FeaturesFailed(String),
    AskMode(AskMode),
    AskModeFailed(String),
    Rules(Vec<PromptRule>),
    RulesFailed(String),
    SetupStatus {
        key_present: bool,
    },
    SetupFailed(String),
    GitRepos {
        folder: String,
        repos: Vec<GitRepoInfo>,
    },
    GitStatus(GitStatus),
    GitDiff(GitDiff),
    GitBranches(GitBranchList),
    GitGraph(GitGraph),
    GitMessage(GitCommitMessage),
    GitFailed {
        repo: String,
        message: String,
    },
}

#[derive(Clone)]
pub(crate) struct Link {
    pub(super) commands: Sender<Command>,
}

#[cfg(test)]
impl Link {
    pub(crate) fn pair() -> (Self, std::sync::mpsc::Receiver<Command>) {
        let (commands, rx) = std::sync::mpsc::channel();
        (Self { commands }, rx)
    }
}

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
    pub(super) client: Mutex<Option<Arc<Client>>>,
    pub(super) session: Mutex<Option<SessionId>>,
}

impl Link {
    pub(crate) fn start(path: PathBuf, notes: Sender<Note>) -> Self {
        let (commands_tx, commands_rx) = mpsc::channel();
        let slot = Arc::new(Slot {
            client: Mutex::new(None),
            session: Mutex::new(None),
        });
        let connect_slot = Arc::clone(&slot);
        let connect_notes = notes.clone();
        thread::spawn(move || connect_loop(connect_slot, connect_notes, path));
        thread::spawn(move || command_loop(slot, commands_rx, notes));
        Self {
            commands: commands_tx,
        }
    }

    pub(crate) fn prompt(&self, target: TurnSource, text: String) {
        self.prompt_from(target, text, None);
    }

    pub(crate) fn prompt_from(&self, target: TurnSource, text: String, resume_user: Option<u32>) {
        let _ = self.commands.send(Command::Prompt {
            target,
            text,
            resume_user,
        });
    }

    pub(crate) fn cancel(&self, target: TurnSource) {
        let _ = self.commands.send(Command::Cancel { target });
    }

    pub(crate) fn decide(&self, id: RequestId, decision: Decision) {
        let _ = self.commands.send(Command::Decide(id, decision));
    }

    pub(crate) fn answer(&self, id: RequestId, answer: QuestionAnswer) {
        let _ = self.commands.send(Command::Answer(id, answer));
    }

    #[allow(dead_code)]
    pub(crate) fn approvals(&self) {
        let _ = self.commands.send(Command::Approvals);
    }

    #[allow(dead_code)]
    pub(crate) fn questions(&self) {
        let _ = self.commands.send(Command::Questions);
    }

    pub(crate) fn open(&self, target: OpenTarget, folder: Option<String>, ticket: u64) {
        self.open_plan(target, folder, None, ticket);
    }

    pub(crate) fn open_plan(
        &self,
        target: OpenTarget,
        folder: Option<String>,
        workspace: Option<WorkspacePlan>,
        ticket: u64,
    ) {
        let _ = self.commands.send(Command::Open {
            target,
            folder,
            workspace,
            ticket,
        });
    }

    pub(crate) fn worktree_get(&self) {
        let _ = self.commands.send(Command::WorktreeGet);
    }

    pub(crate) fn worktree_cleanup(&self) {
        let _ = self.commands.send(Command::WorktreeCleanup);
    }

    pub(crate) fn refresh(&self) {
        let _ = self.commands.send(Command::Refresh);
    }

    pub(crate) fn set_model(&self, target: TurnSource, model: String) {
        let _ = self.commands.send(Command::Model { target, model });
    }

    pub(crate) fn build(&self, target: TurnSource, model: String, text: String) {
        let _ = self.commands.send(Command::Build {
            target,
            model,
            text,
        });
    }

    pub(crate) fn set_thinking(&self, target: TurnSource, level: String) {
        let _ = self.commands.send(Command::Thinking { target, level });
    }

    pub(crate) fn models(&self, target: TurnSource) {
        let _ = self.commands.send(Command::Models { target });
    }

    pub(crate) fn paths(&self, folder: String, query: String) {
        let _ = self.commands.send(Command::Paths { folder, query });
    }

    pub(crate) fn delete(&self, target: TurnSource) {
        let _ = self.commands.send(Command::Delete { target });
    }

    pub(crate) fn clear(&self, target: TurnSource) {
        let _ = self.commands.send(Command::Clear { target });
    }

    pub(crate) fn config_get(&self) {
        let _ = self.commands.send(Command::ConfigGet);
    }

    pub(crate) fn features(&self) {
        let _ = self.commands.send(Command::FeaturesGet);
    }

    pub(crate) fn features_set(&self, flags: FeatureFlags) {
        let _ = self.commands.send(Command::FeaturesSet(flags));
    }

    pub(crate) fn permissions(&self) {
        let _ = self.commands.send(Command::PermissionsGet);
    }

    pub(crate) fn permissions_set(&self, mode: AskMode) {
        let _ = self.commands.send(Command::PermissionsSet(mode));
    }

    pub(crate) fn rules(&self) {
        let _ = self.commands.send(Command::RulesList);
    }

    pub(crate) fn rules_put(&self, rule: PromptRule, previous_id: Option<String>) {
        let _ = self.commands.send(Command::RulesPut { rule, previous_id });
    }

    pub(crate) fn rules_delete(&self, id: String) {
        let _ = self.commands.send(Command::RulesDelete(id));
    }

    pub(crate) fn setup_save(&self, key: SetupKey) {
        let _ = self.commands.send(Command::SetupSave(key));
    }

    pub(crate) fn config_set(&self, agents: Vec<AgentConfig>) {
        let _ = self.commands.send(Command::ConfigSet(agents));
    }

    pub(crate) fn bots(&self) {
        let _ = self.commands.send(Command::BotList);
    }

    pub(crate) fn bot_save(&self, bot: BotConfig) {
        let _ = self.commands.send(Command::BotSave(bot));
    }

    pub(crate) fn bot_delete(&self, bot_id: BotId) {
        let _ = self.commands.send(Command::BotDelete(bot_id));
    }

    pub(crate) fn bot_wake(&self, bot_id: BotId, prompt: Option<String>) {
        let _ = self.commands.send(Command::BotWake { bot_id, prompt });
    }

    pub(crate) fn bot_pause(&self, bot_id: BotId) {
        let _ = self.commands.send(Command::BotPause(bot_id));
    }

    pub(crate) fn bot_live_view(&self, bot_id: BotId, interactive: bool) {
        let _ = self.commands.send(Command::BotLiveView {
            bot_id,
            interactive,
        });
    }

    pub(crate) fn bot_release_takeover(&self, bot_id: BotId) {
        let _ = self.commands.send(Command::BotReleaseTakeover(bot_id));
    }

    pub(crate) fn services(&self) {
        let _ = self.commands.send(Command::Services);
    }

    pub(crate) fn service_logs(&self, id: String) {
        let _ = self.commands.send(Command::ServiceLogs(id));
    }

    pub(crate) fn service_stop(&self, id: String) {
        let _ = self.commands.send(Command::ServiceStop(id));
    }

    pub(crate) fn service_restart(&self, id: String) {
        let _ = self.commands.send(Command::ServiceRestart(id));
    }

    pub(crate) fn review_diff(&self, folder: String, id: String) {
        let _ = self.commands.send(Command::ReviewDiff { folder, id });
    }

    pub(crate) fn review_accept(&self, folder: String, id: String) {
        let _ = self.commands.send(Command::ReviewAccept { folder, id });
    }

    pub(crate) fn review_toss(&self, folder: String, id: String) {
        let _ = self.commands.send(Command::ReviewToss { folder, id });
    }

    pub(crate) fn reviews(&self, folder: String) {
        let _ = self.commands.send(Command::Reviews { folder });
    }

    pub(crate) fn jobs(&self) {
        let _ = self.commands.send(Command::Jobs);
    }

    pub(crate) fn run_job(&self, id: String) {
        let _ = self.commands.send(Command::JobRun(id));
    }

    pub(crate) fn pause_job(&self, id: String) {
        let _ = self.commands.send(Command::JobPause(id));
    }

    pub(crate) fn resume_job(&self, id: String) {
        let _ = self.commands.send(Command::JobResume(id));
    }

    pub(crate) fn save_job(&self, draft: JobSave) {
        let _ = self.commands.send(Command::JobSave(draft));
    }

    pub(crate) fn remove_job(&self, id: String) {
        let _ = self.commands.send(Command::JobRemove(id));
    }

    pub(crate) fn fs_list(&self, folder: String, path: String) {
        let _ = self.commands.send(Command::FsList { folder, path });
    }

    pub(crate) fn fs_read(&self, folder: String, path: String) {
        let _ = self.commands.send(Command::FsRead { folder, path });
    }

    pub(crate) fn fs_write(
        &self,
        folder: String,
        path: String,
        text: String,
        version: Option<String>,
    ) {
        let _ = self.commands.send(Command::FsWrite {
            folder,
            path,
            text,
            version,
        });
    }

    pub(crate) fn terminal_open(&self, folder: String, cols: u16, rows: u16) {
        let _ = self
            .commands
            .send(Command::TerminalOpen { folder, cols, rows });
    }

    pub(crate) fn terminal_write(&self, terminal_id: String, data: Vec<u8>) {
        let _ = self
            .commands
            .send(Command::TerminalWrite { terminal_id, data });
    }

    pub(crate) fn terminal_resize(&self, terminal_id: String, cols: u16, rows: u16) {
        let _ = self.commands.send(Command::TerminalResize {
            terminal_id,
            cols,
            rows,
        });
    }

    pub(crate) fn terminal_close(&self, terminal_id: String) {
        let _ = self.commands.send(Command::TerminalClose(terminal_id));
    }

    pub(crate) fn git_repos(&self, folder: String) {
        let _ = self.commands.send(Command::GitRepos { folder });
    }

    pub(crate) fn git_status(&self, folder: String, repo: String) {
        let _ = self.commands.send(Command::GitStatus { folder, repo });
    }

    pub(crate) fn git_stage(&self, folder: String, repo: String, paths: Vec<String>) {
        let _ = self.commands.send(Command::GitStage {
            folder,
            repo,
            paths,
        });
    }

    pub(crate) fn git_unstage(&self, folder: String, repo: String, paths: Vec<String>) {
        let _ = self.commands.send(Command::GitUnstage {
            folder,
            repo,
            paths,
        });
    }

    pub(crate) fn git_discard(&self, folder: String, repo: String, paths: Vec<String>) {
        let _ = self.commands.send(Command::GitDiscard {
            folder,
            repo,
            paths,
        });
    }

    pub(crate) fn git_diff(
        &self,
        folder: String,
        repo: String,
        path: String,
        staged: bool,
        sha: String,
    ) {
        let _ = self.commands.send(Command::GitDiff {
            folder,
            repo,
            path,
            staged,
            sha,
        });
    }

    pub(crate) fn git_commit(
        &self,
        folder: String,
        repo: String,
        message: String,
        amend: bool,
        stage_all: bool,
    ) {
        let _ = self.commands.send(Command::GitCommit {
            folder,
            repo,
            message,
            amend,
            stage_all,
        });
    }

    pub(crate) fn git_sync(&self, folder: String, repo: String) {
        let _ = self.commands.send(Command::GitSync { folder, repo });
    }

    pub(crate) fn git_fetch(&self, folder: String, repo: String) {
        let _ = self.commands.send(Command::GitFetch { folder, repo });
    }

    pub(crate) fn git_pull(&self, folder: String, repo: String) {
        let _ = self.commands.send(Command::GitPull { folder, repo });
    }

    pub(crate) fn git_push(&self, folder: String, repo: String) {
        let _ = self.commands.send(Command::GitPush { folder, repo });
    }

    pub(crate) fn git_branches(&self, folder: String, repo: String) {
        let _ = self.commands.send(Command::GitBranches { folder, repo });
    }

    pub(crate) fn git_checkout(&self, folder: String, repo: String, name: String, create: bool) {
        let _ = self.commands.send(Command::GitCheckout {
            folder,
            repo,
            name,
            create,
        });
    }

    pub(crate) fn git_graph(&self, folder: String, repo: String, filter: String) {
        let _ = self.commands.send(Command::GitGraph {
            folder,
            repo,
            filter,
        });
    }

    pub(crate) fn git_generate(&self, folder: String, repo: String) {
        let _ = self.commands.send(Command::GitGenerate { folder, repo });
    }
}

pub(crate) fn connect_loop(slot: Arc<Slot>, notes: Sender<Note>, path: PathBuf) {
    let mut reported_missing = false;
    loop {
        let connected = lock(&slot.client).is_some();
        if !connected {
            match Client::connect(&path).and_then(|client| {
                let started = client.session_start()?;
                Ok((client, started))
            }) {
                Ok((client, started)) => {
                    let client = Arc::new(client);
                    let session = started.session_id;
                    let default_project = started.project;
                    *lock(&slot.session) = Some(session.clone());
                    *lock(&slot.client) = Some(Arc::clone(&client));
                    reported_missing = false;
                    let _ = notes.send(Note::Status("Connected.".into()));
                    load_initial_session(&client, &session, default_project, &notes);
                }
                Err(error) => {
                    let missing = matches!(error, mancer_protocol::ProtocolError::Io { .. });
                    let text = if missing {
                        "The daemon socket is missing. Start mancerd.".to_string()
                    } else {
                        error.to_string()
                    };
                    if !reported_missing || !missing {
                        let _ = notes.send(Note::Status(text));
                    }
                    reported_missing = missing;
                    thread::sleep(Duration::from_millis(500));
                }
            }
        } else {
            let client = lock(&slot.client).clone();
            let Some(client) = client else {
                continue;
            };
            match client.wait_event(Duration::from_millis(200)) {
                Ok(Some(notice)) => {
                    let _ = notes.send(Note::Notice(notice));
                }
                Ok(None) => {}
                Err(_) => {
                    *lock(&slot.client) = None;
                    *lock(&slot.session) = None;
                    reported_missing = true;
                    let _ = notes.send(Note::Status(
                        "The daemon socket is missing. Start mancerd.".into(),
                    ));
                }
            }
        }
    }
}

pub(crate) fn load_initial_session(
    client: &Client,
    session: &SessionId,
    default_project: String,
    notes: &Sender<Note>,
) {
    let mut review_folder = valid_host_folder(&default_project).then(|| default_project.clone());
    match client.threads(session) {
        Ok(threads) => {
            let (opened, models) = if let Some(first) = threads.first() {
                let open_target = OpenTarget::from(first.target.clone());
                let opened = client
                    .open_thread(session, &open_target, first.folder.as_deref())
                    .map(|opened| fill_opened_log(client, session, opened))
                    .map_err(|error| error.to_string());
                if let Ok(opened_thread) = &opened
                    && let Some(folder) = opened_thread
                        .folder
                        .as_deref()
                        .filter(|folder| valid_host_folder(folder))
                {
                    review_folder = Some(folder.to_string());
                }
                let models = match &opened {
                    Ok(opened_thread) => Some(
                        client
                            .models(session, &opened_thread.target)
                            .map_err(|error| error.to_string()),
                    ),
                    Err(_) => None,
                };
                (Some(opened), models)
            } else {
                (None, None)
            };
            let _ = notes.send(Note::Loaded(Loaded {
                default_project,
                threads,
                opened,
                models,
            }));
        }
        Err(error) => {
            let _ = notes.send(Note::Status(error.to_string()));
        }
    }
    match client.bots(session) {
        Ok(bots) => {
            let _ = notes.send(Note::Bots(bots));
        }
        Err(error) => {
            let _ = notes.send(Note::CallFailed(error.to_string()));
        }
    }
    match client.approvals(session) {
        Ok(approvals) => {
            let _ = notes.send(Note::Approvals(approvals));
        }
        Err(error) => {
            let _ = notes.send(Note::CallFailed(error.to_string()));
        }
    }
    match client.questions(session) {
        Ok(questions) => {
            let _ = notes.send(Note::Questions(questions));
        }
        Err(error) => {
            let _ = notes.send(Note::CallFailed(error.to_string()));
        }
    }
    match client.config_get(session) {
        Ok(section) => {
            let _ = notes.send(Note::Agents(section));
        }
        Err(error) => {
            let _ = notes.send(Note::CallFailed(error.to_string()));
        }
    }
    match client.services(session) {
        Ok(services) => {
            let _ = notes.send(Note::Services(services));
        }
        Err(error) => {
            let _ = notes.send(Note::CallFailed(error.to_string()));
        }
    }
    match client.setup_status(session) {
        Ok(status) => {
            let _ = notes.send(Note::SetupStatus {
                key_present: status.key_present,
            });
        }
        Err(error) => {
            let _ = notes.send(Note::SetupFailed(error.to_string()));
        }
    }
    match client.features_get(session) {
        Ok(flags) => {
            let _ = notes.send(Note::Features(flags));
        }
        Err(error) => {
            let _ = notes.send(Note::FeaturesFailed(error.to_string()));
        }
    }
    match client.permissions_get(session) {
        Ok(mode) => {
            let _ = notes.send(Note::AskMode(mode));
        }
        Err(error) => {
            let _ = notes.send(Note::AskModeFailed(error.to_string()));
        }
    }
    match client.jobs(session) {
        Ok(jobs) => {
            let _ = notes.send(Note::Jobs(jobs));
        }
        Err(error) => {
            let _ = notes.send(Note::CallFailed(error.to_string()));
        }
    }
    if let Some(folder) = review_folder {
        match client.reviews(session, &folder) {
            Ok(rows) => {
                let _ = notes.send(Note::Reviews(rows));
            }
            Err(error) => {
                let _ = notes.send(Note::ReviewFailed {
                    id: String::new(),
                    message: error.to_string(),
                });
            }
        }
    }
}

pub(crate) fn command_loop(slot: Arc<Slot>, commands: Receiver<Command>, notes: Sender<Note>) {
    while let Ok(command) = commands.recv() {
        if ordered_terminal(&command) {
            run_command(&slot, command, &notes);
            continue;
        }
        let slot = Arc::clone(&slot);
        let notes = notes.clone();
        thread::spawn(move || run_command(&slot, command, &notes));
    }
}

fn ordered_terminal(command: &Command) -> bool {
    matches!(
        command,
        Command::TerminalOpen { .. }
            | Command::TerminalWrite { .. }
            | Command::TerminalResize { .. }
            | Command::TerminalClose(_)
    )
}

pub(crate) fn run_command(slot: &Slot, command: Command, notes: &Sender<Note>) {
    let client = lock(&slot.client).clone();
    let session = lock(&slot.session).clone();
    let (Some(client), Some(session)) = (client, session) else {
        let message = "The daemon has no session yet.".to_string();
        let note = match command {
            Command::Prompt { target, .. } | Command::Build { target, .. } => {
                Note::PromptFailed { target, message }
            }
            Command::Decide(request_id, _) => Note::DecideFailed {
                request_id,
                message,
            },
            Command::Answer(request_id, _) => Note::AnswerFailed {
                request_id,
                message,
            },
            Command::Open { ticket, .. } => Note::OpenFailed { ticket, message },
            Command::BotSave(_) | Command::BotDelete(_) => Note::BotFailed(message),
            Command::TerminalOpen { .. }
            | Command::TerminalWrite { .. }
            | Command::TerminalResize { .. }
            | Command::TerminalClose(_) => Note::TerminalFailed(message),
            _ => Note::CallFailed(message),
        };
        let _ = notes.send(note);
        return;
    };
    let note = match command {
        Command::Prompt {
            target,
            text,
            resume_user,
        } => match client.prompt_from(&session, &target, &text, resume_user) {
            Ok(()) => Note::PromptDone { target },
            Err(error) => Note::PromptFailed {
                target,
                message: error.to_string(),
            },
        },
        Command::Cancel { target } => match client.cancel(&session, &target) {
            Ok(()) => Note::Cancelled { target },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::Decide(request_id, decision) => {
            match client.decide(&session, &request_id, decision) {
                Ok(()) => Note::Decided {
                    request_id,
                    decision,
                },
                Err(error) => Note::DecideFailed {
                    request_id,
                    message: error.to_string(),
                },
            }
        }
        Command::Approvals => match client.approvals(&session) {
            Ok(rows) => Note::Approvals(rows),
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::Answer(request_id, answer) => {
            match client.answer(&session, &request_id, &answer) {
                Ok(()) => Note::Answered { request_id },
                Err(error) => Note::AnswerFailed {
                    request_id,
                    message: error.to_string(),
                },
            }
        }
        Command::Questions => match client.questions(&session) {
            Ok(rows) => Note::Questions(rows),
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::Open {
            target,
            folder,
            workspace,
            ticket,
        } => {
            match client.open_workspace(&session, &target, folder.as_deref(), workspace.as_ref()) {
                Ok(opened) => Note::Opened {
                    opened: fill_opened_log(&client, &session, opened),
                    ticket,
                },
                Err(error) => Note::OpenFailed {
                    ticket,
                    message: error.to_string(),
                },
            }
        }
        Command::Refresh => match client.threads(&session) {
            Ok(rows) => Note::Threads(rows),
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::Model { target, model } => match client.set_model(&session, &target, &model) {
            Ok(list) => Note::Models { target, list },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::Build {
            target,
            model,
            text,
        } => 'build: {
            if !model.is_empty() {
                match client.set_model(&session, &target, &model) {
                    Ok(list) => {
                        let _ = notes.send(Note::Models {
                            target: target.clone(),
                            list,
                        });
                    }
                    Err(error) => break 'build Note::CallFailed(error.to_string()),
                }
            }
            match client.prompt(&session, &target, &text) {
                Ok(()) => Note::PromptDone { target },
                Err(error) => Note::PromptFailed {
                    target,
                    message: error.to_string(),
                },
            }
        }
        Command::Thinking { target, level } => match client.set_thinking(&session, &target, &level)
        {
            Ok(()) => Note::Thinking { target, level },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::Models { target } => match client.models(&session, &target) {
            Ok(list) => Note::Models { target, list },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::Paths { folder, query } => match client.paths(&session, &folder, &query) {
            Ok(paths) => Note::Paths {
                folder,
                query,
                paths,
            },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::Delete { target } => match client.delete_thread(&session, &target) {
            Ok(opened) => Note::Deleted {
                target,
                opened: opened.map(|opened| fill_opened_log(&client, &session, opened)),
            },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::Clear { target } => match client.clear_thread(&session, &target) {
            Ok(opened) => Note::Cleared {
                previous: target,
                opened: fill_opened_log(&client, &session, opened),
            },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::ConfigGet => match client.config_get(&session) {
            Ok(section) => Note::Agents(section),
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::ConfigSet(agents) => match client.config_set(&session, &agents) {
            Ok(section) => Note::Agents(section),
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::FeaturesGet => match client.features_get(&session) {
            Ok(flags) => Note::Features(flags),
            Err(error) => Note::FeaturesFailed(error.to_string()),
        },
        Command::FeaturesSet(flags) => match client.features_set(&session, flags) {
            Ok(flags) => Note::Features(flags),
            Err(error) => Note::FeaturesFailed(error.to_string()),
        },
        Command::PermissionsGet => match client.permissions_get(&session) {
            Ok(mode) => Note::AskMode(mode),
            Err(error) => Note::AskModeFailed(error.to_string()),
        },
        Command::PermissionsSet(mode) => match client.permissions_set(&session, mode) {
            Ok(mode) => Note::AskMode(mode),
            Err(error) => Note::AskModeFailed(error.to_string()),
        },
        Command::RulesList => match client.rules_list(&session) {
            Ok(rules) => Note::Rules(rules),
            Err(error) => Note::RulesFailed(error.to_string()),
        },
        Command::RulesPut { rule, previous_id } => {
            match client.rules_put(&session, &rule, previous_id.as_deref()) {
                Ok(rules) => Note::Rules(rules),
                Err(error) => Note::RulesFailed(error.to_string()),
            }
        }
        Command::RulesDelete(id) => match client.rules_delete(&session, &id) {
            Ok(rules) => Note::Rules(rules),
            Err(error) => Note::RulesFailed(error.to_string()),
        },
        Command::SetupSave(key) => match client.setup_save_key(&session, &key) {
            Ok(status) => Note::SetupStatus {
                key_present: status.key_present,
            },
            Err(error) => Note::SetupFailed(error.to_string()),
        },
        Command::BotList => match client.bots(&session) {
            Ok(rows) => Note::Bots(rows),
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::BotSave(bot) => match client.bot_save(&session, &bot) {
            Ok(summary) => Note::BotSaved(summary),
            Err(error) => Note::BotFailed(error.to_string()),
        },
        Command::BotDelete(bot_id) => match client.bot_delete(&session, &bot_id) {
            Ok(()) => Note::BotDeleted(bot_id),
            Err(error) => Note::BotFailed(error.to_string()),
        },
        Command::BotWake { bot_id, prompt } => {
            match client.bot_wake(&session, &bot_id, prompt.as_deref()) {
                Ok(()) => match client.bots(&session) {
                    Ok(rows) => Note::Bots(rows),
                    Err(error) => Note::CallFailed(error.to_string()),
                },
                Err(error) => Note::CallFailed(error.to_string()),
            }
        }
        Command::BotPause(bot_id) => match client.bot_pause(&session, &bot_id) {
            Ok(()) => match client.bots(&session) {
                Ok(rows) => Note::Bots(rows),
                Err(error) => Note::CallFailed(error.to_string()),
            },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::BotLiveView {
            bot_id,
            interactive,
        } => match client.bot_live_view(&session, &bot_id, interactive) {
            Ok(opened) => {
                launch_browser(&opened.view_url);
                Note::LiveViewOpened { bot_id, opened }
            }
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::BotReleaseTakeover(bot_id) => {
            match client.bot_release_takeover(&session, &bot_id) {
                Ok(()) => Note::TakeoverReleased(bot_id),
                Err(error) => Note::CallFailed(error.to_string()),
            }
        }
        Command::Services => match client.services(&session) {
            Ok(rows) => Note::Services(rows),
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::ServiceLogs(id) => match client.service_logs(&session, &id) {
            Ok(text) => Note::ServiceLogs { id, text },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::ServiceStop(id) => match client.service_stop(&session, &id) {
            Ok(()) => match client.services(&session) {
                Ok(rows) => Note::Services(rows),
                Err(error) => Note::CallFailed(error.to_string()),
            },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::ServiceRestart(id) => match client.service_restart(&session, &id) {
            Ok(()) => match client.services(&session) {
                Ok(rows) => Note::Services(rows),
                Err(error) => Note::CallFailed(error.to_string()),
            },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::ReviewDiff { folder, id } => match client.review_diff(&session, &folder, &id) {
            Ok(text) => Note::ReviewDiff { id, text },
            Err(error) => Note::ReviewFailed {
                id,
                message: error.to_string(),
            },
        },
        Command::WorktreeGet => match client.worktree_config(&session) {
            Ok(config) => Note::Worktrees(config),
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::WorktreeCleanup => match client.worktree_cleanup(&session) {
            Ok(removed) => Note::WorktreeCleaned(removed),
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::ReviewAccept { folder, id } => {
            match client.review_accept(&session, &folder, &id) {
                Ok(_url) => match client.reviews(&session, &folder) {
                    Ok(rows) => Note::Reviews(rows),
                    Err(error) => Note::ReviewFailed {
                        id,
                        message: error.to_string(),
                    },
                },
                Err(error) => Note::ReviewFailed {
                    id,
                    message: error.to_string(),
                },
            }
        }
        Command::ReviewToss { folder, id } => match client.review_toss(&session, &folder, &id) {
            Ok(()) => match client.reviews(&session, &folder) {
                Ok(rows) => Note::Reviews(rows),
                Err(error) => Note::ReviewFailed {
                    id,
                    message: error.to_string(),
                },
            },
            Err(error) => Note::ReviewFailed {
                id,
                message: error.to_string(),
            },
        },
        Command::Reviews { folder } => match client.reviews(&session, &folder) {
            Ok(rows) => Note::Reviews(rows),
            Err(error) => Note::ReviewFailed {
                id: String::new(),
                message: error.to_string(),
            },
        },
        Command::Jobs => match client.jobs(&session) {
            Ok(rows) => Note::Jobs(rows),
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::JobRun(id) => match client.job_run(&session, &id) {
            Ok(()) => match client.jobs(&session) {
                Ok(rows) => Note::Jobs(rows),
                Err(error) => Note::CallFailed(error.to_string()),
            },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::JobPause(id) => match client.job_pause(&session, &id) {
            Ok(()) => match client.jobs(&session) {
                Ok(rows) => Note::Jobs(rows),
                Err(error) => Note::CallFailed(error.to_string()),
            },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::JobResume(id) => match client.job_resume(&session, &id) {
            Ok(()) => match client.jobs(&session) {
                Ok(rows) => Note::Jobs(rows),
                Err(error) => Note::CallFailed(error.to_string()),
            },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::JobSave(draft) => match client.job_save(&session, &draft) {
            Ok(()) => match client.jobs(&session) {
                Ok(rows) => Note::JobSaved(rows),
                Err(error) => Note::CallFailed(error.to_string()),
            },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::JobRemove(id) => match client.job_remove(&session, &id) {
            Ok(()) => match client.jobs(&session) {
                Ok(rows) => Note::JobSaved(rows),
                Err(error) => Note::CallFailed(error.to_string()),
            },
            Err(error) => Note::CallFailed(error.to_string()),
        },
        Command::FsList { folder, path } => match client.fs_list(&session, &folder, &path) {
            Ok(list) => Note::FsListed {
                root: list.root,
                path: list.path,
                entries: list.entries,
            },
            Err(error) => Note::FsFailed {
                path,
                message: error.to_string(),
            },
        },
        Command::FsRead { folder, path } => match client.fs_read(&session, &folder, &path) {
            Ok(file) => Note::FsRead(file),
            Err(error) => Note::FsFailed {
                path,
                message: error.to_string(),
            },
        },
        Command::FsWrite {
            folder,
            path,
            text,
            version,
        } => match client.fs_write(&session, &folder, &path, &text, version.as_deref()) {
            Ok(written) => Note::FsWritten(written),
            Err(error) => Note::FsFailed {
                path,
                message: error.to_string(),
            },
        },
        Command::TerminalOpen { folder, cols, rows } => {
            match client.terminal_open(&session, &folder, cols, rows) {
                Ok(opened) => Note::TerminalOpened {
                    terminal_id: opened.terminal_id,
                    cwd: opened.cwd,
                },
                Err(error) => Note::TerminalFailed(error.to_string()),
            }
        }
        Command::TerminalWrite { terminal_id, data } => {
            match client.terminal_write(&session, &terminal_id, &data) {
                Ok(()) => return,
                Err(error) => Note::TerminalFailed(error.to_string()),
            }
        }
        Command::TerminalResize {
            terminal_id,
            cols,
            rows,
        } => match client.terminal_resize(&session, &terminal_id, cols, rows) {
            Ok(()) => return,
            Err(error) => Note::TerminalFailed(error.to_string()),
        },
        Command::TerminalClose(terminal_id) => {
            match client.terminal_close(&session, &terminal_id) {
                Ok(()) => return,
                Err(error) => Note::TerminalFailed(error.to_string()),
            }
        }
        Command::GitRepos { folder } => match client.git_repos(&session, &folder) {
            Ok(list) => Note::GitRepos {
                folder,
                repos: list.repos,
            },
            Err(error) => Note::GitFailed {
                repo: String::new(),
                message: error.to_string(),
            },
        },
        Command::GitStatus { folder, repo } => {
            let result = client.git_status(&session, &folder, &repo);
            git_status_note(repo, result)
        }
        Command::GitStage {
            folder,
            repo,
            paths,
        } => {
            let result = client.git_stage(&session, &folder, &repo, &paths);
            git_status_note(repo, result)
        }
        Command::GitUnstage {
            folder,
            repo,
            paths,
        } => {
            let result = client.git_unstage(&session, &folder, &repo, &paths);
            git_status_note(repo, result)
        }
        Command::GitDiscard {
            folder,
            repo,
            paths,
        } => {
            let result = client.git_discard(&session, &folder, &repo, &paths);
            git_status_note(repo, result)
        }
        Command::GitDiff {
            folder,
            repo,
            path,
            staged,
            sha,
        } => match client.git_diff(&session, &folder, &repo, &path, staged, &sha) {
            Ok(diff) => Note::GitDiff(diff),
            Err(error) => Note::GitFailed {
                repo,
                message: error.to_string(),
            },
        },
        Command::GitCommit {
            folder,
            repo,
            message,
            amend,
            stage_all,
        } => {
            let result = client.git_commit(&session, &folder, &repo, &message, amend, stage_all);
            git_status_note(repo, result)
        }
        Command::GitSync { folder, repo } => {
            let result = client.git_sync(&session, &folder, &repo);
            git_status_note(repo, result)
        }
        Command::GitFetch { folder, repo } => {
            let result = client.git_fetch(&session, &folder, &repo);
            git_status_note(repo, result)
        }
        Command::GitPull { folder, repo } => {
            let result = client.git_pull(&session, &folder, &repo);
            git_status_note(repo, result)
        }
        Command::GitPush { folder, repo } => {
            let result = client.git_push(&session, &folder, &repo);
            git_status_note(repo, result)
        }
        Command::GitBranches { folder, repo } => {
            match client.git_branches(&session, &folder, &repo) {
                Ok(list) => Note::GitBranches(list),
                Err(error) => Note::GitFailed {
                    repo,
                    message: error.to_string(),
                },
            }
        }
        Command::GitCheckout {
            folder,
            repo,
            name,
            create,
        } => {
            let result = client.git_checkout(&session, &folder, &repo, &name, create);
            git_status_note(repo, result)
        }
        Command::GitGraph {
            folder,
            repo,
            filter,
        } => match client.git_graph(&session, &folder, &repo, &filter) {
            Ok(graph) => Note::GitGraph(graph),
            Err(error) => Note::GitFailed {
                repo,
                message: error.to_string(),
            },
        },
        Command::GitGenerate { folder, repo } => {
            match client.git_generate_commit_message(&session, &folder, &repo) {
                Ok(message) => Note::GitMessage(message),
                Err(error) => Note::GitFailed {
                    repo,
                    message: error.to_string(),
                },
            }
        }
    };
    let _ = notes.send(note);
}

fn git_status_note(
    repo: String,
    result: Result<mancer_protocol::GitStatus, mancer_protocol::ProtocolError>,
) -> Note {
    match result {
        Ok(status) => Note::GitStatus(status),
        Err(error) => Note::GitFailed {
            repo,
            message: error.to_string(),
        },
    }
}

/// Accept only bounded `http://` and `https://` URLs with no whitespace or control characters.
pub(crate) fn safe_browser_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.len() > 2048
        || trimmed
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        Some(trimmed.to_string())
    } else {
        None
    }
}

fn launch_browser(raw_url: &str) {
    let Some(url) = safe_browser_url(raw_url) else {
        return;
    };
    #[cfg(not(test))]
    {
        let _ = thread::Builder::new()
            .name("mancer-open-url".to_string())
            .spawn(move || {
                open_url_blocking(&url);
            });
    }
    #[cfg(test)]
    {
        let _ = url;
    }
}

#[cfg(not(test))]
fn open_url_blocking(url: &str) {
    use std::process::{Command as ProcessCommand, Stdio};
    let programs: [&str; 2] = if cfg!(target_os = "macos") {
        ["open", "xdg-open"]
    } else {
        ["xdg-open", "open"]
    };
    for program in programs {
        let status = ProcessCommand::new(program)
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if status.is_ok() {
            break;
        }
    }
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

/// `session/open` returns only the tail of the thread log.
fn log_tail_missing_start(opened: &OpenedThread) -> bool {
    opened.records.first().is_some_and(|record| record.seq > 1)
}

fn fill_opened_log(client: &Client, session: &SessionId, opened: OpenedThread) -> OpenedThread {
    if !matches!(opened.target, TurnSource::Agent { .. }) {
        return opened;
    }
    let target = opened.target.clone();
    fill_opened_log_with(opened, |after, limit| {
        client
            .thread_log(session, &target, after, limit)
            .map_err(|error| error.to_string())
    })
}

fn fill_opened_log_with(
    mut opened: OpenedThread,
    mut fetch: impl FnMut(u64, u32) -> Result<ThreadLogPage, String>,
) -> OpenedThread {
    if !log_tail_missing_start(&opened) {
        return opened;
    }
    let Ok(records) = read_full_log(&mut fetch, opened.log_seq) else {
        return opened;
    };
    let Some(tail_start) = opened.records.first().map(|record| record.seq) else {
        return opened;
    };
    if records
        .first()
        .is_some_and(|record| record.seq <= tail_start)
    {
        opened.records = records;
    }
    opened
}

fn read_full_log(
    fetch: &mut impl FnMut(u64, u32) -> Result<ThreadLogPage, String>,
    head: u64,
) -> Result<Vec<LogRecord>, String> {
    const MAX_PAGES: usize = 4096;
    let mut records = Vec::new();
    let mut after = 0_u64;
    for _ in 0..MAX_PAGES {
        let page = fetch(after, MAX_LOG_PAGE as u32)?;
        let Some(last) = page.records.last() else {
            break;
        };
        let next = last.seq;
        records.extend(page.records);
        if next <= after || next >= page.head || (head > 0 && next >= head) {
            break;
        }
        after = next;
    }
    Ok(records)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mancer_protocol::{LogKind, LogRecord};

    #[test]
    fn safe_browser_url_allows_only_clean_http_links() {
        assert_eq!(
            safe_browser_url("http://127.0.0.1:42000/view").as_deref(),
            Some("http://127.0.0.1:42000/view")
        );
        assert_eq!(
            safe_browser_url("https://localhost:8443/live").as_deref(),
            Some("https://localhost:8443/live")
        );
        assert!(safe_browser_url("--evil-flag").is_none());
        assert!(safe_browser_url("file:///etc/passwd").is_none());
        assert!(safe_browser_url("javascript:alert(1)").is_none());
        assert!(safe_browser_url("http://127.0.0.1/has space").is_none());
        assert!(safe_browser_url("").is_none());
        assert!(safe_browser_url("   ").is_none());
        assert!(safe_browser_url("data:text/html,hi").is_none());
        assert_eq!(
            safe_browser_url("  HTTPS://Example.com/a  ").as_deref(),
            Some("HTTPS://Example.com/a")
        );
    }

    #[test]
    fn terminal_command_without_session_reports_terminal_failed() {
        let slot = Slot {
            client: Mutex::new(None),
            session: Mutex::new(None),
        };
        let (tx, rx) = std::sync::mpsc::channel();
        run_command(
            &slot,
            Command::TerminalOpen {
                folder: "/tmp".to_string(),
                cols: 80,
                rows: 24,
            },
            &tx,
        );
        assert!(matches!(rx.recv(), Ok(Note::TerminalFailed(_))));
    }

    fn sample_record(seq: u64, kind: LogKind, text: &str) -> LogRecord {
        LogRecord {
            seq,
            actor: if kind == LogKind::User {
                "user".to_string()
            } else {
                "harn".to_string()
            },
            kind,
            text: text.to_string(),
            tool_id: if kind == LogKind::Tool {
                format!("tool-{seq}")
            } else {
                String::new()
            },
            paths: Vec::new(),
            commit: String::new(),
            parent: 0,
            changes: Vec::new(),
        }
    }

    fn opened_with(records: Vec<LogRecord>, log_seq: u64) -> OpenedThread {
        OpenedThread {
            target: TurnSource::Agent {
                agent: "harn".to_string(),
                thread_id: "t-hotdog".to_string(),
            },
            folder: None,
            title: "use multiple agents and research hot dogs".to_string(),
            updated_at: String::new(),
            model: String::new(),
            thinking: String::new(),
            levels: Vec::new(),
            models: Vec::new(),
            lines: Vec::new(),
            commands: Vec::new(),
            plan: Vec::new(),
            plan_title: String::new(),
            plan_body: String::new(),
            usage: None,
            records,
            log_seq,
        }
    }

    #[test]
    fn a_reopened_tail_loads_the_user_message_from_earlier_pages() {
        let opened = opened_with(
            vec![
                sample_record(201, LogKind::Tool, "hotdog-market"),
                sample_record(202, LogKind::Assistant, "Research is done."),
            ],
            202,
        );
        assert!(log_tail_missing_start(&opened));
        let filled = fill_opened_log_with(opened, |after, _limit| {
            let records = match after {
                0 => vec![
                    sample_record(
                        1,
                        LogKind::User,
                        "use multiple agents and research hot dogs",
                    ),
                    sample_record(2, LogKind::Assistant, "I’ll split the research."),
                ],
                2 => vec![
                    sample_record(201, LogKind::Tool, "hotdog-market"),
                    sample_record(202, LogKind::Assistant, "Research is done."),
                ],
                _ => Vec::new(),
            };
            Ok(ThreadLogPage { records, head: 202 })
        });
        assert_eq!(filled.records[0].kind, LogKind::User);
        assert_eq!(
            filled.records[0].text,
            "use multiple agents and research hot dogs"
        );
        assert_eq!(filled.records.last().map(|row| row.seq), Some(202));
    }

    #[test]
    fn a_complete_open_does_not_fetch_the_log_again() {
        let opened = opened_with(
            vec![
                sample_record(1, LogKind::User, "hi"),
                sample_record(2, LogKind::Assistant, "hello"),
            ],
            2,
        );
        let mut fetches = 0;
        let filled = fill_opened_log_with(opened, |_, _| {
            fetches += 1;
            Ok(ThreadLogPage {
                records: Vec::new(),
                head: 2,
            })
        });
        assert_eq!(fetches, 0);
        assert_eq!(filled.records[0].text, "hi");
    }

    #[test]
    fn a_failed_log_page_keeps_the_open_tail() {
        let opened = opened_with(vec![sample_record(201, LogKind::Assistant, "later")], 201);
        let filled = fill_opened_log_with(opened, |_, _| Err("socket closed".to_string()));
        assert_eq!(filled.records.len(), 1);
        assert_eq!(filled.records[0].seq, 201);
    }
}
