use super::plan::is_false;
use super::*;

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
