use super::*;

pub(crate) enum Work {
    Prompt(PromptJob),
    Cancel {
        session_id: Option<String>,
        done: CancelReply,
    },
    Desk(desk::DeskJob),
}

pub(crate) type ReadySlot = Arc<Mutex<Option<oneshot::Sender<Result<(), AcpError>>>>>;

pub(crate) enum Feed {
    Idle,
    Prompt(UpdateSink),
    Capture,
}

pub(crate) struct FeedBox {
    pub(crate) mode: Feed,
    pub(crate) captured: Vec<AgentUpdate>,
}

pub(crate) struct OpenSession {
    pub(crate) id: Option<SessionId>,
    pub(crate) options: Vec<agent_client_protocol::v1::schema::SessionConfigOption>,
    /// The agent advertised `sessionCapabilities.delete` at initialize.
    pub(crate) delete: bool,
    /// Session ids removed here after the agent refused `session/delete`.
    pub(crate) dropped: HashSet<String>,
    /// Standing instructions. Sent only when `send_system` is true.
    pub(crate) system: String,
    pub(crate) send_system: bool,
}

pub(crate) struct SessionPolicy {
    pub(crate) system: String,
    pub(crate) offers_system_prompt: bool,
}

pub(crate) struct DriveSpec {
    pub(crate) cwd: PathBuf,
    pub(crate) mcp: Option<McpCommand>,
    pub(crate) system: String,
    pub(crate) policy: Arc<Mutex<SessionPolicy>>,
    pub(crate) commands: watch::Sender<Vec<desk::AcpCommand>>,
}

impl OpenSession {
    pub(crate) fn system_text(&self) -> Option<&str> {
        if self.send_system {
            Some(self.system.as_str())
        } else {
            None
        }
    }
}
