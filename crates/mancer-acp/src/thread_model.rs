use super::desk_ask::{lock, pin_ask_mode};
use super::launch_command::acp_message;
use super::types::{Feed, FeedBox, OpenSession};
use super::*;

impl AgentHandle {
    pub fn threads(&self) -> Result<Vec<AcpThread>, AcpError> {
        match self.desk(desk::DeskOp::Threads)? {
            desk::DeskOut::Threads(rows) => Ok(rows),
            _ => Err(AcpError::Message("the thread list was empty".to_string())),
        }
    }

    pub async fn threads_async(&self) -> Result<Vec<AcpThread>, AcpError> {
        match self.desk_async(desk::DeskOp::Threads).await? {
            desk::DeskOut::Threads(rows) => Ok(rows),
            _ => Err(AcpError::Message("the thread list was empty".to_string())),
        }
    }

    /// The open thread. Creates one when none is open.
    pub fn ensure_thread(&self) -> Result<String, AcpError> {
        match self.desk(desk::DeskOp::Ensure)? {
            desk::DeskOut::Thread(id) => Ok(id),
            _ => Err(AcpError::Message("the thread did not open".to_string())),
        }
    }

    pub async fn ensure_thread_async(&self) -> Result<String, AcpError> {
        match self.desk_async(desk::DeskOp::Ensure).await? {
            desk::DeskOut::Thread(id) => Ok(id),
            _ => Err(AcpError::Message("the thread did not open".to_string())),
        }
    }

    pub fn open(&self, id: Option<&str>, folder: &std::path::Path) -> Result<AcpOpened, AcpError> {
        let id = id.map(str::to_string).filter(|id| !id.is_empty());
        match self.desk(desk::DeskOp::Open {
            id,
            folder: folder.to_path_buf(),
        })? {
            desk::DeskOut::Opened(opened) => Ok(opened),
            _ => Err(AcpError::Message("the thread did not open".to_string())),
        }
    }

    pub async fn open_async(
        &self,
        id: Option<&str>,
        folder: &std::path::Path,
    ) -> Result<AcpOpened, AcpError> {
        let id = id.map(str::to_string).filter(|id| !id.is_empty());
        match self
            .desk_async(desk::DeskOp::Open {
                id,
                folder: folder.to_path_buf(),
            })
            .await?
        {
            desk::DeskOut::Opened(opened) => Ok(opened),
            _ => Err(AcpError::Message("the thread did not open".to_string())),
        }
    }

    pub fn models(&self) -> Result<AcpModels, AcpError> {
        match self.desk(desk::DeskOp::Models)? {
            desk::DeskOut::Models(models) => Ok(models),
            _ => Err(AcpError::Message("the model list was empty".to_string())),
        }
    }

    pub async fn models_async(&self) -> Result<AcpModels, AcpError> {
        match self.desk_async(desk::DeskOp::Models).await? {
            desk::DeskOut::Models(models) => Ok(models),
            _ => Err(AcpError::Message("the model list was empty".to_string())),
        }
    }

    pub fn set_model(&self, model: &str) -> Result<AcpModels, AcpError> {
        match self.desk(desk::DeskOp::Model(model.to_string()))? {
            desk::DeskOut::Models(models) => Ok(models),
            _ => Err(AcpError::Message("the model was not set".to_string())),
        }
    }

    pub async fn set_model_async(&self, model: &str) -> Result<AcpModels, AcpError> {
        match self
            .desk_async(desk::DeskOp::Model(model.to_string()))
            .await?
        {
            desk::DeskOut::Models(models) => Ok(models),
            _ => Err(AcpError::Message("the model was not set".to_string())),
        }
    }

    pub fn set_thinking(&self, level: &str) -> Result<(), AcpError> {
        match self.desk(desk::DeskOp::Thinking(level.to_string()))? {
            desk::DeskOut::Levels => Ok(()),
            _ => Err(AcpError::Message(
                "the thinking level was not set".to_string(),
            )),
        }
    }

    pub async fn set_thinking_async(&self, level: &str) -> Result<(), AcpError> {
        match self
            .desk_async(desk::DeskOp::Thinking(level.to_string()))
            .await?
        {
            desk::DeskOut::Levels => Ok(()),
            _ => Err(AcpError::Message(
                "the thinking level was not set".to_string(),
            )),
        }
    }

    pub fn delete(&self, id: &str) -> Result<Option<AcpOpened>, AcpError> {
        match self.desk(desk::DeskOp::Delete(id.to_string()))? {
            desk::DeskOut::MaybeOpened(opened) => Ok(opened),
            _ => Err(AcpError::Message("the thread was not deleted".to_string())),
        }
    }

    pub async fn delete_async(&self, id: &str) -> Result<Option<AcpOpened>, AcpError> {
        match self
            .desk_async(desk::DeskOp::Delete(id.to_string()))
            .await?
        {
            desk::DeskOut::MaybeOpened(opened) => Ok(opened),
            _ => Err(AcpError::Message("the thread was not deleted".to_string())),
        }
    }
}

