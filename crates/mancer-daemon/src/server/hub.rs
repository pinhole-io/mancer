//! Concurrent connection registry, active turn registry, and non-blocking frame fan-out.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use mancer_acp::AgentHandle;
use mancer_protocol::{
    AskMode, CODE_NO_SESSION, CODE_SESSION_OPEN, MAX_FRAME_BYTES, RequestId, ServerNotice,
    SessionId, SessionStarted, TurnSource, cap, encode_error, encode_event, encode_result,
};
use tokio::sync::mpsc;
use tokio::sync::mpsc::error::TrySendError;
use tokio_util::sync::CancellationToken;

use super::approvals::PendingApproval;
use super::questions::PendingQuestion;
use porque::AppState;

/// Maximum outbound frames buffered per socket connection before eviction.
pub(crate) const CONN_QUEUE_CAP: usize = 512;

/// Maximum concurrent turns allowed across all sources (`Agent`, `Bot`, `Chief`).
pub(crate) const MAX_CONCURRENT_TURNS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ConnId(pub(crate) u64);

pub(super) struct ConnEntry {
    pub(super) tx: mpsc::Sender<Arc<[u8]>>,
    pub(super) session: Option<SessionId>,
    pub(super) cancel: CancellationToken,
}

pub(super) struct ActiveTurn {
    pub(super) cancel: CancellationToken,
    pub(super) acp_cancel: Option<(AgentHandle, String)>,
}

pub(super) struct TurnReply {
    pub(super) thread: String,
    pub(super) text: String,
}

pub(super) struct OpenViewState {
    pub(super) open_agent: String,
    pub(super) open_thread: String,
    pub(super) open_folder: PathBuf,
    pub(super) open_seq: u64,
}

pub(crate) struct BusEvent {
    pub name: String,
    pub payload: mancer_lua::EventPayload,
}

pub(crate) struct Hub {
    connections: Mutex<HashMap<ConnId, ConnEntry>>,
    active_turns: Mutex<HashMap<TurnSource, ActiveTurn>>,
    pub(super) approvals: Mutex<BTreeMap<u64, PendingApproval>>,
    pub(super) questions: Mutex<BTreeMap<u64, PendingQuestion>>,
    bus: Mutex<Vec<BusEvent>>,
    view: Mutex<OpenViewState>,
    next_id: AtomicU64,
    next_conn: AtomicU64,
    pub(crate) project: PathBuf,
    pub(crate) titles: Arc<crate::titles::Titles>,
    porque: Mutex<Option<Arc<AppState>>>,
    ask_mode: Mutex<AskMode>,
}

impl Hub {
    pub(crate) fn new(project: PathBuf, titles: Arc<crate::titles::Titles>) -> Self {
        Self {
            connections: Mutex::new(HashMap::new()),
            active_turns: Mutex::new(HashMap::new()),
            approvals: Mutex::new(BTreeMap::new()),
            questions: Mutex::new(BTreeMap::new()),
            bus: Mutex::new(Vec::new()),
            view: Mutex::new(OpenViewState {
                open_agent: String::new(),
                open_thread: String::new(),
                open_folder: project.clone(),
                open_seq: 0,
            }),
            next_id: AtomicU64::new(1),
            next_conn: AtomicU64::new(1),
            project,
            titles,
            porque: Mutex::new(None),
            ask_mode: Mutex::new(AskMode::Everything),
        }
    }

    pub(crate) fn ask_mode(&self) -> AskMode {
        *self.ask_mode.lock().unwrap_or_else(|err| err.into_inner())
    }

    pub(crate) fn set_ask_mode(&self, mode: AskMode) {
        *self.ask_mode.lock().unwrap_or_else(|err| err.into_inner()) = mode;
    }

    pub(crate) fn attach_porque(&self, state: Option<Arc<AppState>>) {
        if let Ok(mut slot) = self.porque.lock() {
            *slot = state;
        }
    }

    pub(super) fn note_signal(&self, request: Option<porque::turn::RecordSignalRequest>) {
        let Some(request) = request else {
            return;
        };
        let Ok(slot) = self.porque.lock() else {
            return;
        };
        let Some(state) = slot.as_ref() else {
            return;
        };
        crate::porque::spawn_signal(state, request);
    }

    pub(super) fn attach_conn(
        &self,
        tx: mpsc::Sender<Arc<[u8]>>,
        cancel: CancellationToken,
    ) -> ConnId {
        let id = ConnId(self.next_conn.fetch_add(1, Ordering::Relaxed));
        lock(&self.connections).insert(
            id,
            ConnEntry {
                tx,
                session: None,
                cancel,
            },
        );
        id
    }

