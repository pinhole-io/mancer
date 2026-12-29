use super::plan::{default_feature_on, u64_is_zero};
use super::*;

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
