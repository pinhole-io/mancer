use serde::{Deserialize, Serialize};

use crate::error::ProtocolError;

pub const METHOD_START: &str = "session/start";
pub const METHOD_PROMPT: &str = "session/prompt";
pub const METHOD_DECIDE: &str = "session/decide";
pub const METHOD_THREADS: &str = "session/threads";
pub const METHOD_OPEN: &str = "session/open";
pub const METHOD_MODELS: &str = "session/models";
pub const METHOD_MODEL: &str = "session/model";
pub const METHOD_THINKING: &str = "session/thinking";
pub const METHOD_PATHS: &str = "session/paths";
pub const METHOD_DELETE: &str = "session/delete";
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
pub const METHOD_JOB_LIST: &str = "job/list";
pub const METHOD_JOB_RUN: &str = "job/run";
pub const METHOD_JOB_PAUSE: &str = "job/pause";
pub const METHOD_JOB_RESUME: &str = "job/resume";
pub const METHOD_JOB_SAVE: &str = "job/save";
pub const METHOD_JOB_REMOVE: &str = "job/remove";
pub const METHOD_CONFIG_GET: &str = "config/get";
pub const METHOD_CONFIG_SET: &str = "config/set";
pub const METHOD_EVENT: &str = "session/event";
pub const METHOD_FS_LIST: &str = "fs/list";
pub const METHOD_FS_READ: &str = "fs/read";
pub const METHOD_FS_WRITE: &str = "fs/write";
pub const METHOD_TERMINAL_OPEN: &str = "terminal/open";
pub const METHOD_TERMINAL_WRITE: &str = "terminal/write";
pub const METHOD_TERMINAL_RESIZE: &str = "terminal/resize";
pub const METHOD_TERMINAL_CLOSE: &str = "terminal/close";

/// Most bytes in one workspace path.
pub const MAX_FS_PATH: usize = 1_024;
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
    if value.is_empty() || value.len() > 128 || value.contains(['\n', '\r']) {
        return Err(ProtocolError::Message(format!("invalid {label}")));
    }
    Ok(value)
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
    Deny,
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
    pub kind: ToolKind,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadRow {
    pub id: String,
    pub preview: String,
    pub updated_at: String,
    #[serde(default)]
    pub agent: String,
    #[serde(default)]
    pub folder: String,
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenedThread {
    pub id: String,
    pub preview: String,
    pub updated_at: String,
    pub model: String,
    pub thinking: String,
    #[serde(default)]
    pub levels: Vec<String>,
    #[serde(default)]
    pub models: Vec<String>,
    pub lines: Vec<TranscriptLine>,
    #[serde(default)]
    pub agent: String,
    #[serde(default)]
    pub folder: String,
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
    pub managed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobSave {
    pub name: String,
    pub when: String,
    pub catch_up: String,
    pub overlap: String,
    pub rate: String,
    pub prompt: String,
    pub project: String,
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

/// A directory under the active thread folder.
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

/// A live terminal in the active thread folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalOpened {
    pub terminal_id: String,
    pub cwd: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerNotice {
    Assistant {
        text: String,
    },
    PermissionRequested {
        request: PermissionRequest,
    },
    Memory {
        marker: MemoryMarker,
        text: String,
    },
    TurnEnded,
    Error {
        message: String,
    },
    Thinking {
        text: String,
    },
    Tool {
        id: String,
        text: String,
        input: String,
        output: String,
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
}
