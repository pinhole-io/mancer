use std::collections::{HashMap, VecDeque};
use std::io::BufReader;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use serde_json::{Value, json};

use crate::codec::{ServerLine, decode_server_line, encode_request, read_frame, write_frame};
use crate::error::ProtocolError;
use crate::message::{
    AgentConfig, AgentSection, Decision, FsFile, FsListing, FsWritten, JobList, JobSave,
    METHOD_CONFIG_GET, METHOD_CONFIG_SET, METHOD_DECIDE, METHOD_DELETE, METHOD_FS_LIST,
    METHOD_FS_READ, METHOD_FS_WRITE, METHOD_JOB_LIST, METHOD_JOB_PAUSE, METHOD_JOB_REMOVE,
    METHOD_JOB_RESUME, METHOD_JOB_RUN, METHOD_JOB_SAVE, METHOD_MODEL, METHOD_MODELS, METHOD_OPEN,
    METHOD_PATHS, METHOD_PROMPT, METHOD_REVIEW_ACCEPT, METHOD_REVIEW_DIFF, METHOD_REVIEW_LIST,
    METHOD_REVIEW_TOSS, METHOD_SERVICE_LIST, METHOD_SERVICE_LOGS, METHOD_SERVICE_PERSIST,
    METHOD_SERVICE_RESTART, METHOD_SERVICE_START, METHOD_SERVICE_STOP, METHOD_START,
    METHOD_TERMINAL_CLOSE, METHOD_TERMINAL_OPEN, METHOD_TERMINAL_RESIZE, METHOD_TERMINAL_WRITE,
    METHOD_THINKING, METHOD_THREADS, ModelList, OpenedThread, PathList, RequestId, ReviewDiff,
    ReviewList, ReviewRow, ServerNotice, ServiceList, ServiceLogs, ServiceStatus, SessionId,
    TerminalOpened, ThreadList, ThreadRow,
};

enum Pending {
    Ready(Value),
    Failed(String),
}

struct Shared {
    writer: Mutex<UnixStream>,
    events: Mutex<VecDeque<ServerNotice>>,
    event_cv: Condvar,
    pending: Mutex<HashMap<u64, Sender<Pending>>>,
    next_id: AtomicU64,
    alive: Arc<AtomicBool>,
    reader: Mutex<Option<JoinHandle<()>>>,
}

pub struct Client {
    shared: Arc<Shared>,
}

