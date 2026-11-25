//! Socket accept loop, one session, and the prompt path.

use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use mancer_acp::PermissionAsk;
use mancer_protocol::{
    CODE_NO_PERMISSION, CODE_NO_SESSION, CODE_SESSION_OPEN, CODE_TURN, Decision, PermissionRequest,
    RequestId, ServerNotice, SessionId, cap, encode_error, encode_event, encode_result,
    write_frame,
};

use super::turn::*;

pub(super) struct PendingPermission {
    pub(super) id: RequestId,
    pub(super) request: PermissionRequest,
    pub(super) rx: Receiver<Decision>,
}

pub(super) struct LivePermission {
    pub(super) id: RequestId,
    pub(super) tx: Sender<Decision>,
}

pub(super) struct TurnReply {
    pub(super) thread: String,
    pub(super) text: String,
}

pub(super) struct State {
    pub(super) session: Option<SessionId>,
    pub(super) turn_open: bool,
    pub(super) pending: Option<LivePermission>,
    pub(super) reply: Option<Sender<Result<TurnReply, String>>>,
    pub(super) reply_thread: String,
    pub(super) open_agent: String,
    pub(super) open_thread: String,
    pub(super) open_folder: PathBuf,
    pub(super) open_seq: u64,
}

pub(super) struct Writer {
    pub(super) generation: u64,
    pub(super) stream: UnixStream,
}

pub(crate) struct Hub {
    pub(super) writer: Mutex<Option<Writer>>,
    pub(super) state: Mutex<State>,
    pub(super) turn: Mutex<Option<JoinHandle<()>>>,
    pub(super) next_id: AtomicU64,
    pub(super) generation: AtomicU64,
    pub(super) project: PathBuf,
    pub(super) titles: Arc<crate::titles::Titles>,
}

impl Hub {
    pub(crate) fn new(project: PathBuf, titles: Arc<crate::titles::Titles>) -> Self {
        Self {
            writer: Mutex::new(None),
            state: Mutex::new(State {
                session: None,
                turn_open: false,
                pending: None,
                reply: None,
                reply_thread: String::new(),
                open_agent: String::new(),
                open_thread: String::new(),
                open_folder: project.clone(),
                open_seq: 0,
            }),
            titles,
            turn: Mutex::new(None),
            next_id: AtomicU64::new(1),
            generation: AtomicU64::new(1),
            project,
        }
    }

    pub(super) fn attach(&self, stream: UnixStream) -> u64 {
        let generation = self.generation.fetch_add(1, Ordering::Relaxed);
        *lock(&self.writer) = Some(Writer { generation, stream });
        generation
    }

    pub(super) fn detach(&self, generation: u64) {
        let mut writer = lock(&self.writer);
        if writer
            .as_ref()
            .is_some_and(|current| current.generation == generation)
        {
            *writer = None;
        }
    }

    pub(super) fn ready(
        &self,
        session: &SessionId,
        block: bool,
    ) -> Result<(), (i64, &'static str)> {
        let state = lock(&self.state);
        if state.session.as_ref() != Some(session) {
            return Err((CODE_NO_SESSION, "the session id does not match"));
        }
        if block && (state.turn_open || state.pending.is_some()) {
            return Err((CODE_TURN, "a turn is already running"));
        }
        Ok(())
    }

    pub(super) fn start_session(&self, id: u64) {
        let mut state = lock(&self.state);
        if state.session.is_some() {
            drop(state);
            self.send_error(Some(id), CODE_SESSION_OPEN, "a session is already open");
            return;
        }
        let session =
            match SessionId::new(format!("s{}", self.next_id.fetch_add(1, Ordering::Relaxed))) {
                Ok(session) => session,
                Err(error) => {
                    drop(state);
                    self.send_error(Some(id), error.code(), &error.to_string());
                    return;
                }
            };
        state.session = Some(session.clone());
        drop(state);
        self.send_result(id, &serde_json::json!({ "session_id": session.as_str() }));
    }

