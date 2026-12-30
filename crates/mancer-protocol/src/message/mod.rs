use std::collections::BTreeMap;
use std::fmt;
use std::path::{Component, Path};
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize};

use crate::error::ProtocolError;

mod job;
mod plan;
mod server_notice;
mod thread;
mod types;

pub use job::{
    AgentSection, FsEntry, FsEntryKind, FsFile, FsListing, FsWritten, JobList, JobRun, JobSave,
    JobStatus, ModelList, PathList, PlanStep, ReviewDiff, ReviewList, ReviewRow, ServiceList,
    ServiceLogs, ServiceRestart, ServiceStatus, SetupKey, SetupProvider, SetupStatus,
    TerminalOpened, WorkspacePlan, WorktreeConfig,
};
#[cfg(test)]
pub use plan::MAX_PLAN_CONTENT;
pub use plan::{
    MAX_PLAN_BODY, MAX_PLAN_ENTRIES, MAX_PLAN_TITLE, clip_plan_text, parse_setup_key,
    valid_question_answer, valid_question_choice_label, valid_question_choices,
    valid_question_prompt, valid_question_reply,
};
pub use server_notice::ServerNotice;
pub use thread::{
    AgentConfig, AskMode, ContextUsage, DeletedThread, FeatureFlags, FileChange, LineRole, LogKind,
    LogRecord, OpenedThread, PromptRule, RuleApply, SlashCommand, ThreadLogPage, ThreadMount,
    ThreadRewind, TranscriptLine,
};
pub use types::{
    ApprovalList, Decision, LiveViewOpened, MemoryMarker, OpenTarget, PermissionRequest,
    QuestionAnswer, QuestionChoice, QuestionList, QuestionRequest, RequestSource, SessionStarted,
    ThreadList, ThreadRow, ToolKind, TurnSource,
};