    pub(super) fn detach_conn(&self, conn_id: ConnId) -> Option<SessionId> {
        let removed = lock(&self.connections).remove(&conn_id)?;
        removed.cancel.cancel();
        removed.session
    }

    pub(super) fn check_session(
        &self,
        conn_id: ConnId,
        session: &SessionId,
    ) -> Result<(), (i64, &'static str)> {
        let conns = lock(&self.connections);
        let Some(entry) = conns.get(&conn_id) else {
            return Err((CODE_NO_SESSION, "the session is closed"));
        };
        if entry.session.as_ref() != Some(session) {
            return Err((CODE_NO_SESSION, "the session id does not match"));
        }
        Ok(())
    }

    pub(super) fn start_session(&self, conn_id: ConnId, id: u64) {
        let session = {
            let mut conns = lock(&self.connections);
            let Some(entry) = conns.get_mut(&conn_id) else {
                return;
            };
            if entry.session.is_some() {
                drop(conns);
                self.send_error(
                    conn_id,
                    Some(id),
                    CODE_SESSION_OPEN,
                    "a session is already open",
                );
                return;
            }
            let raw = format!("s{}", self.next_id.fetch_add(1, Ordering::Relaxed));
            match SessionId::new(raw) {
                Ok(sid) => {
                    entry.session = Some(sid.clone());
                    sid
                }
                Err(error) => {
                    drop(conns);
                    self.send_error(conn_id, Some(id), error.code(), &error.to_string());
                    return;
                }
            }
        };
        let started = SessionStarted {
            session_id: session,
            project: self.project.display().to_string(),
        };
        match serde_json::to_value(&started) {
            Ok(val) => self.send_result(conn_id, id, &val),
            Err(error) => self.send_error(conn_id, Some(id), -32603, &error.to_string()),
        }
    }