    pub(super) fn answer(
        &self,
        id: u64,
        session: &SessionId,
        request: &RequestId,
        decision: Decision,
    ) {
        let mut state = lock(&self.state);
        if state.session.as_ref() != Some(session) {
            drop(state);
            self.send_error(Some(id), CODE_NO_SESSION, "the session id does not match");
            return;
        }
        let pending = state.pending.take();
        let Some(pending) = pending else {
            drop(state);
            self.send_error(Some(id), CODE_NO_PERMISSION, "no permission is waiting");
            return;
        };
        if pending.id != *request {
            state.pending = Some(pending);
            drop(state);
            self.send_error(Some(id), CODE_NO_PERMISSION, "no permission is waiting");
            return;
        }
        drop(state);
        let _ = pending.tx.send(decision);
        self.send_result(id, &serde_json::json!({}));
    }

    pub(super) fn spawn_turn(self: &Arc<Self>, job: TurnJob) {
        {
            let mut state = lock(&self.state);
            if state.session.as_ref() != Some(&job.session) {
                drop(state);
                self.send_error(
                    Some(job.id),
                    CODE_NO_SESSION,
                    "the session id does not match",
                );
                return;
            }
            if state.turn_open {
                drop(state);
                self.send_error(Some(job.id), CODE_TURN, "a turn is already running");
                return;
            }
            state.turn_open = true;
        }
        self.launch_turn(job);
    }

    pub(super) fn claim_turn(&self) -> bool {
        let mut state = lock(&self.state);
        if state.turn_open {
            return false;
        }
        state.turn_open = true;
        true
    }

    pub(super) fn turn_busy(&self) -> bool {
        lock(&self.state).turn_open
    }

    pub(super) fn session_id(&self) -> Option<SessionId> {
        lock(&self.state).session.clone()
    }

    pub(super) fn launch_turn(self: &Arc<Self>, job: TurnJob) {
        let previous = lock(&self.turn).take();
        if let Some(handle) = previous {
            let _ = handle.join();
        }
        let hub = Arc::clone(self);
        let id = job.id;
        let job_run = job.job_run;
        let job_name = job.job_name.clone();
        let jobs = Arc::clone(&job.jobs);
        match std::thread::Builder::new()
            .name("mancer-turn".to_string())
            .spawn(move || {
                run_turn(hub, job);
            }) {
            Ok(handle) => *lock(&self.turn) = Some(handle),
            Err(error) => {
                self.end_turn();
                let message = error.to_string();
                self.finish_reply(Err(message.clone()));
                if let Some(run) = job_run {
                    note_answer(&jobs, self, run, &message);
                    if let Some(name) = job_name {
                        self.send_event(ServerNotice::Job { id: name });
                    }
                    self.send_event(ServerNotice::TurnEnded);
                } else {
                    self.send_error(Some(id), CODE_TURN, "the turn failed");
                }
                self.send_event(ServerNotice::Error {
                    message: cap(&message),
                });
            }
        }
    }

    pub(super) fn end_turn(&self) {
        lock(&self.state).turn_open = false;
    }

    pub(super) fn next_turn_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    pub(super) fn arm_reply(&self, sender: Sender<Result<TurnReply, String>>) {
        lock(&self.state).reply = Some(sender);
    }

    pub(super) fn note_reply_thread(&self, thread: String) {
        lock(&self.state).reply_thread = thread;
    }

    pub(super) fn begin_open(&self) -> u64 {
        let mut state = lock(&self.state);
        state.open_seq = state.open_seq.wrapping_add(1);
        state.open_seq
    }

    pub(super) fn finish_open(&self, seq: u64, agent: String, thread: String, folder: PathBuf) {
        let mut state = lock(&self.state);
        if state.open_seq == seq {
            state.open_agent = agent;
            state.open_thread = thread;
            if folder.is_dir() {
                state.open_folder = folder;
            }
        }
    }