pub const METHOD_START: &str = "session/start";
pub const METHOD_PROMPT: &str = "session/prompt";
pub const METHOD_CANCEL: &str = "session/cancel";
pub const METHOD_DECIDE: &str = "session/decide";
pub const METHOD_ANSWER: &str = "session/answer";
pub const METHOD_APPROVAL_LIST: &str = "approval/list";
pub const METHOD_QUESTION_LIST: &str = "question/list";
/// Harn rejects a longer `ask_user` prompt.
pub const MAX_QUESTION_PROMPT: usize = 16 * 1024;
/// Harn rejects a longer `ask_user` answer.
pub const MAX_QUESTION_ANSWER: usize = 16 * 1024;
/// Harn rejects more select options than this.
pub const MAX_QUESTION_CHOICES: usize = 64;
/// Harn rejects a longer select value.
pub const MAX_QUESTION_CHOICE_VALUE: usize = 256;
/// Harn rejects a longer select label.
pub const MAX_QUESTION_CHOICE_LABEL: usize = 4 * 1024;
pub const METHOD_THREADS: &str = "session/threads";
pub const METHOD_OPEN: &str = "session/open";
pub const METHOD_MODELS: &str = "session/models";
pub const METHOD_MODEL: &str = "session/model";
pub const METHOD_THINKING: &str = "session/thinking";
pub const METHOD_PATHS: &str = "session/paths";
pub const METHOD_DELETE: &str = "session/delete";
pub const METHOD_CLEAR: &str = "session/clear";
pub const METHOD_SERVICE_LIST: &str = "service/list";
pub const METHOD_SERVICE_LOGS: &str = "service/logs";
pub const METHOD_SERVICE_START: &str = "service/start";
pub const METHOD_SERVICE_STOP: &str = "service/stop";
pub const METHOD_SERVICE_RESTART: &str = "service/restart";
pub const METHOD_SERVICE_PERSIST: &str = "service/persist";
pub const METHOD_SERVICE_SET: &str = "service/set";
pub const METHOD_REVIEW_LIST: &str = "review/list";
pub const METHOD_REVIEW_DIFF: &str = "review/diff";
pub const METHOD_REVIEW_ACCEPT: &str = "review/accept";
pub const METHOD_REVIEW_TOSS: &str = "review/toss";
pub const METHOD_WORKTREE_GET: &str = "worktree/get";
pub const METHOD_WORKTREE_CLEANUP: &str = "worktree/cleanup";
pub const METHOD_JOB_LIST: &str = "job/list";
pub const METHOD_JOB_RUN: &str = "job/run";
pub const METHOD_JOB_PAUSE: &str = "job/pause";
pub const METHOD_JOB_RESUME: &str = "job/resume";
pub const METHOD_JOB_SAVE: &str = "job/save";
pub const METHOD_JOB_REMOVE: &str = "job/remove";
pub const METHOD_BOT_LIST: &str = "bot/list";
pub const METHOD_BOT_SAVE: &str = "bot/save";
pub const METHOD_BOT_DELETE: &str = "bot/delete";
pub const METHOD_BOT_WAKE: &str = "bot/wake";
pub const METHOD_BOT_PAUSE: &str = "bot/pause";
pub const METHOD_BOT_LIVE_VIEW: &str = "bot/live_view";
pub const METHOD_BOT_RELEASE_TAKEOVER: &str = "bot/release_takeover";
pub const METHOD_CONFIG_GET: &str = "config/get";
pub const METHOD_CONFIG_SET: &str = "config/set";
pub const METHOD_FEATURES_GET: &str = "features/get";
pub const METHOD_FEATURES_SET: &str = "features/set";
pub const METHOD_PERMISSIONS_GET: &str = "permissions/get";
pub const METHOD_PERMISSIONS_SET: &str = "permissions/set";
pub const METHOD_RULES_LIST: &str = "rules/list";
pub const METHOD_RULES_PUT: &str = "rules/put";
pub const METHOD_RULES_DELETE: &str = "rules/delete";
pub const METHOD_SETUP_STATUS: &str = "setup/status";
pub const METHOD_SETUP_SAVE_KEY: &str = "setup/save_key";
pub const MAX_API_KEY_BYTES: usize = 512;
pub const METHOD_EVENT: &str = "session/event";
pub const METHOD_FS_LIST: &str = "fs/list";
pub const METHOD_FS_READ: &str = "fs/read";
pub const METHOD_FS_WRITE: &str = "fs/write";
pub const METHOD_TERMINAL_OPEN: &str = "terminal/open";
pub const METHOD_TERMINAL_WRITE: &str = "terminal/write";
pub const METHOD_TERMINAL_RESIZE: &str = "terminal/resize";
pub const METHOD_TERMINAL_CLOSE: &str = "terminal/close";
pub const METHOD_GIT_REPOS: &str = "git/repos";
pub const METHOD_GIT_STATUS: &str = "git/status";
pub const METHOD_GIT_STAGE: &str = "git/stage";
pub const METHOD_GIT_UNSTAGE: &str = "git/unstage";
pub const METHOD_GIT_DISCARD: &str = "git/discard";
pub const METHOD_GIT_DIFF: &str = "git/diff";
pub const METHOD_GIT_COMMIT: &str = "git/commit";
pub const METHOD_GIT_SYNC: &str = "git/sync";
pub const METHOD_GIT_FETCH: &str = "git/fetch";
pub const METHOD_GIT_PULL: &str = "git/pull";
pub const METHOD_GIT_PUSH: &str = "git/push";
pub const METHOD_GIT_BRANCHES: &str = "git/branches";
pub const METHOD_GIT_CHECKOUT: &str = "git/checkout";
pub const METHOD_GIT_GRAPH: &str = "git/graph";
pub const METHOD_GIT_GENERATE_COMMIT_MESSAGE: &str = "git/generate_commit_message";
pub const METHOD_THREAD_LOG: &str = "thread/log";
pub const METHOD_THREAD_REWIND: &str = "thread/rewind";
pub const METHOD_THREAD_COMMENT: &str = "thread/comment";
pub const METHOD_THREAD_MOUNT: &str = "thread/mount";

/// Most characters in one log text field.
pub const MAX_LOG_TEXT: usize = 8_000;
/// Most records `session/open` and `thread/log` return.
pub const MAX_LOG_PAGE: usize = 200;

/// Most bytes in one workspace path.
pub const MAX_FS_PATH: usize = 1_024;
/// Most bytes in one host folder path.
pub const MAX_HOST_FOLDER: usize = 4_096;
/// Most bytes in one file read or write.
pub const MAX_FS_BYTES: usize = 512 * 1_024;
/// Most decoded bytes in one terminal write.
pub const MAX_TERMINAL_WRITE: usize = 64 * 1_024;
/// Smallest terminal grid.
pub const MIN_TERMINAL_COLS: u16 = 2;
pub const MIN_TERMINAL_ROWS: u16 = 2;
/// Largest terminal grid.
pub const MAX_TERMINAL_COLS: u16 = 500;
pub const MAX_TERMINAL_ROWS: u16 = 200;

/// Most agents one daemon runs at once.
pub const MAX_AGENTS: usize = 16;
/// Most arguments one agent program takes.
pub const MAX_AGENT_ARGS: usize = 32;
/// Most bytes in one agent argument.
pub const MAX_AGENT_ARG_BYTES: usize = 256;

/// A name is 1–32 characters from `a-z`, `0-9`, and `-`.
pub fn valid_agent_name(name: &str) -> bool {
    (1..=32).contains(&name.len())
        && name
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-')
}

/// A bot id is 1–32 characters from `a-z`, `0-9`, and `-`, excluding reserved names.
pub fn valid_bot_id(id: &str) -> bool {
    valid_agent_name(id) && !matches!(id, "owner" | "chief" | "mine")
}