impl Client {
    pub fn connect(path: &Path) -> Result<Self, ProtocolError> {
        let stream = UnixStream::connect(path).map_err(|source| ProtocolError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let reader_stream = stream.try_clone().map_err(|source| ProtocolError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let alive = Arc::new(AtomicBool::new(true));
        let shared = Arc::new(Shared {
            writer: Mutex::new(stream),
            events: Mutex::new(VecDeque::new()),
            event_cv: Condvar::new(),
            pending: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(1),
            alive: Arc::clone(&alive),
            reader: Mutex::new(None),
        });
        let thread_shared = Arc::clone(&shared);
        let handle = std::thread::Builder::new()
            .name("mancer-protocol".to_string())
            .spawn(move || read_loop(reader_stream, thread_shared, alive))
            .map_err(|source| ProtocolError::Io {
                path: path.to_path_buf(),
                source,
            })?;
        *lock(&shared.reader) = Some(handle);
        Ok(Self { shared })
    }

    pub fn session_start(&self) -> Result<SessionId, ProtocolError> {
        let value = self.call(METHOD_START, json!({}))?;
        let raw = value
            .get("session_id")
            .and_then(Value::as_str)
            .ok_or_else(|| ProtocolError::Message("the daemon omitted session_id".to_string()))?;
        SessionId::new(raw)
    }

    pub fn prompt(&self, session: &SessionId, text: &str) -> Result<(), ProtocolError> {
        self.call(
            METHOD_PROMPT,
            json!({ "session_id": session.as_str(), "text": text }),
        )?;
        Ok(())
    }

    pub fn decide(
        &self,
        session: &SessionId,
        request: &RequestId,
        decision: Decision,
    ) -> Result<(), ProtocolError> {
        let word = match decision {
            Decision::Allow => "allow",
            Decision::Deny => "deny",
        };
        self.call(
            METHOD_DECIDE,
            json!({
                "session_id": session.as_str(),
                "request_id": request.as_str(),
                "decision": word,
            }),
        )?;
        Ok(())
    }

    pub fn threads(&self, session: &SessionId) -> Result<Vec<ThreadRow>, ProtocolError> {
        let value = self.call(METHOD_THREADS, json!({ "session_id": session.as_str() }))?;
        let list: ThreadList = serde_json::from_value(value)
            .map_err(|source| ProtocolError::Json(source.to_string()))?;
        Ok(list.threads)
    }

    pub fn open_thread(
        &self,
        session: &SessionId,
        agent: Option<&str>,
        thread_id: Option<&str>,
        folder: Option<&str>,
    ) -> Result<OpenedThread, ProtocolError> {
        let mut params = json!({ "session_id": session.as_str() });
        if let Some(agent) = agent.filter(|agent| !agent.is_empty()) {
            params["agent"] = json!(agent);
        }
        if let Some(thread_id) = thread_id {
            params["thread_id"] = json!(thread_id);
        }
        if let Some(folder) = folder.filter(|folder| !folder.is_empty()) {
            params["folder"] = json!(folder);
        }
        let value = self.call(METHOD_OPEN, params)?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub fn models(&self, session: &SessionId) -> Result<ModelList, ProtocolError> {
        let value = self.call(METHOD_MODELS, json!({ "session_id": session.as_str() }))?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub fn set_model(&self, session: &SessionId, model: &str) -> Result<ModelList, ProtocolError> {
        let value = self.call(
            METHOD_MODEL,
            json!({ "session_id": session.as_str(), "model": model }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub fn set_thinking(&self, session: &SessionId, level: &str) -> Result<(), ProtocolError> {
        self.call(
            METHOD_THINKING,
            json!({ "session_id": session.as_str(), "level": level }),
        )?;
        Ok(())
    }

    pub fn delete_thread(
        &self,
        session: &SessionId,
        agent: Option<&str>,
        thread_id: &str,
    ) -> Result<Option<OpenedThread>, ProtocolError> {
        let mut params = json!({ "session_id": session.as_str(), "thread_id": thread_id });
        if let Some(agent) = agent.filter(|agent| !agent.is_empty()) {
            params["agent"] = json!(agent);
        }
        let value = self.call(METHOD_DELETE, params)?;
        let opened = value.get("opened").cloned().unwrap_or(Value::Null);
        if opened.is_null() {
            return Ok(None);
        }
        serde_json::from_value(opened).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub fn config_get(&self, session: &SessionId) -> Result<AgentSection, ProtocolError> {
        let value = self.call(
            METHOD_CONFIG_GET,
            json!({ "session_id": session.as_str(), "section": "agents" }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub fn config_set(
        &self,
        session: &SessionId,
        agents: &[AgentConfig],
    ) -> Result<AgentSection, ProtocolError> {
        let rows = agents
            .iter()
            .map(|agent| json!({ "name": agent.name, "argv": agent.argv }))
            .collect::<Vec<_>>();
        let value = self.call(
            METHOD_CONFIG_SET,
            json!({
                "session_id": session.as_str(),
                "section": "agents",
                "agents": rows,
            }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub fn paths(&self, session: &SessionId, query: &str) -> Result<Vec<String>, ProtocolError> {
        let value = self.call(
            METHOD_PATHS,
            json!({ "session_id": session.as_str(), "query": query }),
        )?;
        let list: PathList = serde_json::from_value(value)
            .map_err(|source| ProtocolError::Json(source.to_string()))?;
        Ok(list.paths)
    }

    pub fn services(&self, session: &SessionId) -> Result<Vec<ServiceStatus>, ProtocolError> {
        let value = self.call(
            METHOD_SERVICE_LIST,
            json!({ "session_id": session.as_str() }),
        )?;
        let list: ServiceList = serde_json::from_value(value)
            .map_err(|source| ProtocolError::Json(source.to_string()))?;
        Ok(list.services)
    }

    pub fn service_logs(
        &self,
        session: &SessionId,
        service_id: &str,
    ) -> Result<String, ProtocolError> {
        let value = self.call(
            METHOD_SERVICE_LOGS,
            json!({ "session_id": session.as_str(), "service_id": service_id }),
        )?;
        let logs: ServiceLogs = serde_json::from_value(value)
            .map_err(|source| ProtocolError::Json(source.to_string()))?;
        Ok(logs.text)
    }

    pub fn service_start(
        &self,
        session: &SessionId,
        name: &str,
        project: &str,
        run: &str,
    ) -> Result<ServiceStatus, ProtocolError> {
        let value = self.call(
            METHOD_SERVICE_START,
            json!({
                "session_id": session.as_str(),
                "name": name,
                "project": project,
                "run": run,
            }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub fn service_stop(&self, session: &SessionId, service_id: &str) -> Result<(), ProtocolError> {
        self.call(
            METHOD_SERVICE_STOP,
            json!({ "session_id": session.as_str(), "service_id": service_id }),
        )?;
        Ok(())
    }

    pub fn service_restart(
        &self,
        session: &SessionId,
        service_id: &str,
    ) -> Result<(), ProtocolError> {
        self.call(
            METHOD_SERVICE_RESTART,
            json!({ "session_id": session.as_str(), "service_id": service_id }),
        )?;
        Ok(())
    }

    pub fn reviews(&self, session: &SessionId) -> Result<Vec<ReviewRow>, ProtocolError> {
        let value = self.call(
            METHOD_REVIEW_LIST,
            json!({ "session_id": session.as_str() }),
        )?;
        let list: ReviewList = serde_json::from_value(value)
            .map_err(|source| ProtocolError::Json(source.to_string()))?;
        Ok(list.reviews)
    }

    pub fn review_diff(&self, session: &SessionId, id: &str) -> Result<String, ProtocolError> {
        let value = self.call(
            METHOD_REVIEW_DIFF,
            json!({ "session_id": session.as_str(), "id": id }),
        )?;
        let diff: ReviewDiff = serde_json::from_value(value)
            .map_err(|source| ProtocolError::Json(source.to_string()))?;
        Ok(diff.diff)
    }

    pub fn review_accept(&self, session: &SessionId, id: &str) -> Result<(), ProtocolError> {
        self.call(
            METHOD_REVIEW_ACCEPT,
            json!({ "session_id": session.as_str(), "id": id }),
        )?;
        Ok(())
    }

    pub fn review_toss(&self, session: &SessionId, id: &str) -> Result<(), ProtocolError> {
        self.call(
            METHOD_REVIEW_TOSS,
            json!({ "session_id": session.as_str(), "id": id }),
        )?;
        Ok(())
    }

    pub fn jobs(&self, session: &SessionId) -> Result<JobList, ProtocolError> {
        let value = self.call(METHOD_JOB_LIST, json!({ "session_id": session.as_str() }))?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub fn job_run(&self, session: &SessionId, id: &str) -> Result<(), ProtocolError> {
        self.call(
            METHOD_JOB_RUN,
            json!({ "session_id": session.as_str(), "id": id }),
        )?;
        Ok(())
    }

    pub fn job_pause(&self, session: &SessionId, id: &str) -> Result<(), ProtocolError> {
        self.call(
            METHOD_JOB_PAUSE,
            json!({ "session_id": session.as_str(), "id": id }),
        )?;
        Ok(())
    }

    pub fn job_resume(&self, session: &SessionId, id: &str) -> Result<(), ProtocolError> {
        self.call(
            METHOD_JOB_RESUME,
            json!({ "session_id": session.as_str(), "id": id }),
        )?;
        Ok(())
    }

    pub fn job_save(&self, session: &SessionId, draft: &JobSave) -> Result<(), ProtocolError> {
        self.call(
            METHOD_JOB_SAVE,
            json!({
                "session_id": session.as_str(),
                "name": draft.name,
                "when": draft.when,
                "catch_up": draft.catch_up,
                "overlap": draft.overlap,
                "rate": draft.rate,
                "prompt": draft.prompt,
                "project": draft.project,
                "previous": draft.previous,
            }),
        )?;
        Ok(())
    }

    /// List one directory under the active thread folder.
    pub fn fs_list(&self, session: &SessionId, path: &str) -> Result<FsListing, ProtocolError> {
        let value = self.call(
            METHOD_FS_LIST,
            json!({ "session_id": session.as_str(), "path": path }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    /// Read one text file under the active thread folder.
    pub fn fs_read(&self, session: &SessionId, path: &str) -> Result<FsFile, ProtocolError> {
        let value = self.call(
            METHOD_FS_READ,
            json!({ "session_id": session.as_str(), "path": path }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    /// Write one text file. `expected_version` rejects a stale editor.
    pub fn fs_write(
        &self,
        session: &SessionId,
        path: &str,
        text: &str,
        expected_version: Option<&str>,
    ) -> Result<FsWritten, ProtocolError> {
        let mut params = json!({
            "session_id": session.as_str(),
            "path": path,
            "text": text,
        });
        if let Some(version) = expected_version {
            params["expected_version"] = json!(version);
        }
        let value = self.call(METHOD_FS_WRITE, params)?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    /// Start a shell in the active thread folder.
    pub fn terminal_open(
        &self,
        session: &SessionId,
        cols: u16,
        rows: u16,
    ) -> Result<TerminalOpened, ProtocolError> {
        let value = self.call(
            METHOD_TERMINAL_OPEN,
            json!({ "session_id": session.as_str(), "cols": cols, "rows": rows }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    /// Send bytes to a live terminal. The frame carries base64.
    pub fn terminal_write(
        &self,
        session: &SessionId,
        terminal_id: &str,
        data: &[u8],
    ) -> Result<(), ProtocolError> {
        let encoded = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, data);
        self.call(
            METHOD_TERMINAL_WRITE,
            json!({
                "session_id": session.as_str(),
                "terminal_id": terminal_id,
                "data": encoded,
            }),
        )?;
        Ok(())
    }

    /// Resize a live terminal.
    pub fn terminal_resize(
        &self,
        session: &SessionId,
        terminal_id: &str,
        cols: u16,
        rows: u16,
    ) -> Result<(), ProtocolError> {
        self.call(
            METHOD_TERMINAL_RESIZE,
            json!({
                "session_id": session.as_str(),
                "terminal_id": terminal_id,
                "cols": cols,
                "rows": rows,
            }),
        )?;
        Ok(())
    }

    /// Stop a live terminal.
    pub fn terminal_close(
        &self,
        session: &SessionId,
        terminal_id: &str,
    ) -> Result<(), ProtocolError> {
        self.call(
            METHOD_TERMINAL_CLOSE,
            json!({ "session_id": session.as_str(), "terminal_id": terminal_id }),
        )?;
        Ok(())
    }

    pub fn job_remove(&self, session: &SessionId, id: &str) -> Result<(), ProtocolError> {
        self.call(
            METHOD_JOB_REMOVE,
            json!({ "session_id": session.as_str(), "id": id }),
        )?;
        Ok(())
    }

    pub fn service_persist(
        &self,
        session: &SessionId,
        service_id: &str,
    ) -> Result<(), ProtocolError> {
        self.call(
            METHOD_SERVICE_PERSIST,
            json!({ "session_id": session.as_str(), "service_id": service_id }),
        )?;
        Ok(())
    }

    pub fn wait_event(&self, timeout: Duration) -> Result<Option<ServerNotice>, ProtocolError> {
        let guard = lock(&self.shared.events);
        let (mut guard, _) = self
            .shared
            .event_cv
            .wait_timeout_while(guard, timeout, |queue| {
                queue.is_empty() && self.shared.alive.load(Ordering::Relaxed)
            })
            .unwrap_or_else(|poison| poison.into_inner());
        if let Some(event) = guard.pop_front() {
            return Ok(Some(event));
        }
        if !self.shared.alive.load(Ordering::Relaxed) {
            return Err(ProtocolError::Disconnected);
        }
        Ok(None)
    }

    fn call(&self, method: &str, params: Value) -> Result<Value, ProtocolError> {
        let id = self.shared.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        lock(&self.shared.pending).insert(id, tx);
        let bytes = encode_request(id, method, params)?;
        {
            let mut writer = lock(&self.shared.writer);
            write_frame(&mut *writer, &bytes)?;
        }
        match rx.recv() {
            Ok(Pending::Ready(value)) => Ok(value),
            Ok(Pending::Failed(message)) => Err(ProtocolError::Message(message)),
            Err(_) => Err(ProtocolError::Disconnected),
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.shared.alive.store(false, Ordering::Relaxed);
        let writer = lock(&self.shared.writer);
        let _ = writer.shutdown(std::net::Shutdown::Both);
        drop(writer);
        if let Some(handle) = lock(&self.shared.reader).take() {
            let _ = handle.join();
        }
        self.shared.event_cv.notify_all();
    }
}

fn read_loop(stream: UnixStream, shared: Arc<Shared>, alive: Arc<AtomicBool>) {
    let mut reader = BufReader::new(stream);
    loop {
        if !alive.load(Ordering::Relaxed) {
            break;
        }
        match read_frame(&mut reader) {
            Ok(bytes) => dispatch_line(&bytes, &shared),
            Err(ProtocolError::Disconnected) => break,
            Err(error) => {
                push_event(
                    &shared,
                    ServerNotice::Error {
                        message: error.to_string(),
                    },
                );
                if matches!(error, ProtocolError::FrameTooLarge) {
                    continue;
                }
                break;
            }
        }
    }
    alive.store(false, Ordering::Relaxed);
    let pending = std::mem::take(&mut *lock(&shared.pending));
    for (_, sender) in pending {
        let _ = sender.send(Pending::Failed("the peer closed the socket".to_string()));
    }
    shared.event_cv.notify_all();
}

fn dispatch_line(bytes: &[u8], shared: &Shared) {
    match decode_server_line(bytes) {
        Ok(ServerLine::Event(notice)) => push_event(shared, notice),
        Ok(ServerLine::Result { id, result }) => {
            if let Some(sender) = lock(&shared.pending).remove(&id) {
                let _ = sender.send(Pending::Ready(result));
            }
        }
        Ok(ServerLine::Error { id, message }) => {
            if let Some(sender) = lock(&shared.pending).remove(&id) {
                let _ = sender.send(Pending::Failed(message));
            }
        }
        Err(error) => push_event(
            shared,
            ServerNotice::Error {
                message: error.to_string(),
            },
        ),
    }
}

fn push_event(shared: &Shared, notice: ServerNotice) {
    lock(&shared.events).push_back(notice);
    shared.event_cv.notify_all();
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{
        ClientFrame, decode_client_frame, encode_error, encode_event, encode_result,
    };
    use crate::error::{CODE_METHOD, CODE_SESSION_OPEN};
    use crate::message::{MemoryMarker, ServerNotice};
    use crate::socket::prepare_socket_dir;
    use std::io::BufReader;
    use std::os::unix::net::UnixListener;

    #[test]
    fn client_receives_events_before_the_prompt_result() -> Result<(), ProtocolError> {
        let dir = std::env::temp_dir().join(format!("mancer-protocol-{}", std::process::id()));
        prepare_socket_dir(&dir)?;
        let path = dir.join("test.sock");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).map_err(|source| ProtocolError::Io {
            path: path.clone(),
            source,
        })?;
        let server = std::thread::spawn(move || serve_one(listener));
        let client = Arc::new(Client::connect(&path)?);
        let session = client.session_start()?;
        let waiter = Arc::clone(&client);
        let wait = std::thread::spawn(move || wait_for_assistant(&waiter));
        client.prompt(&session, "hello")?;
        let notice = wait.join().map_err(|_| ProtocolError::Stopped)??;
        match notice {
            ServerNotice::Assistant { text } => {
                if text != "hello back" {
                    return Err(ProtocolError::Message(text));
                }
            }
            other => {
                return Err(ProtocolError::Message(format!(
                    "unexpected event {other:?}"
                )));
            }
        }
        let again = client.session_start();
        match again {
            Err(ProtocolError::Message(message)) => assert!(message.contains("already open")),
            Ok(_) => {
                return Err(ProtocolError::Message(
                    "a second start succeeded".to_string(),
                ));
            }
            Err(error) => return Err(error),
        }
        drop(client);
        server.join().map_err(|_| ProtocolError::Stopped)??;
        let _ = std::fs::remove_file(&path);
        Ok(())
    }

    fn wait_for_assistant(client: &Client) -> Result<ServerNotice, ProtocolError> {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            if let Some(notice) = client.wait_event(Duration::from_millis(200))? {
                return Ok(notice);
            }
        }
        Err(ProtocolError::Message(
            "timed out waiting for an event".to_string(),
        ))
    }

    fn serve_one(listener: UnixListener) -> Result<(), ProtocolError> {
        let (stream, _) = listener.accept().map_err(|source| ProtocolError::Io {
            path: std::path::PathBuf::from("socket"),
            source,
        })?;
        let mut write = stream.try_clone().map_err(|source| ProtocolError::Io {
            path: std::path::PathBuf::from("socket"),
            source,
        })?;
        let mut read = BufReader::new(stream);
        let mut started = false;
        loop {
            let bytes = read_frame(&mut read)?;
            match decode_client_frame(&bytes) {
                ClientFrame::Start { id } if !started => {
                    started = true;
                    write_frame(
                        &mut write,
                        &encode_result(id, &json!({"session_id": "s-1"}))?,
                    )?;
                }
                ClientFrame::Start { id } => {
                    write_frame(
                        &mut write,
                        &encode_error(Some(id), CODE_SESSION_OPEN, "a session is already open")?,
                    )?;
                    return Ok(());
                }
                ClientFrame::Prompt { id, .. } => {
                    let notice = ServerNotice::Assistant {
                        text: "hello back".to_string(),
                    };
                    write_frame(&mut write, &encode_event(&notice)?)?;
                    write_frame(
                        &mut write,
                        &encode_event(&ServerNotice::Memory {
                            marker: MemoryMarker::Saved,
                            text: "memory saved".to_string(),
                        })?,
                    )?;
                    write_frame(&mut write, &encode_result(id, &json!({}))?)?;
                }
                ClientFrame::Reject { id, code, message } => {
                    write_frame(&mut write, &encode_error(id, code, &message)?)?;
                }
                ClientFrame::Decide { .. } => {}
                ClientFrame::Threads { id, .. }
                | ClientFrame::Open { id, .. }
                | ClientFrame::Models { id, .. }
                | ClientFrame::Model { id, .. }
                | ClientFrame::Thinking { id, .. }
                | ClientFrame::Paths { id, .. }
                | ClientFrame::Delete { id, .. }
                | ClientFrame::ServiceList { id, .. }
                | ClientFrame::ServiceLogs { id, .. }
                | ClientFrame::ServiceStart { id, .. }
                | ClientFrame::ServiceStop { id, .. }
                | ClientFrame::ServiceRestart { id, .. }
                | ClientFrame::ServicePersist { id, .. }
                | ClientFrame::ReviewList { id, .. }
                | ClientFrame::ReviewDiff { id, .. }
                | ClientFrame::ReviewAccept { id, .. }
                | ClientFrame::ReviewToss { id, .. }
                | ClientFrame::JobList { id, .. }
                | ClientFrame::JobRun { id, .. }
                | ClientFrame::JobPause { id, .. }
                | ClientFrame::JobResume { id, .. }
                | ClientFrame::JobSave { id, .. }
                | ClientFrame::JobRemove { id, .. }
                | ClientFrame::ConfigGet { id, .. }
                | ClientFrame::ConfigSet { id, .. }
                | ClientFrame::FsList { id, .. }
                | ClientFrame::FsRead { id, .. }
                | ClientFrame::FsWrite { id, .. }
                | ClientFrame::TerminalOpen { id, .. }
                | ClientFrame::TerminalWrite { id, .. }
                | ClientFrame::TerminalResize { id, .. }
                | ClientFrame::TerminalClose { id, .. } => {
                    write_frame(
                        &mut write,
                        &encode_error(Some(id), CODE_METHOD, "unknown method")?,
                    )?;
                }
            }
        }
    }
}
