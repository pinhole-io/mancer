use super::plan::is_false;
use super::*;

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