/// A job target is `"mine"`, `"chief"`, a valid agent name, or `"bot:<bot_id>"`.
pub fn valid_job_target(target: &str) -> bool {
    if let Some(bot_id) = target.strip_prefix("bot:") {
        return valid_bot_id(bot_id);
    }
    target == "mine" || target == "chief" || (valid_agent_name(target) && target != "owner")
}

/// A thread id is 1–128 bytes with no NUL or newline.
pub fn valid_thread_id(id: &str) -> bool {
    (1..=128).contains(&id.len()) && !id.contains(['\0', '\n', '\r'])
}

/// A host folder is a non-empty absolute path with no `..` segment, NUL, or newline.
pub fn valid_host_folder(folder: &str) -> bool {
    if folder.is_empty()
        || folder.len() > MAX_HOST_FOLDER
        || folder.contains(['\0', '\n', '\r'])
        || !Path::new(folder).is_absolute()
    {
        return false;
    }
    !Path::new(folder)
        .components()
        .any(|part| matches!(part, Component::ParentDir))
}

/// A workspace path is relative, has no `.` or `..` segment, and has no NUL.
pub fn valid_workspace_path(path: &str) -> bool {
    if path.len() > MAX_FS_PATH || path.contains(['\0', '\n', '\r']) {
        return false;
    }
    if path.starts_with('/') || path.starts_with('\\') {
        return false;
    }
    !path
        .split(['/', '\\'])
        .any(|part| part == "." || part == "..")
}

/// A terminal id is 1–32 ASCII letters or digits.
pub fn valid_terminal_id(id: &str) -> bool {
    (1..=32).contains(&id.len()) && id.chars().all(|ch| ch.is_ascii_alphanumeric())
}

/// A terminal grid stays inside the protocol limits.
pub fn valid_terminal_grid(cols: u16, rows: u16) -> bool {
    (MIN_TERMINAL_COLS..=MAX_TERMINAL_COLS).contains(&cols)
        && (MIN_TERMINAL_ROWS..=MAX_TERMINAL_ROWS).contains(&rows)
}

/// An argument is 1–256 bytes and has no NUL or newline.
pub fn valid_agent_word(word: &str) -> bool {
    (1..=MAX_AGENT_ARG_BYTES).contains(&word.len()) && !word.contains(['\0', '\n', '\r'])
}

/// The file name of `program`, kept as a valid agent name.
pub fn agent_name_from_program(program: &str) -> Option<String> {
    let file = program.rsplit(['/', '\\']).next().unwrap_or(program);
    let mut name = String::new();
    for ch in file.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_lowercase() || lower.is_ascii_digit() || lower == '-' {
            name.push(lower);
            if name.len() == 32 {
                break;
            }
        }
    }
    valid_agent_name(&name).then_some(name)
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SessionId(String);

impl SessionId {
    pub fn new(value: impl Into<String>) -> Result<Self, ProtocolError> {
        parse_id(value.into(), "session id").map(Self)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RequestId(String);

impl RequestId {
    pub fn new(value: impl Into<String>) -> Result<Self, ProtocolError> {
        parse_id(value.into(), "request id").map(Self)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn parse_id(value: String, label: &str) -> Result<String, ProtocolError> {
    if value.is_empty() || value.len() > 128 || value.contains(['\0', '\n', '\r']) {
        return Err(ProtocolError::Message(format!("invalid {label}")));
    }
    Ok(value)
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub struct BotId(String);

impl BotId {
    pub fn new(value: impl Into<String>) -> Result<Self, ProtocolError> {
        let value = value.into();
        if !valid_bot_id(&value) {
            return Err(ProtocolError::Message("invalid bot id".to_string()));
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for BotId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for BotId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for BotId {
    type Err = ProtocolError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::new(s)
    }
}

impl<'de> Deserialize<'de> for BotId {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Self::new(raw).map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotVmMode {
    Coding,
    Browser,
    Hybrid,
}

impl BotVmMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Coding => "coding",
            Self::Browser => "browser",
            Self::Hybrid => "hybrid",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum BotPresence {
    Idle,
    BootingVm,
    Working,
    WaitingApproval,
    HumanTakeover { view_url: String, reason: String },
    Sleeping { wake_unix: u64, note: String },
    Failed { error: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotConfig {
    pub id: BotId,
    pub name: String,
    #[serde(default)]
    pub role_prompt: String,
    pub vm_mode: BotVmMode,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub thinking: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_id: Option<String>,
    #[serde(default)]
    pub credential_aliases: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotSummary {
    pub config: BotConfig,
    pub presence: BotPresence,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotList {
    pub bots: Vec<BotSummary>,
}

#[cfg(test)]
mod tests;
