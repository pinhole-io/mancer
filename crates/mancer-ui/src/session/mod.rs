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
    RequestId, ReviewRow, ServerNotice, ServiceRestart, ServiceStatus, SessionId, SetupKey,
    ThreadLogPage, ThreadRow, TurnSource, WorkspacePlan, WorktreeConfig, valid_host_folder,
};

mod bot;
mod command;
mod git;
mod log;
mod run;
mod run_git_command;
mod run_settings_command;
mod terminal;

pub(crate) use command::{Command, Slot};
pub(crate) use git::{command_loop, lock, safe_browser_url};
use git::{git_status_note, launch_browser};
use log::fill_opened_log;
#[cfg(test)]
use log::{fill_opened_log_with, log_tail_missing_start};
pub(crate) use run::run_command;
pub(crate) use terminal::connect_loop;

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

#[cfg(test)]
mod tests;