pub(crate) async fn create_thread(
    connection: &agent_client_protocol::v1::ConnectionTo<agent_client_protocol::Agent>,
    cwd: &Path,
    mcp: Option<&McpCommand>,
    feed: &Mutex<FeedBox>,
    open: &mut OpenSession,
    commands: &watch::Sender<Vec<desk::AcpCommand>>,
) -> Result<AcpOpened, AcpError> {
    {
        let mut feed = lock(feed);
        feed.captured.clear();
        feed.mode = Feed::Capture;
    }
    let _ = commands.send(Vec::new());
    let created = connection
        .send_request(new_session_request(cwd, mcp, open.system_text()))
        .block_task()
        .await
        .map_err(acp_message);
    let captured = {
        let mut feed = lock(feed);
        feed.mode = Feed::Idle;
        std::mem::take(&mut feed.captured)
    };
    let created = created?;
    let options = created.config_options.unwrap_or_default();
    let id = created.session_id.0.to_string();
    open.id = Some(created.session_id);
    open.options = options;
    pin_ask_mode(connection, open).await;
    let listed = commands.borrow().clone();
    Ok(desk::opened_from(
        &id,
        "",
        "",
        &open.options,
        &cwd.to_string_lossy(),
        desk::OpenedState {
            commands: listed,
            usage: desk::usage_from(&captured),
            ..Default::default()
        },
    ))
}

pub(crate) async fn load_thread(
    connection: &agent_client_protocol::v1::ConnectionTo<agent_client_protocol::Agent>,
    cwd: &Path,
    mcp: Option<&McpCommand>,
    feed: &Mutex<FeedBox>,
    commands: &watch::Sender<Vec<desk::AcpCommand>>,
    open: &mut OpenSession,
    id: &str,
) -> Result<AcpOpened, AcpError> {
    let sessions = list_sessions(connection, cwd).await?;
    let row = sessions
        .iter()
        .find(|session| session.session_id.0.as_ref() == id);
    let session_cwd = row
        .map(|session| session.cwd.clone())
        .unwrap_or_else(|| cwd.to_path_buf());
    let preview = row
        .and_then(|session| session.title.clone())
        .unwrap_or_default();
    let updated_at = row
        .and_then(|session| session.updated_at.clone())
        .unwrap_or_default();
    {
        let mut feed = lock(feed);
        feed.captured.clear();
        feed.mode = Feed::Capture;
    }
    let _ = commands.send(Vec::new());
    let loaded = connection
        .send_request(load_session_request(
            id,
            &session_cwd,
            mcp,
            open.system_text(),
        ))
        .block_task()
        .await
        .map_err(acp_message);
    let captured = {
        let mut feed = lock(feed);
        feed.mode = Feed::Idle;
        std::mem::take(&mut feed.captured)
    };
    let loaded = loaded?;
    let options = loaded.config_options.unwrap_or_default();
    open.id = Some(SessionId::new(id));
    open.options = options;
    pin_ask_mode(connection, open).await;
    let listed = commands.borrow().clone();
    Ok(desk::opened_from(
        id,
        &preview,
        &updated_at,
        &open.options,
        &session_cwd.to_string_lossy(),
        desk::OpenedState {
            lines: desk::lines_from(&captured),
            commands: listed,
            plan: desk::plan_from(&captured),
            usage: desk::usage_from(&captured),
        },
    ))
}

pub(crate) async fn list_sessions(
    connection: &agent_client_protocol::v1::ConnectionTo<agent_client_protocol::Agent>,
    fallback: &Path,
) -> Result<Vec<agent_client_protocol::v1::schema::SessionInfo>, AcpError> {
    match connection
        .send_request(ListSessionsRequest::new())
        .block_task()
        .await
    {
        Ok(listed) => Ok(listed.sessions),
        Err(_) => connection
            .send_request(ListSessionsRequest::new().cwd(fallback.to_path_buf()))
            .block_task()
            .await
            .map(|listed| listed.sessions)
            .map_err(acp_message),
    }
}

pub(crate) async fn delete_thread(
    connection: &agent_client_protocol::v1::ConnectionTo<agent_client_protocol::Agent>,
    open: &mut OpenSession,
    id: &str,
) -> Result<Option<AcpOpened>, AcpError> {
    let active = open
        .id
        .as_ref()
        .is_some_and(|session| session.0.as_ref() == id);
    if !open.delete {
        return Ok(forget_thread(open, id, active));
    }
    let deleted = connection
        .send_request(DeleteSessionRequest::new(SessionId::new(id)))
        .block_task()
        .await;
    if let Err(error) = deleted {
        if !unsupported_method(&error) {
            return Err(acp_message(error));
        }
        return Ok(forget_thread(open, id, active));
    }
    open.dropped.insert(id.to_string());
    if active {
        open.id = None;
        open.options.clear();
    }
    Ok(None)
}

pub(crate) fn forget_thread(open: &mut OpenSession, id: &str, active: bool) -> Option<AcpOpened> {
    open.dropped.insert(id.to_string());
    if active {
        open.id = None;
        open.options.clear();
    }
    None
}

pub(crate) fn supports_delete(
    capabilities: &agent_client_protocol::v1::schema::AgentCapabilities,
) -> bool {
    capabilities.session_capabilities.delete.is_some()
}

pub(crate) fn unsupported_method(error: &agent_client_protocol::Error) -> bool {
    error.code == agent_client_protocol::ErrorCode::METHOD_NOT_FOUND
}

/// Cursor CLI advertises this method from `agent acp`.
pub(crate) fn offers_cursor_login(methods: &[AuthMethod]) -> bool {
    methods.iter().any(|method| {
        matches!(method, AuthMethod::Agent(agent) if agent.id.0.as_ref() == "cursor_login")
    })
}
