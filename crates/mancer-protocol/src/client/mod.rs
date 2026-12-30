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
use crate::git::{GitBranchList, GitCommitMessage, GitDiff, GitGraph, GitRepoList, GitStatus};
use crate::message::{
    AgentConfig, AgentSection, ApprovalList, AskMode, BotConfig, BotId, BotList, BotSummary,
    Decision, DeletedThread, FeatureFlags, FsFile, FsListing, FsWritten, JobList, JobSave,
    LiveViewOpened, LogRecord, METHOD_ANSWER, METHOD_APPROVAL_LIST, METHOD_BOT_DELETE,
    METHOD_BOT_LIST, METHOD_BOT_LIVE_VIEW, METHOD_BOT_PAUSE, METHOD_BOT_RELEASE_TAKEOVER,
    METHOD_BOT_SAVE, METHOD_BOT_WAKE, METHOD_CANCEL, METHOD_CLEAR, METHOD_CONFIG_GET,
    METHOD_CONFIG_SET, METHOD_DECIDE, METHOD_DELETE, METHOD_FEATURES_GET, METHOD_FEATURES_SET,
    METHOD_FS_LIST, METHOD_FS_READ, METHOD_FS_WRITE, METHOD_GIT_BRANCHES, METHOD_GIT_CHECKOUT,
    METHOD_GIT_COMMIT, METHOD_GIT_DIFF, METHOD_GIT_DISCARD, METHOD_GIT_FETCH,
    METHOD_GIT_GENERATE_COMMIT_MESSAGE, METHOD_GIT_GRAPH, METHOD_GIT_PULL, METHOD_GIT_PUSH,
    METHOD_GIT_REPOS, METHOD_GIT_STAGE, METHOD_GIT_STATUS, METHOD_GIT_SYNC, METHOD_GIT_UNSTAGE,
    METHOD_JOB_LIST, METHOD_JOB_PAUSE, METHOD_JOB_REMOVE, METHOD_JOB_RESUME, METHOD_JOB_RUN,
    METHOD_JOB_SAVE, METHOD_MODEL, METHOD_MODELS, METHOD_OPEN, METHOD_PATHS,
    METHOD_PERMISSIONS_GET, METHOD_PERMISSIONS_SET, METHOD_PROMPT, METHOD_QUESTION_LIST,
    METHOD_REVIEW_ACCEPT, METHOD_REVIEW_DIFF, METHOD_REVIEW_LIST, METHOD_REVIEW_TOSS,
    METHOD_RULES_DELETE, METHOD_RULES_LIST, METHOD_RULES_PUT, METHOD_SERVICE_LIST,
    METHOD_SERVICE_LOGS, METHOD_SERVICE_PERSIST, METHOD_SERVICE_RESTART, METHOD_SERVICE_SET,
    METHOD_SERVICE_START, METHOD_SERVICE_STOP, METHOD_SETUP_SAVE_KEY, METHOD_SETUP_STATUS,
    METHOD_START, METHOD_TERMINAL_CLOSE, METHOD_TERMINAL_OPEN, METHOD_TERMINAL_RESIZE,
    METHOD_TERMINAL_WRITE, METHOD_THINKING, METHOD_THREAD_COMMENT, METHOD_THREAD_LOG,
    METHOD_THREAD_MOUNT, METHOD_THREAD_REWIND, METHOD_THREADS, METHOD_WORKTREE_CLEANUP,
    METHOD_WORKTREE_GET, ModelList, OpenTarget, OpenedThread, PathList, PermissionRequest,
    PromptRule, QuestionAnswer, QuestionList, QuestionRequest, RequestId, ReviewDiff, ReviewList,
    ReviewRow, ServerNotice, ServiceList, ServiceLogs, ServiceRestart, ServiceStatus, SessionId,
    SessionStarted, SetupKey, SetupStatus, TerminalOpened, ThreadList, ThreadLogPage, ThreadMount,
    ThreadRewind, ThreadRow, TurnSource, WorkspacePlan, WorktreeConfig,
};

mod git_commit;
mod prompt;
mod service_review;
mod terminal;
mod thread_rule;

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

fn mode_from_value(value: Value) -> Result<AskMode, ProtocolError> {
    let mode = value
        .get("mode")
        .and_then(Value::as_str)
        .ok_or_else(|| ProtocolError::Json("missing mode".to_string()))?;
    AskMode::parse(mode).ok_or_else(|| ProtocolError::Json("unknown permission mode".to_string()))
}

fn rules_from_value(value: Value) -> Result<Vec<PromptRule>, ProtocolError> {
    let rules = value
        .get("rules")
        .cloned()
        .ok_or_else(|| ProtocolError::Json("missing rules".to_string()))?;
    serde_json::from_value(rules).map_err(|source| ProtocolError::Json(source.to_string()))
}

pub struct Client {
    shared: Arc<Shared>,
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
                        source: None,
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
                source: None,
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
mod tests;
