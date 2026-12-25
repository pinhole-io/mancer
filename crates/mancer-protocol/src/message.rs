use std::collections::BTreeMap;
use std::fmt;
use std::path::{Component, Path};
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize};

use crate::error::ProtocolError;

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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveViewOpened {
    pub ws_url: String,
    pub view_url: String,
    pub width: u32,
    pub height: u32,
    pub interactive: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TurnSource {
    Agent { agent: String, thread_id: String },
    Bot { bot_id: BotId, thread_id: String },
    Chief { thread_id: String },
}

impl TurnSource {
    pub fn thread_id(&self) -> &str {
        match self {
            Self::Agent { thread_id, .. }
            | Self::Bot { thread_id, .. }
            | Self::Chief { thread_id } => thread_id,
        }
    }

    pub fn is_valid(&self) -> bool {
        match self {
            Self::Agent { agent, thread_id } => {
                valid_agent_name(agent) && valid_thread_id(thread_id)
            }
            Self::Bot { bot_id, thread_id } => {
                valid_bot_id(bot_id.as_str()) && valid_thread_id(thread_id)
            }
            Self::Chief { thread_id } => valid_thread_id(thread_id),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OpenTarget {
    Agent {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread_id: Option<String>,
    },
    Bot {
        bot_id: BotId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread_id: Option<String>,
    },
    Chief {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread_id: Option<String>,
    },
}

impl From<TurnSource> for OpenTarget {
    fn from(source: TurnSource) -> Self {
        match source {
            TurnSource::Agent { agent, thread_id } => Self::Agent {
                agent: Some(agent),
                thread_id: Some(thread_id),
            },
            TurnSource::Bot { bot_id, thread_id } => Self::Bot {
                bot_id,
                thread_id: Some(thread_id),
            },
            TurnSource::Chief { thread_id } => Self::Chief {
                thread_id: Some(thread_id),
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RequestSource {
    Agent { agent: String, thread_id: String },
    Bot { bot_id: BotId, thread_id: String },
    Chief { thread_id: String },
    Mcp { caller: String },
}

impl From<TurnSource> for RequestSource {
    fn from(source: TurnSource) -> Self {
        match source {
            TurnSource::Agent { agent, thread_id } => Self::Agent { agent, thread_id },
            TurnSource::Bot { bot_id, thread_id } => Self::Bot { bot_id, thread_id },
            TurnSource::Chief { thread_id } => Self::Chief { thread_id },
        }
    }
}

impl RequestSource {
    pub fn as_turn_source(&self) -> Option<TurnSource> {
        match self {
            Self::Agent { agent, thread_id } => Some(TurnSource::Agent {
                agent: agent.clone(),
                thread_id: thread_id.clone(),
            }),
            Self::Bot { bot_id, thread_id } => Some(TurnSource::Bot {
                bot_id: bot_id.clone(),
                thread_id: thread_id.clone(),
            }),
            Self::Chief { thread_id } => Some(TurnSource::Chief {
                thread_id: thread_id.clone(),
            }),
            Self::Mcp { .. } => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionStarted {
    pub session_id: SessionId,
    pub project: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    Read,
    Edit,
    Execute,
    Fetch,
}

impl ToolKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Edit => "edit",
            Self::Execute => "execute",
            Self::Fetch => "fetch",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    Allow,
    AllowAlways,
    Deny,
}

impl Decision {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::AllowAlways => "allow_always",
            Self::Deny => "deny",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryMarker {
    Injected,
    Saved,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionRequest {
    pub id: RequestId,
    pub source: RequestSource,
    pub kind: ToolKind,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource: Option<String>,
    #[serde(default)]
    pub input: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_unix: Option<u64>,
    #[serde(default)]
    pub requires_human: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalList {
    pub approvals: Vec<PermissionRequest>,
}

/// One choice on a boolean or select `ask_user` question.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionChoice {
    pub value: String,
    pub label: String,
}

/// One `ask_user` question. The turn waits until the user answers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionRequest {
    pub id: RequestId,
    pub source: RequestSource,
    pub prompt: String,
    /// Empty for a text question. Two or more entries for boolean or select.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<QuestionChoice>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionList {
    pub questions: Vec<QuestionRequest>,
}

/// The user's reply to a waiting text question.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuestionAnswer {
    Text(String),
    Cancel,
}

/// Returns whether `prompt` is a question the desk may show.
#[must_use]
pub fn valid_question_prompt(prompt: &str) -> bool {
    !prompt.is_empty() && prompt.len() <= MAX_QUESTION_PROMPT && !prompt.as_bytes().contains(&0)
}

/// Returns whether `answer` is a text reply Harn will accept.
#[must_use]
pub fn valid_question_answer(answer: &str) -> bool {
    !answer.is_empty()
        && answer.len() <= MAX_QUESTION_ANSWER
        && !answer.as_bytes().contains(&0)
        && !answer.chars().any(char::is_control)
}

/// Returns whether `label` is a choice label the desk may show.
#[must_use]
pub fn valid_question_choice_label(label: &str) -> bool {
    !label.is_empty() && label.len() <= MAX_QUESTION_CHOICE_LABEL && !label.as_bytes().contains(&0)
}

/// Returns whether `choices` is a boolean or select list the desk may show.
#[must_use]
pub fn valid_question_choices(choices: &[QuestionChoice]) -> bool {
    if choices.len() < 2 || choices.len() > MAX_QUESTION_CHOICES {
        return false;
    }
    let mut seen = std::collections::BTreeSet::new();
    choices.iter().all(|choice| {
        valid_question_answer(&choice.value)
            && choice.value.len() <= MAX_QUESTION_CHOICE_VALUE
            && valid_question_choice_label(&choice.label)
            && seen.insert(choice.value.as_str())
    })
}

/// Returns whether `answer` is valid for this waiting question.
#[must_use]
pub fn valid_question_reply(choices: &[QuestionChoice], answer: &str) -> bool {
    if choices.is_empty() {
        return valid_question_answer(answer);
    }
    valid_question_choices(choices) && choices.iter().any(|choice| choice.value == answer)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadRow {
    pub target: TurnSource,
    pub title: String,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    /// True when this thread has a turn in progress.
    /// A missing field means the thread is idle.
    #[serde(default, skip_serializing_if = "is_false")]
    pub busy: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadList {
    pub threads: Vec<ThreadRow>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineRole {
    User,
    Assistant,
    Thinking,
    Tool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptLine {
    pub role: LineRole,
    pub text: String,
}

fn u64_is_zero(value: &u64) -> bool {
    *value == 0
}

/// One kind of record in a thread log.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogKind {
    User,
    Assistant,
    Thinking,
    Tool,
    Files,
    Comment,
    Checkpoint,
}

/// One file an agent changed in a tool call.
///
/// `path` is relative to the thread folder. `diff` is a unified diff, or a
/// short note when the change is too large to show.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FileChange {
    pub path: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub diff: String,
}

/// One ordered change in an agent thread.
///
/// `parent` is the seq a comment refers to. Zero means the comment has no parent.
/// `commit` is a git object id for a file checkpoint. Empty for a message.
/// `changes` lists files a tool call edited. Empty for every other kind.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogRecord {
    pub seq: u64,
    pub actor: String,
    pub kind: LogKind,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tool_id: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub commit: String,
    #[serde(default, skip_serializing_if = "u64_is_zero")]
    pub parent: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<FileChange>,
}

/// A page of a thread log.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadLogPage {
    pub records: Vec<LogRecord>,
    pub head: u64,
}

/// The tree a rewind restored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadRewind {
    pub seq: u64,
    pub commit: String,
}

/// A worktree mounted again from an archive ref.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadMount {
    pub folder: String,
    pub review_id: String,
}

/// One slash command advertised by an ACP agent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlashCommand {
    pub name: String,
    pub description: String,
    /// Placeholder for the text after the command name. Empty when the agent sent none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hint: String,
}

/// Context window usage reported by the agent for one thread.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextUsage {
    pub used: u64,
    pub size: u64,
    /// Last-call prompt tokens. Absent when the agent did not report them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<u64>,
    /// Last-call cached prompt tokens. Absent when the agent did not report them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenedThread {
    pub target: TurnSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub updated_at: String,
    pub model: String,
    pub thinking: String,
    #[serde(default)]
    pub levels: Vec<String>,
    #[serde(default)]
    pub models: Vec<String>,
    pub lines: Vec<TranscriptLine>,
    /// Slash commands from the ACP agent. Empty for the chief, a bot, and HTTP Harn.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<SlashCommand>,
    /// Latest plan for this thread. Empty when the agent has not sent one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub plan: Vec<PlanStep>,
    /// Title of the latest plan. Empty when the update had no title.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub plan_title: String,
    /// Markdown body of the latest plan. Empty when the update had no document.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub plan_body: String,
    /// Latest context window usage for this thread. `None` when the agent has not reported it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<ContextUsage>,
    /// Tail of the thread log. Empty when the thread has no log yet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub records: Vec<LogRecord>,
    /// Highest seq in the log. Zero when the log is empty.
    #[serde(default, skip_serializing_if = "u64_is_zero")]
    pub log_seq: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeletedThread {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opened: Option<OpenedThread>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentConfig {
    pub name: String,
    pub argv: Vec<String>,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub error: String,
}

fn default_feature_on() -> bool {
    true
}

/// Which subsystems the daemon runs.
///
/// A missing field is on. The window and the daemon share this value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeatureFlags {
    #[serde(default = "default_feature_on")]
    pub services: bool,
    #[serde(default = "default_feature_on")]
    pub reviews: bool,
    #[serde(default = "default_feature_on")]
    pub jobs: bool,
    #[serde(default = "default_feature_on")]
    pub bots: bool,
}

impl Default for FeatureFlags {
    fn default() -> Self {
        Self {
            services: true,
            reviews: true,
            jobs: true,
            bots: true,
        }
    }
}

/// Which tool kinds still open a permission card.
///
/// `Everything` keeps the Lua ask. A missing value is `Everything`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AskMode {
    #[default]
    Everything,
    Files,
    Network,
    FilesAndNetwork,
    AllowAll,
}

impl AskMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Everything => "everything",
            Self::Files => "files",
            Self::Network => "network",
            Self::FilesAndNetwork => "files_and_network",
            Self::AllowAll => "allow_all",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "everything" => Some(Self::Everything),
            "files" => Some(Self::Files),
            "network" => Some(Self::Network),
            "files_and_network" => Some(Self::FilesAndNetwork),
            "allow_all" => Some(Self::AllowAll),
            _ => None,
        }
    }

    /// Whether this mode still asks for `kind`.
    pub fn asks(self, kind: ToolKind) -> bool {
        match self {
            Self::Everything => true,
            Self::Files => kind == ToolKind::Edit,
            Self::Network => kind == ToolKind::Fetch,
            Self::FilesAndNetwork => matches!(kind, ToolKind::Edit | ToolKind::Fetch),
            Self::AllowAll => false,
        }
    }
}

/// How a prompt rule joins the model prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleApply {
    /// The body joins every prompt.
    Always,
    /// The model follows the rule when the description fits.
    Choice,
    /// The body joins when an `@path` matches.
    Paths,
}

impl RuleApply {
    /// Wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Always => "always",
            Self::Choice => "choice",
            Self::Paths => "paths",
        }
    }

    /// Parse a wire name.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "always" => Some(Self::Always),
            "choice" => Some(Self::Choice),
            "paths" => Some(Self::Paths),
            _ => None,
        }
    }
}