    /// The folder the open thread uses. File and terminal calls stay inside it.
    pub(super) fn workspace_root(&self) -> PathBuf {
        let state = lock(&self.state);
        if state.open_folder.as_os_str().is_empty() {
            self.project.clone()
        } else {
            state.open_folder.clone()
        }
    }

    pub(super) fn open_agent(&self) -> String {
        lock(&self.state).open_agent.clone()
    }

    pub(super) fn open_thread(&self) -> String {
        lock(&self.state).open_thread.clone()
    }

    pub(super) fn clear_open_thread(&self, agent: &str, thread: &str) {
        let mut state = lock(&self.state);
        if state.open_agent == agent && state.open_thread == thread {
            state.open_thread.clear();
        }
    }

    pub(super) fn take_reply_thread(&self) -> String {
        std::mem::take(&mut lock(&self.state).reply_thread)
    }

    pub(super) fn finish_reply(&self, result: Result<TurnReply, String>) {
        if let Some(sender) = lock(&self.state).reply.take() {
            let _ = sender.send(result);
        }
    }

    pub(super) fn drop_reply(&self) {
        lock(&self.state).reply.take();
    }

    pub(super) fn join_turn(&self) {
        let handle = lock(&self.turn).take();
        if let Some(handle) = handle {
            let _ = handle.join();
        }
    }

    pub(super) fn begin_permission(&self, ask: &PermissionAsk) -> Option<PendingPermission> {
        let id =
            RequestId::new(format!("r{}", self.next_id.fetch_add(1, Ordering::Relaxed))).ok()?;
        let (tx, rx) = mpsc::channel();
        let mut state = lock(&self.state);
        if state.pending.is_some() {
            return None;
        }
        state.pending = Some(LivePermission { id: id.clone(), tx });
        Some(PendingPermission {
            id: id.clone(),
            request: PermissionRequest {
                id,
                kind: ask.kind,
                title: ask.title.clone(),
                command: ask.command.clone(),
                path: shown_paths(&ask.paths),
            },
            rx,
        })
    }

    pub(super) fn clear_permission(&self, id: &RequestId) {
        let mut state = lock(&self.state);
        if state
            .pending
            .as_ref()
            .is_some_and(|pending| pending.id == *id)
        {
            state.pending = None;
        }
    }

    pub(super) fn deny_pending(&self) {
        if let Some(pending) = lock(&self.state).pending.take() {
            let _ = pending.tx.send(Decision::Deny);
        }
    }

    pub(super) fn send_result(&self, id: u64, result: &serde_json::Value) {
        match encode_result(id, result) {
            Ok(bytes) => self.write(&bytes),
            Err(error) => self.send_event(ServerNotice::Error {
                message: cap(&error.to_string()),
            }),
        }
    }

    pub(super) fn send_error(&self, id: Option<u64>, code: i64, message: &str) {
        if let Ok(bytes) = encode_error(id, code, message) {
            self.write(&bytes);
        }
    }

    pub(crate) fn send_event(&self, notice: ServerNotice) {
        if let Ok(bytes) = encode_event(&notice) {
            self.write(&bytes);
        }
    }

    pub(super) fn write(&self, bytes: &[u8]) {
        let mut writer = lock(&self.writer);
        let Some(current) = writer.as_mut() else {
            return;
        };
        if write_frame(&mut current.stream, bytes).is_err() {
            *writer = None;
        }
    }
}

pub(super) fn shown_paths(paths: &[String]) -> Option<String> {
    if paths.is_empty() {
        None
    } else {
        Some(paths.join("\n"))
    }
}

pub(super) fn clip(text: &str, max: usize) -> String {
    let mut out = String::new();
    for ch in text.chars().take(max) {
        out.push(ch);
    }
    out
}

pub(super) fn clip_bytes(text: &str, max: usize) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        if out.len().saturating_add(ch.len_utf8()) > max {
            break;
        }
        out.push(ch);
    }
    out
}

pub(super) fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}