    pub(crate) fn try_begin_turn(
        &self,
        source: TurnSource,
        acp_cancel: Option<(AgentHandle, String)>,
    ) -> Result<CancellationToken, &'static str> {
        let mut active = lock(&self.active_turns);
        if active.contains_key(&source) {
            return Err("a turn is already running");
        }
        if active.len() >= MAX_CONCURRENT_TURNS {
            return Err("too many turns are running");
        }
        let cancel = CancellationToken::new();
        active.insert(
            source,
            ActiveTurn {
                cancel: cancel.clone(),
                acp_cancel,
            },
        );
        Ok(cancel)
    }

    pub(crate) fn set_acp_cancel(&self, source: &TurnSource, handle: AgentHandle, thread: String) {
        let mut active = lock(&self.active_turns);
        if let Some(slot) = active.get_mut(source) {
            slot.acp_cancel = Some((handle, thread));
        }
    }

    pub(crate) fn end_turn_source(&self, source: &TurnSource) {
        lock(&self.active_turns).remove(source);
    }

    pub(crate) fn is_source_busy(&self, source: &TurnSource) -> bool {
        lock(&self.active_turns).contains_key(source)
    }

    pub(crate) fn any_turn_busy(&self) -> bool {
        !lock(&self.active_turns).is_empty()
    }

    pub(crate) fn active_turn_count(&self) -> usize {
        lock(&self.active_turns).len()
    }

    pub(crate) fn cancel_turn_source(
        &self,
        source: &TurnSource,
    ) -> Option<(CancellationToken, Option<(AgentHandle, String)>)> {
        let active = lock(&self.active_turns);
        let slot = active.get(source)?;
        slot.cancel.cancel();
        Some((slot.cancel.clone(), slot.acp_cancel.clone()))
    }

    pub(crate) fn next_turn_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    pub(crate) fn next_request_id(&self) -> Option<(u64, RequestId)> {
        let seq = self.next_id.fetch_add(1, Ordering::Relaxed);
        RequestId::new(format!("r{seq}")).ok().map(|id| (seq, id))
    }

    pub(super) fn begin_open(&self) -> u64 {
        let mut view = lock(&self.view);
        view.open_seq = view.open_seq.wrapping_add(1);
        view.open_seq
    }

    pub(super) fn finish_open(&self, seq: u64, agent: String, thread: String, folder: PathBuf) {
        let mut view = lock(&self.view);
        if view.open_seq == seq {
            view.open_agent = agent;
            view.open_thread = thread;
            if folder.is_dir() {
                view.open_folder = folder;
            }
        }
    }

    pub(super) fn open_agent(&self) -> String {
        lock(&self.view).open_agent.clone()
    }

    pub(super) fn open_thread(&self) -> String {
        lock(&self.view).open_thread.clone()
    }

    pub(super) fn replace_open_thread(
        &self,
        agent: &str,
        old: &str,
        new_thread: &str,
        folder: &Path,
    ) {
        let mut view = lock(&self.view);
        let watching =
            view.open_agent == agent && (view.open_thread == old || view.open_thread.is_empty());
        if watching || view.open_thread == old {
            view.open_agent = agent.to_string();
            view.open_thread = new_thread.to_string();
            if folder.is_dir() {
                view.open_folder = folder.to_path_buf();
            }
        }
    }

    pub(super) fn clear_open_thread(&self, agent: &str, thread: &str) {
        let mut view = lock(&self.view);
        if view.open_agent == agent && view.open_thread == thread {
            view.open_thread.clear();
        }
    }

    pub(crate) fn send_result(&self, conn_id: ConnId, id: u64, result: &serde_json::Value) {
        match encode_result(id, result).ok().and_then(pack_frame) {
            Some(frame) => self.unicast_frame(conn_id, frame),
            None => self.send_event(ServerNotice::Error {
                source: None,
                message: cap("the result frame exceeded 1 MiB"),
            }),
        }
    }

    pub(crate) fn send_error(&self, conn_id: ConnId, id: Option<u64>, code: i64, message: &str) {
        if let Some(frame) = encode_error(id, code, message).ok().and_then(pack_frame) {
            self.unicast_frame(conn_id, frame);
        }
    }

    pub(crate) fn push_bus(&self, name: &str, payload: mancer_lua::EventPayload) {
        let mut bus = lock(&self.bus);
        if bus.len() >= 64 {
            bus.remove(0);
        }
        bus.push(BusEvent {
            name: name.to_string(),
            payload,
        });
    }

    pub(crate) fn drain_bus(&self) -> Vec<BusEvent> {
        std::mem::take(&mut *lock(&self.bus))
    }

    pub(crate) fn send_notice_to_conn(&self, conn_id: ConnId, notice: ServerNotice) {
        let Some(frame) = encode_event(&notice).ok().and_then(pack_frame) else {
            return;
        };
        let conns = lock(&self.connections);
        if let Some(entry) = conns.get(&conn_id) {
            let _ = entry.tx.try_send(frame);
        }
    }

    pub(crate) fn send_event(&self, notice: ServerNotice) {
        let Some(frame) = encode_event(&notice).ok().and_then(pack_frame) else {
            return;
        };
        let mut evicted = Vec::new();
        {
            let mut conns = lock(&self.connections);
            for (&cid, entry) in conns.iter() {
                if entry.session.is_none() {
                    continue;
                }
                if let Err(TrySendError::Full(_) | TrySendError::Closed(_)) =
                    entry.tx.try_send(Arc::clone(&frame))
                {
                    evicted.push(cid);
                }
            }
            for cid in evicted {
                if let Some(removed) = conns.remove(&cid) {
                    removed.cancel.cancel();
                }
            }
        }
    }

    pub(crate) fn send_session_event(&self, session: &SessionId, notice: ServerNotice) {
        let Some(frame) = encode_event(&notice).ok().and_then(pack_frame) else {
            return;
        };
        let mut evicted = Vec::new();
        {
            let mut conns = lock(&self.connections);
            for (&cid, entry) in conns.iter() {
                if entry.session.as_ref() != Some(session) {
                    continue;
                }
                if let Err(TrySendError::Full(_) | TrySendError::Closed(_)) =
                    entry.tx.try_send(Arc::clone(&frame))
                {
                    evicted.push(cid);
                }
            }
            for cid in evicted {
                if let Some(removed) = conns.remove(&cid) {
                    removed.cancel.cancel();
                }
            }
        }
    }

    fn unicast_frame(&self, conn_id: ConnId, frame: Arc<[u8]>) {
        let mut conns = lock(&self.connections);
        let should_evict = match conns.get(&conn_id) {
            Some(entry) => matches!(
                entry.tx.try_send(frame),
                Err(TrySendError::Full(_) | TrySendError::Closed(_))
            ),
            None => false,
        };
        if should_evict && let Some(removed) = conns.remove(&conn_id) {
            removed.cancel.cancel();
        }
    }
}

fn pack_frame(mut bytes: Vec<u8>) -> Option<Arc<[u8]>> {
    if bytes.len() > MAX_FRAME_BYTES {
        return None;
    }
    bytes.push(b'\n');
    Some(Arc::from(bytes))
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