/// One prompt rule on the desk.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptRule {
    /// File id.
    pub id: String,
    /// How the rule joins the prompt.
    pub mode: RuleApply,
    /// When a choice rule fits.
    pub description: String,
    /// Globs for a path rule.
    pub paths: Vec<String>,
    /// Rule text.
    pub body: String,
    /// `true` when the desk can save this file.
    pub editable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSection {
    pub section: String,
    #[serde(default)]
    pub from_cli: bool,
    pub agents: Vec<AgentConfig>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelList {
    pub current: String,
    pub thinking: String,
    pub models: Vec<String>,
    #[serde(default)]
    pub levels: Vec<String>,
    /// Reasoning levels for each catalog id. Empty on older servers.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub catalog_levels: BTreeMap<String, Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathList {
    pub paths: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceStatus {
    pub id: String,
    pub name: String,
    pub state: String,
    pub port: u16,
    pub on_crash: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceList {
    pub services: Vec<ServiceStatus>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceLogs {
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewRow {
    pub id: String,
    pub branch: String,
    pub path: String,
    pub base_ref: String,
    #[serde(default)]
    pub repos: Vec<String>,
    #[serde(default)]
    pub pr_url: String,
}

/// How a new thread uses the project folder.
///
/// `prompt` is the first message when the client already has it.
/// The daemon names a `branch` mode tree from that text before the agent starts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspacePlan {
    pub mode: String,
    #[serde(default)]
    pub base: String,
    #[serde(default)]
    pub start_from_origin: bool,
    #[serde(default)]
    pub branch: String,
    #[serde(default)]
    pub repos: Vec<String>,
    #[serde(default)]
    pub prompt: String,
}

fn default_worktree_prefix() -> String {
    "mancer".to_string()
}

fn default_worktree_submodules() -> String {
    "init".to_string()
}

fn default_keep_dirty() -> bool {
    true
}

/// Worktree policy from `mancer.worktrees`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeConfig {
    #[serde(default = "default_worktree_mode")]
    pub default_mode: String,
    #[serde(default)]
    pub dir: String,
    #[serde(default = "default_worktree_prefix")]
    pub prefix: String,
    #[serde(default)]
    pub on_create: Vec<String>,
    #[serde(default)]
    pub allow_project_scripts: bool,
    #[serde(default = "default_worktree_submodules")]
    pub submodules: String,
    #[serde(default)]
    pub delete_with_thread: bool,
    #[serde(default)]
    pub delete_merged: bool,
    #[serde(default)]
    pub idle_days: u32,
    #[serde(default)]
    pub settle_days: u32,
    #[serde(default)]
    pub delete_unchanged: bool,
    #[serde(default = "default_keep_dirty")]
    pub keep_dirty: bool,
}

fn default_worktree_mode() -> String {
    "folder".to_string()
}

impl Default for WorktreeConfig {
    fn default() -> Self {
        Self {
            default_mode: default_worktree_mode(),
            dir: String::new(),
            prefix: default_worktree_prefix(),
            on_create: Vec::new(),
            allow_project_scripts: false,
            submodules: default_worktree_submodules(),
            delete_with_thread: false,
            delete_merged: false,
            idle_days: 0,
            settle_days: 0,
            delete_unchanged: false,
            keep_dirty: true,
        }
    }
}

impl WorktreeConfig {
    pub fn cleanup_enabled(&self) -> bool {
        self.delete_with_thread
            || self.delete_merged
            || self.idle_days > 0
            || self.settle_days > 0
            || self.delete_unchanged
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewList {
    pub reviews: Vec<ReviewRow>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewDiff {
    pub diff: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobStatus {
    pub id: String,
    pub name: String,
    pub when: String,
    pub next: String,
    pub last_result: String,
    pub paused: bool,
    pub owner: String,
    pub created_by: String,
    pub session: String,
    pub kind: String,
    pub catch_up: String,
    pub overlap: String,
    pub rate: String,
    pub prompt: String,
    pub project: String,
    #[serde(default)]
    pub agent: String,
    #[serde(default)]
    pub worktree: bool,
    pub managed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobSave {
    pub name: String,
    pub when: String,
    pub catch_up: String,
    pub overlap: String,
    pub rate: String,
    pub prompt: String,
    pub project: String,
    pub agent: String,
    pub worktree: bool,
    pub previous: String,
}

fn run_done() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobRun {
    pub name: String,
    pub at: String,
    pub message: String,
    #[serde(default)]
    pub response: String,
    #[serde(default)]
    pub thread: String,
    #[serde(default)]
    pub agent: String,
    #[serde(default = "run_done")]
    pub done: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobList {
    pub jobs: Vec<JobStatus>,
    #[serde(default)]
    pub runs: Vec<JobRun>,
}

/// A directory entry or a file entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FsEntryKind {
    Dir,
    File,
}

/// One row in a directory listing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsEntry {
    pub name: String,
    pub path: String,
    pub kind: FsEntryKind,
    pub size: u64,
}

/// A directory under the requested folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsListing {
    pub root: String,
    pub path: String,
    pub entries: Vec<FsEntry>,
}

/// A text file and the version the daemon read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsFile {
    pub path: String,
    pub text: String,
    pub version: String,
}

/// The version written by `fs/write`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsWritten {
    pub path: String,
    pub version: String,
}

/// One step in an agent plan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanStep {
    pub content: String,
    /// `high`, `medium`, or `low`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub priority: String,
    /// `pending`, `in_progress`, or `completed`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub status: String,
}

/// The socket accepts at most this many plan steps.
pub const MAX_PLAN_ENTRIES: usize = 200;

/// Each plan step keeps at most this many characters.
pub const MAX_PLAN_CONTENT: usize = 500;

/// A plan title keeps at most this many characters.
pub const MAX_PLAN_TITLE: usize = 200;

/// A plan document keeps at most this many characters.
pub const MAX_PLAN_BODY: usize = 24_000;

/// Trim `text` and keep at most `max` characters.
#[must_use]
pub fn clip_plan_text(text: &str, max: usize) -> String {
    text.trim().chars().take(max).collect()
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl PlanStep {
    /// Drop an empty step, cap the list, and clip each line.
    ///
    /// An unknown priority becomes `medium`. An unknown status becomes `pending`.
    #[must_use]
    pub fn bound(entries: impl IntoIterator<Item = Self>) -> Vec<Self> {
        entries
            .into_iter()
            .filter_map(Self::checked)
            .take(MAX_PLAN_ENTRIES)
            .collect()
    }

    fn checked(step: Self) -> Option<Self> {
        let content = clip_plan(&step.content);
        if content.is_empty() {
            return None;
        }
        Some(Self {
            content,
            priority: plan_priority(&step.priority),
            status: plan_status(&step.status),
        })
    }
}

fn clip_plan(text: &str) -> String {
    text.chars().take(MAX_PLAN_CONTENT).collect()
}

fn plan_priority(value: &str) -> String {
    match value {
        "high" => "high".to_string(),
        "low" => "low".to_string(),
        _ => "medium".to_string(),
    }
}

fn plan_status(value: &str) -> String {
    match value {
        "in_progress" => "in_progress".to_string(),
        "completed" => "completed".to_string(),
        _ => "pending".to_string(),
    }
}

/// A live terminal in a host folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalOpened {
    pub terminal_id: String,
    pub cwd: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerNotice {
    TurnStarted {
        source: TurnSource,
        /// Prompt that started the turn. Empty for a turn the desk already showed.
        #[serde(default)]
        text: String,
    },
    Assistant {
        source: TurnSource,
        text: String,
    },
    Thinking {
        source: TurnSource,
        text: String,
    },
    Tool {
        source: TurnSource,
        id: String,
        text: String,
        input: String,
        output: String,
        /// Files this call edited. Empty for a tool that did not report a diff.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        changes: Vec<FileChange>,
    },
    Memory {
        source: TurnSource,
        marker: MemoryMarker,
        text: String,
    },
    /// Context window usage reported by the agent for one thread.
    Usage {
        source: TurnSource,
        used: u64,
        size: u64,
        /// Last-call prompt tokens. Absent when the agent did not report them.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt: Option<u64>,
        /// Last-call cached prompt tokens. Absent when the agent did not report them.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cached: Option<u64>,
    },
    TurnEnded {
        source: TurnSource,
    },
    Error {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<TurnSource>,
        message: String,
    },
    PermissionRequested {
        request: PermissionRequest,
    },
    ApprovalResolved {
        request_id: RequestId,
        decision: Decision,
    },
    QuestionRequested {
        request: QuestionRequest,
    },
    QuestionResolved {
        request_id: RequestId,
    },
    BotChanged {
        bot: BotSummary,
    },
    TakeoverRequested {
        bot_id: BotId,
        thread_id: String,
        reason: String,
        view_url: String,
        ws_url: String,
    },
    Service {
        id: String,
        name: String,
        state: String,
        on_crash: String,
    },
    Job {
        id: String,
    },
    Review {
        id: String,
    },
    TerminalOutput {
        terminal_id: String,
        data: String,
    },
    TerminalExit {
        terminal_id: String,
        code: i32,
    },
    /// The plan for one thread.
    ///
    /// A non-empty `entries` list replaces the to-dos. A non-empty `body` replaces
    /// the document. An empty list and an empty body, with both flags false, clears
    /// the plan. `replace_body` stores `body` even when it is empty. `replace_steps`
    /// stores `entries` even when the list is empty.
    Plan {
        source: TurnSource,
        entries: Vec<PlanStep>,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        title: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        body: String,
        /// Store `body` even when it is empty.
        #[serde(default, skip_serializing_if = "is_false")]
        replace_body: bool,
        /// Store `entries` even when the list is empty.
        #[serde(default, skip_serializing_if = "is_false")]
        replace_steps: bool,
    },
    /// Slash commands for one thread. A later event replaces the list.
    Commands {
        source: TurnSource,
        commands: Vec<SlashCommand>,
    },
    /// Lua files that failed to load. An empty list clears the warning.
    LuaConfig {
        issues: Vec<String>,
    },
}

/// Whether a model key is already configured. The value is never the key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupStatus {
    /// True when the environment or the private file has a key.
    #[serde(default)]
    pub key_present: bool,
}

/// Which key the setup flow saves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SetupProvider {
    /// `OPENAI_API_KEY`.
    OpenAi,
    /// `SUPERGLUE_GATEWAY_URL` and `SUPERGLUE_GATEWAY_KEY`.
    Gateway,
}

/// A key the daemon may store. The error text does not include the key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SetupKey {
    pub provider: SetupProvider,
    pub api_key: String,
    pub base_url: Option<String>,
}

/// Check a setup key. The error does not include the submitted key.
pub fn parse_setup_key(
    provider: &str,
    api_key: &str,
    base_url: Option<&str>,
) -> Result<SetupKey, &'static str> {
    let api_key = api_key.trim();
    if api_key.is_empty() {
        return Err("the key is empty");
    }
    if api_key.len() > MAX_API_KEY_BYTES {
        return Err("the key is too long");
    }
    if api_key
        .chars()
        .any(|ch| ch.is_control() || ch == '=' || ch.is_whitespace())
    {
        return Err("the key is not valid");
    }
    match provider {
        "openai" => Ok(SetupKey {
            provider: SetupProvider::OpenAi,
            api_key: api_key.to_string(),
            base_url: None,
        }),
        "gateway" => {
            let url = base_url.unwrap_or("").trim();
            if url.is_empty() {
                return Err("the gateway URL is empty");
            }
            if url.len() > MAX_API_KEY_BYTES
                || url
                    .chars()
                    .any(|ch| ch.is_control() || ch.is_whitespace() || ch == '@')
            {
                return Err("the gateway URL is not allowed");
            }
            Ok(SetupKey {
                provider: SetupProvider::Gateway,
                api_key: api_key.to_string(),
                base_url: Some(url.to_string()),
            })
        }
        _ => Err("the provider is not allowed"),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        FileChange, LogKind, LogRecord, MAX_PLAN_CONTENT, PlanStep, ServerNotice, SetupStatus,
        ThreadRow, parse_setup_key,
    };

    #[test]
    fn a_missing_setup_flag_means_no_key() {
        let status: SetupStatus =
            serde_json::from_str("{}").unwrap_or_else(|error| panic!("{error}"));
        assert!(!status.key_present);
    }

    #[test]
    fn a_long_key_is_rejected_without_the_key() {
        let key = "k".repeat(513);
        let error = match parse_setup_key("openai", &key, None) {
            Ok(_) => panic!("long key"),
            Err(error) => error,
        };
        assert_eq!(error, "the key is too long");
        assert!(!error.contains(&key));
    }

    #[test]
    fn a_thread_row_without_busy_is_idle() {
        let raw = r#"{"target":{"kind":"agent","agent":"harn","thread_id":"t1"},"title":"Fix"}"#;
        let row: ThreadRow = serde_json::from_str(raw).unwrap_or_else(|error| panic!("{error}"));
        assert!(!row.busy);
        let busy = ThreadRow { busy: true, ..row };
        let stored = serde_json::to_string(&busy).unwrap_or_else(|error| panic!("{error}"));
        assert!(stored.contains("\"busy\":true"));
    }

    #[test]
    fn a_tool_event_without_changes_decodes_as_empty() {
        let raw = r#"{"type":"tool","source":{"kind":"agent","agent":"harn","thread_id":"t1"},"id":"c","text":"Edit","input":"","output":""}"#;
        let notice: ServerNotice =
            serde_json::from_str(raw).unwrap_or_else(|error| panic!("{error}"));
        let ServerNotice::Tool { changes, .. } = notice else {
            panic!("the event was not a tool");
        };
        assert!(changes.is_empty());
    }

    #[test]
    fn a_log_record_without_changes_decodes_as_empty() {
        let raw = r#"{"seq":1,"actor":"harn","kind":"tool","text":"Edit","tool_id":"c"}"#;
        let record: LogRecord = serde_json::from_str(raw).unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(record.kind, LogKind::Tool);
        assert!(record.changes.is_empty());
        let stored = LogRecord {
            seq: 2,
            actor: "harn".to_string(),
            kind: LogKind::Tool,
            text: "Edit".to_string(),
            tool_id: "c".to_string(),
            paths: Vec::new(),
            commit: String::new(),
            parent: 0,
            changes: vec![FileChange {
                path: "src/main.rs".to_string(),
                diff: "+ok\n".to_string(),
            }],
        };
        let again: LogRecord = serde_json::from_str(
            &serde_json::to_string(&stored).unwrap_or_else(|error| panic!("{error}")),
        )
        .unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(again.changes[0].path, "src/main.rs");
    }

    #[test]
    fn a_plan_event_round_trips_and_a_missing_plan_is_empty() {
        let notice = ServerNotice::Plan {
            source: super::TurnSource::Agent {
                agent: "harn".to_string(),
                thread_id: "t1".to_string(),
            },
            entries: vec![PlanStep {
                content: "Add the route".to_string(),
                priority: "high".to_string(),
                status: "pending".to_string(),
            }],
            title: "Add the route".to_string(),
            body: "# Add the route\n\n## Overview\n\nShip the route.\n".to_string(),
            replace_body: false,
            replace_steps: false,
        };
        let raw = serde_json::to_string(&notice).unwrap_or_else(|error| panic!("{error}"));
        let again: ServerNotice =
            serde_json::from_str(&raw).unwrap_or_else(|error| panic!("{error}"));
        let ServerNotice::Plan {
            entries,
            title,
            body,
            replace_body,
            replace_steps,
            ..
        } = again
        else {
            panic!("the event was not a plan");
        };
        assert_eq!(entries[0].content, "Add the route");
        assert_eq!(entries[0].priority, "high");
        assert_eq!(title, "Add the route");
        assert!(body.contains("## Overview"));
        assert!(!replace_body);
        assert!(!replace_steps);
        let bare: ServerNotice = serde_json::from_str(
            r#"{"type":"plan","source":{"kind":"agent","agent":"harn","thread_id":"t1"},"entries":[]}"#,
        )
        .unwrap_or_else(|error| panic!("{error}"));
        let ServerNotice::Plan {
            replace_body,
            replace_steps,
            entries,
            ..
        } = bare
        else {
            panic!("the event was not a plan");
        };
        assert!(entries.is_empty());
        assert!(!replace_body);
        assert!(!replace_steps);
        let opened: super::OpenedThread = serde_json::from_str(
            r#"{"target":{"kind":"agent","agent":"harn","thread_id":"t1"},"model":"m","thinking":"none","lines":[]}"#,
        )
        .unwrap_or_else(|error| panic!("{error}"));
        assert!(opened.plan.is_empty());
        assert!(opened.plan_title.is_empty());
        assert!(opened.plan_body.is_empty());
        let bounded = PlanStep::bound([
            PlanStep {
                content: String::new(),
                priority: String::new(),
                status: String::new(),
            },
            PlanStep {
                content: "x".repeat(MAX_PLAN_CONTENT + 8),
                priority: "nope".to_string(),
                status: "skipped".to_string(),
            },
        ]);
        assert_eq!(bounded.len(), 1);
        assert_eq!(bounded[0].content.chars().count(), MAX_PLAN_CONTENT);
        assert_eq!(bounded[0].priority, "medium");
        assert_eq!(bounded[0].status, "pending");
    }

    #[test]
    fn context_usage_notice_and_opened_thread_round_trip() -> Result<(), serde_json::Error> {
        let notice = ServerNotice::Usage {
            source: super::TurnSource::Agent {
                agent: "harn".to_string(),
                thread_id: "t1".to_string(),
            },
            used: 68_000,
            size: 200_000,
            prompt: Some(16_950),
            cached: Some(15_104),
        };
        let encoded = serde_json::to_string(&notice)?;
        let decoded: ServerNotice = serde_json::from_str(&encoded)?;
        assert_eq!(decoded, notice);

        let bare: super::OpenedThread = serde_json::from_str(
            r#"{"target":{"kind":"agent","agent":"harn","thread_id":"t1"},"model":"m","thinking":"none","lines":[]}"#,
        )?;
        assert_eq!(bare.usage, None);

        let with_usage: super::OpenedThread = serde_json::from_str(
            r#"{"target":{"kind":"agent","agent":"harn","thread_id":"t1"},"model":"m","thinking":"none","lines":[],"usage":{"used":68000,"size":200000}}"#,
        )?;
        assert_eq!(
            with_usage.usage,
            Some(super::ContextUsage {
                used: 68_000,
                size: 200_000,
                prompt: None,
                cached: None,
            })
        );

        let with_cache: super::OpenedThread = serde_json::from_str(
            r#"{"target":{"kind":"agent","agent":"harn","thread_id":"t1"},"model":"m","thinking":"none","lines":[],"usage":{"used":16950,"size":1000000,"prompt":16950,"cached":15104}}"#,
        )?;
        assert_eq!(
            with_cache.usage,
            Some(super::ContextUsage {
                used: 16_950,
                size: 1_000_000,
                prompt: Some(16_950),
                cached: Some(15_104),
            })
        );
        Ok(())
    }
}
