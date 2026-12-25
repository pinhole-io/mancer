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
    METHOD_SERVICE_LOGS, METHOD_SERVICE_PERSIST, METHOD_SERVICE_RESTART, METHOD_SERVICE_START,
    METHOD_SERVICE_STOP, METHOD_SETUP_SAVE_KEY, METHOD_SETUP_STATUS, METHOD_START,
    METHOD_TERMINAL_CLOSE, METHOD_TERMINAL_OPEN, METHOD_TERMINAL_RESIZE, METHOD_TERMINAL_WRITE,
    METHOD_THINKING, METHOD_THREAD_COMMENT, METHOD_THREAD_LOG, METHOD_THREAD_MOUNT,
    METHOD_THREAD_REWIND, METHOD_THREADS, METHOD_WORKTREE_CLEANUP, METHOD_WORKTREE_GET, ModelList,
    OpenTarget, OpenedThread, PathList, PermissionRequest, PromptRule, QuestionAnswer,
    QuestionList, QuestionRequest, RequestId, ReviewDiff, ReviewList, ReviewRow, ServerNotice,
    ServiceList, ServiceLogs, ServiceStatus, SessionId, SessionStarted, SetupKey, SetupStatus,
    TerminalOpened, ThreadList, ThreadLogPage, ThreadMount, ThreadRewind, ThreadRow, TurnSource,
    WorkspacePlan, WorktreeConfig,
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

    pub fn session_start(&self) -> Result<SessionStarted, ProtocolError> {
        let value = self.call(METHOD_START, json!({}))?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub fn prompt(
        &self,
        session: &SessionId,
        target: &TurnSource,
        text: &str,
    ) -> Result<(), ProtocolError> {
        self.prompt_from(session, target, text, None)
    }

    pub fn prompt_from(
        &self,
        session: &SessionId,
        target: &TurnSource,
        text: &str,
        resume_user: Option<u32>,
    ) -> Result<(), ProtocolError> {
        let mut params = json!({
            "session_id": session.as_str(),
            "target": target,
            "text": text,
        });
        if let Some(index) = resume_user {
            params["resume_user"] = json!(index);
        }
        self.call(METHOD_PROMPT, params)?;
        Ok(())
    }

    pub fn cancel(&self, session: &SessionId, target: &TurnSource) -> Result<(), ProtocolError> {
        self.call(
            METHOD_CANCEL,
            json!({
                "session_id": session.as_str(),
                "target": target,
            }),
        )?;
        Ok(())
    }

    pub fn decide(
        &self,
        session: &SessionId,
        request: &RequestId,
        decision: Decision,
    ) -> Result<(), ProtocolError> {
        self.call(
            METHOD_DECIDE,
            json!({
                "session_id": session.as_str(),
                "request_id": request.as_str(),
                "decision": decision.as_str(),
            }),
        )?;
        Ok(())
    }

    pub fn approvals(&self, session: &SessionId) -> Result<Vec<PermissionRequest>, ProtocolError> {
        let value = self.call(
            METHOD_APPROVAL_LIST,
            json!({ "session_id": session.as_str() }),
        )?;
        let list: ApprovalList = serde_json::from_value(value)
            .map_err(|source| ProtocolError::Json(source.to_string()))?;
        Ok(list.approvals)
    }

    pub fn questions(&self, session: &SessionId) -> Result<Vec<QuestionRequest>, ProtocolError> {
        let value = self.call(
            METHOD_QUESTION_LIST,
            json!({ "session_id": session.as_str() }),
        )?;
        let list: QuestionList = serde_json::from_value(value)
            .map_err(|source| ProtocolError::Json(source.to_string()))?;
        Ok(list.questions)
    }

    pub fn answer(
        &self,
        session: &SessionId,
        request: &RequestId,
        answer: &QuestionAnswer,
    ) -> Result<(), ProtocolError> {
        let params = match answer {
            QuestionAnswer::Cancel => json!({
                "session_id": session.as_str(),
                "request_id": request.as_str(),
                "cancel": true,
            }),
            QuestionAnswer::Text(text) => json!({
                "session_id": session.as_str(),
                "request_id": request.as_str(),
                "text": text,
            }),
        };
        self.call(METHOD_ANSWER, params)?;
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
        target: &OpenTarget,
        folder: Option<&str>,
    ) -> Result<OpenedThread, ProtocolError> {
        self.open_workspace(session, target, folder, None)
    }

    pub fn open_workspace(
        &self,
        session: &SessionId,
        target: &OpenTarget,
        folder: Option<&str>,
        workspace: Option<&WorkspacePlan>,
    ) -> Result<OpenedThread, ProtocolError> {
        let mut params = json!({
            "session_id": session.as_str(),
            "target": target,
        });
        if let Some(folder) = folder.filter(|folder| !folder.is_empty()) {
            params["folder"] = json!(folder);
        }
        if let Some(workspace) = workspace {
            params["workspace"] = serde_json::to_value(workspace)
                .map_err(|source| ProtocolError::Json(source.to_string()))?;
        }
        let value = self.call(METHOD_OPEN, params)?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub fn models(
        &self,
        session: &SessionId,
        target: &TurnSource,
    ) -> Result<ModelList, ProtocolError> {
        let value = self.call(
            METHOD_MODELS,
            json!({ "session_id": session.as_str(), "target": target }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub fn set_model(
        &self,
        session: &SessionId,
        target: &TurnSource,
        model: &str,
    ) -> Result<ModelList, ProtocolError> {
        let value = self.call(
            METHOD_MODEL,
            json!({
                "session_id": session.as_str(),
                "target": target,
                "model": model,
            }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub fn set_thinking(
        &self,
        session: &SessionId,
        target: &TurnSource,
        level: &str,
    ) -> Result<(), ProtocolError> {
        self.call(
            METHOD_THINKING,
            json!({
                "session_id": session.as_str(),
                "target": target,
                "level": level,
            }),
        )?;
        Ok(())
    }

    pub fn delete_thread(
        &self,
        session: &SessionId,
        target: &TurnSource,
    ) -> Result<Option<OpenedThread>, ProtocolError> {
        let value = self.call(
            METHOD_DELETE,
            json!({
                "session_id": session.as_str(),
                "target": target,
            }),
        )?;
        let deleted: DeletedThread = serde_json::from_value(value)
            .map_err(|source| ProtocolError::Json(source.to_string()))?;
        Ok(deleted.opened)
    }

    pub fn clear_thread(
        &self,
        session: &SessionId,
        target: &TurnSource,
    ) -> Result<OpenedThread, ProtocolError> {
        let value = self.call(
            METHOD_CLEAR,
            json!({
                "session_id": session.as_str(),
                "target": target,
            }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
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

    pub fn features_get(&self, session: &SessionId) -> Result<FeatureFlags, ProtocolError> {
        let value = self.call(
            METHOD_FEATURES_GET,
            json!({ "session_id": session.as_str() }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub fn features_set(
        &self,
        session: &SessionId,
        flags: FeatureFlags,
    ) -> Result<FeatureFlags, ProtocolError> {
        let value = self.call(
            METHOD_FEATURES_SET,
            json!({
                "session_id": session.as_str(),
                "services": flags.services,
                "reviews": flags.reviews,
                "jobs": flags.jobs,
                "bots": flags.bots,
            }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub fn permissions_get(&self, session: &SessionId) -> Result<AskMode, ProtocolError> {
        let value = self.call(
            METHOD_PERMISSIONS_GET,
            json!({ "session_id": session.as_str() }),
        )?;
        mode_from_value(value)
    }

    pub fn permissions_set(
        &self,
        session: &SessionId,
        mode: AskMode,
    ) -> Result<AskMode, ProtocolError> {
        let value = self.call(
            METHOD_PERMISSIONS_SET,
            json!({
                "session_id": session.as_str(),
                "mode": mode.as_str(),
            }),
        )?;
        mode_from_value(value)
    }

    pub fn rules_list(&self, session: &SessionId) -> Result<Vec<PromptRule>, ProtocolError> {
        let value = self.call(METHOD_RULES_LIST, json!({ "session_id": session.as_str() }))?;
        rules_from_value(value)
    }

    pub fn rules_put(
        &self,
        session: &SessionId,
        rule: &PromptRule,
        previous_id: Option<&str>,
    ) -> Result<Vec<PromptRule>, ProtocolError> {
        let value = self.call(
            METHOD_RULES_PUT,
            json!({
                "session_id": session.as_str(),
                "id": rule.id,
                "previous_id": previous_id,
                "mode": rule.mode.as_str(),
                "description": rule.description,
                "paths": rule.paths,
                "body": rule.body,
            }),
        )?;
        rules_from_value(value)
    }

    pub fn rules_delete(
        &self,
        session: &SessionId,
        id: &str,
    ) -> Result<Vec<PromptRule>, ProtocolError> {
        let value = self.call(
            METHOD_RULES_DELETE,
            json!({
                "session_id": session.as_str(),
                "id": id,
            }),
        )?;
        rules_from_value(value)
    }

    pub fn setup_status(&self, session: &SessionId) -> Result<SetupStatus, ProtocolError> {
        let value = self.call(
            METHOD_SETUP_STATUS,
            json!({ "session_id": session.as_str() }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub fn setup_save_key(
        &self,
        session: &SessionId,
        key: &SetupKey,
    ) -> Result<SetupStatus, ProtocolError> {
        let provider = match key.provider {
            crate::message::SetupProvider::OpenAi => "openai",
            crate::message::SetupProvider::Gateway => "gateway",
        };
        let value = self.call(
            METHOD_SETUP_SAVE_KEY,
            json!({
                "session_id": session.as_str(),
                "provider": provider,
                "api_key": key.api_key,
                "base_url": key.base_url,
            }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub fn paths(
        &self,
        session: &SessionId,
        folder: &str,
        query: &str,
    ) -> Result<Vec<String>, ProtocolError> {
        let value = self.call(
            METHOD_PATHS,
            json!({
                "session_id": session.as_str(),
                "folder": folder,
                "query": query,
            }),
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

    pub fn reviews(
        &self,
        session: &SessionId,
        folder: &str,
    ) -> Result<Vec<ReviewRow>, ProtocolError> {
        let value = self.call(
            METHOD_REVIEW_LIST,
            json!({ "session_id": session.as_str(), "folder": folder }),
        )?;
        let list: ReviewList = serde_json::from_value(value)
            .map_err(|source| ProtocolError::Json(source.to_string()))?;
        Ok(list.reviews)
    }

    pub fn review_diff(
        &self,
        session: &SessionId,
        folder: &str,
        id: &str,
    ) -> Result<String, ProtocolError> {
        let value = self.call(
            METHOD_REVIEW_DIFF,
            json!({ "session_id": session.as_str(), "folder": folder, "id": id }),
        )?;
        let diff: ReviewDiff = serde_json::from_value(value)
            .map_err(|source| ProtocolError::Json(source.to_string()))?;
        Ok(diff.diff)
    }

    pub fn review_accept(
        &self,
        session: &SessionId,
        folder: &str,
        id: &str,
    ) -> Result<String, ProtocolError> {
        let value = self.call(
            METHOD_REVIEW_ACCEPT,
            json!({ "session_id": session.as_str(), "folder": folder, "id": id }),
        )?;
        Ok(value
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string())
    }

    pub fn worktree_config(&self, session: &SessionId) -> Result<WorktreeConfig, ProtocolError> {
        let value = self.call(
            METHOD_WORKTREE_GET,
            json!({ "session_id": session.as_str() }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub fn worktree_cleanup(&self, session: &SessionId) -> Result<u32, ProtocolError> {
        let value = self.call(
            METHOD_WORKTREE_CLEANUP,
            json!({ "session_id": session.as_str() }),
        )?;
        Ok(value.get("removed").and_then(Value::as_u64).unwrap_or(0) as u32)
    }

    pub fn review_toss(
        &self,
        session: &SessionId,
        folder: &str,
        id: &str,
    ) -> Result<(), ProtocolError> {
        self.call(
            METHOD_REVIEW_TOSS,
            json!({ "session_id": session.as_str(), "folder": folder, "id": id }),
        )?;
        Ok(())
    }

    pub fn thread_log(
        &self,
        session: &SessionId,
        target: &TurnSource,
        after: u64,
        limit: u32,
    ) -> Result<ThreadLogPage, ProtocolError> {
        let value = self.call(
            METHOD_THREAD_LOG,
            json!({
                "session_id": session.as_str(),
                "target": target,
                "after": after,
                "limit": limit,
            }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub fn thread_rewind(
        &self,
        session: &SessionId,
        target: &TurnSource,
        seq: u64,
    ) -> Result<ThreadRewind, ProtocolError> {
        let value = self.call(
            METHOD_THREAD_REWIND,
            json!({
                "session_id": session.as_str(),
                "target": target,
                "seq": seq,
            }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub fn thread_comment(
        &self,
        session: &SessionId,
        target: &TurnSource,
        parent: u64,
        text: &str,
    ) -> Result<LogRecord, ProtocolError> {
        let value = self.call(
            METHOD_THREAD_COMMENT,
            json!({
                "session_id": session.as_str(),
                "target": target,
                "parent": parent,
                "text": text,
            }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub fn thread_mount(
        &self,
        session: &SessionId,
        target: &TurnSource,
    ) -> Result<ThreadMount, ProtocolError> {
        let value = self.call(
            METHOD_THREAD_MOUNT,
            json!({ "session_id": session.as_str(), "target": target }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    /// Repositories under `folder`, including the repository that contains it.
    pub fn git_repos(
        &self,
        session: &SessionId,
        folder: &str,
    ) -> Result<GitRepoList, ProtocolError> {
        let value = self.call(
            METHOD_GIT_REPOS,
            json!({ "session_id": session.as_str(), "folder": folder }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    /// Branch and file status for one repository key.
    pub fn git_status(
        &self,
        session: &SessionId,
        folder: &str,
        repo: &str,
    ) -> Result<GitStatus, ProtocolError> {
        self.git_status_call(METHOD_GIT_STATUS, session, folder, repo, json!({}))
    }

    /// Stage `paths`. An empty list stages every change.
    pub fn git_stage(
        &self,
        session: &SessionId,
        folder: &str,
        repo: &str,
        paths: &[String],
    ) -> Result<GitStatus, ProtocolError> {
        self.git_paths_call(METHOD_GIT_STAGE, session, folder, repo, paths)
    }

    /// Unstage `paths`. An empty list unstages every change.
    pub fn git_unstage(
        &self,
        session: &SessionId,
        folder: &str,
        repo: &str,
        paths: &[String],
    ) -> Result<GitStatus, ProtocolError> {
        self.git_paths_call(METHOD_GIT_UNSTAGE, session, folder, repo, paths)
    }

    /// Restore tracked files and delete untracked files.
    pub fn git_discard(
        &self,
        session: &SessionId,
        folder: &str,
        repo: &str,
        paths: &[String],
    ) -> Result<GitStatus, ProtocolError> {
        self.git_paths_call(METHOD_GIT_DISCARD, session, folder, repo, paths)
    }

    /// Diff one worktree path, or one commit when `sha` is set.
    pub fn git_diff(
        &self,
        session: &SessionId,
        folder: &str,
        repo: &str,
        path: &str,
        staged: bool,
        sha: &str,
    ) -> Result<GitDiff, ProtocolError> {
        let value = self.call(
            METHOD_GIT_DIFF,
            json!({
                "session_id": session.as_str(),
                "folder": folder,
                "repo": repo,
                "path": path,
                "staged": staged,
                "sha": sha,
            }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    /// Commit staged changes. `stage_all` stages the worktree first.
    pub fn git_commit(
        &self,
        session: &SessionId,
        folder: &str,
        repo: &str,
        message: &str,
        amend: bool,
        stage_all: bool,
    ) -> Result<GitStatus, ProtocolError> {
        let value = self.call(
            METHOD_GIT_COMMIT,
            json!({
                "session_id": session.as_str(),
                "folder": folder,
                "repo": repo,
                "message": message,
                "amend": amend,
                "stage_all": stage_all,
            }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    /// Fetch, fast-forward, then push.
    pub fn git_sync(
        &self,
        session: &SessionId,
        folder: &str,
        repo: &str,
    ) -> Result<GitStatus, ProtocolError> {
        self.git_status_call(METHOD_GIT_SYNC, session, folder, repo, json!({}))
    }

    /// Fetch remotes for one repository.
    pub fn git_fetch(
        &self,
        session: &SessionId,
        folder: &str,
        repo: &str,
    ) -> Result<GitStatus, ProtocolError> {
        self.git_status_call(METHOD_GIT_FETCH, session, folder, repo, json!({}))
    }

    /// Fast-forward the current branch.
    pub fn git_pull(
        &self,
        session: &SessionId,
        folder: &str,
        repo: &str,
    ) -> Result<GitStatus, ProtocolError> {
        self.git_status_call(METHOD_GIT_PULL, session, folder, repo, json!({}))
    }

    /// Push the current branch.
    pub fn git_push(
        &self,
        session: &SessionId,
        folder: &str,
        repo: &str,
    ) -> Result<GitStatus, ProtocolError> {
        self.git_status_call(METHOD_GIT_PUSH, session, folder, repo, json!({}))
    }

    /// Local and remote branches.
    pub fn git_branches(
        &self,
        session: &SessionId,
        folder: &str,
        repo: &str,
    ) -> Result<GitBranchList, ProtocolError> {
        let value = self.call(
            METHOD_GIT_BRANCHES,
            json!({ "session_id": session.as_str(), "folder": folder, "repo": repo }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    /// Switch to `name`, or create it when `create` is set.
    pub fn git_checkout(
        &self,
        session: &SessionId,
        folder: &str,
        repo: &str,
        name: &str,
        create: bool,
    ) -> Result<GitStatus, ProtocolError> {
        let value = self.call(
            METHOD_GIT_CHECKOUT,
            json!({
                "session_id": session.as_str(),
                "folder": folder,
                "repo": repo,
                "name": name,
                "create": create,
            }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    /// Commit graph. `filter` is `auto`, `all`, or `branch:<name>`.
    pub fn git_graph(
        &self,
        session: &SessionId,
        folder: &str,
        repo: &str,
        filter: &str,
    ) -> Result<GitGraph, ProtocolError> {
        let value = self.call(
            METHOD_GIT_GRAPH,
            json!({
                "session_id": session.as_str(),
                "folder": folder,
                "repo": repo,
                "filter": filter,
            }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    /// Ask the model for a commit message from the current diff.
    pub fn git_generate_commit_message(
        &self,
        session: &SessionId,
        folder: &str,
        repo: &str,
    ) -> Result<GitCommitMessage, ProtocolError> {
        let value = self.call(
            METHOD_GIT_GENERATE_COMMIT_MESSAGE,
            json!({ "session_id": session.as_str(), "folder": folder, "repo": repo }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    fn git_status_call(
        &self,
        method: &str,
        session: &SessionId,
        folder: &str,
        repo: &str,
        extra: serde_json::Value,
    ) -> Result<GitStatus, ProtocolError> {
        let mut params = json!({
            "session_id": session.as_str(),
            "folder": folder,
            "repo": repo,
        });
        if let (Some(params), Some(extra)) = (params.as_object_mut(), extra.as_object()) {
            for (key, value) in extra {
                params.insert(key.clone(), value.clone());
            }
        }
        let value = self.call(method, params)?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    fn git_paths_call(
        &self,
        method: &str,
        session: &SessionId,
        folder: &str,
        repo: &str,
        paths: &[String],
    ) -> Result<GitStatus, ProtocolError> {
        self.git_status_call(method, session, folder, repo, json!({ "paths": paths }))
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
                "agent": draft.agent,
                "worktree": draft.worktree,
                "previous": draft.previous,
            }),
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

    pub fn bots(&self, session: &SessionId) -> Result<Vec<BotSummary>, ProtocolError> {
        let value = self.call(METHOD_BOT_LIST, json!({ "session_id": session.as_str() }))?;
        let list: BotList = serde_json::from_value(value)
            .map_err(|source| ProtocolError::Json(source.to_string()))?;
        Ok(list.bots)
    }

    pub fn bot_save(
        &self,
        session: &SessionId,
        bot: &BotConfig,
    ) -> Result<BotSummary, ProtocolError> {
        let value = self.call(
            METHOD_BOT_SAVE,
            json!({ "session_id": session.as_str(), "bot": bot }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub fn bot_delete(&self, session: &SessionId, bot_id: &BotId) -> Result<(), ProtocolError> {
        self.call(
            METHOD_BOT_DELETE,
            json!({ "session_id": session.as_str(), "bot_id": bot_id }),
        )?;
        Ok(())
    }

    pub fn bot_wake(
        &self,
        session: &SessionId,
        bot_id: &BotId,
        prompt: Option<&str>,
    ) -> Result<(), ProtocolError> {
        let mut params = json!({
            "session_id": session.as_str(),
            "bot_id": bot_id,
        });
        if let Some(prompt) = prompt.filter(|prompt| !prompt.is_empty()) {
            params["prompt"] = json!(prompt);
        }
        self.call(METHOD_BOT_WAKE, params)?;
        Ok(())
    }

    pub fn bot_pause(&self, session: &SessionId, bot_id: &BotId) -> Result<(), ProtocolError> {
        self.call(
            METHOD_BOT_PAUSE,
            json!({ "session_id": session.as_str(), "bot_id": bot_id }),
        )?;
        Ok(())
    }

    pub fn bot_live_view(
        &self,
        session: &SessionId,
        bot_id: &BotId,
        interactive: bool,
    ) -> Result<LiveViewOpened, ProtocolError> {
        let value = self.call(
            METHOD_BOT_LIVE_VIEW,
            json!({
                "session_id": session.as_str(),
                "bot_id": bot_id,
                "interactive": interactive,
            }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    pub fn bot_release_takeover(
        &self,
        session: &SessionId,
        bot_id: &BotId,
    ) -> Result<(), ProtocolError> {
        self.call(
            METHOD_BOT_RELEASE_TAKEOVER,
            json!({ "session_id": session.as_str(), "bot_id": bot_id }),
        )?;
        Ok(())
    }

    /// List one directory under `folder`.
    pub fn fs_list(
        &self,
        session: &SessionId,
        folder: &str,
        path: &str,
    ) -> Result<FsListing, ProtocolError> {
        let value = self.call(
            METHOD_FS_LIST,
            json!({
                "session_id": session.as_str(),
                "folder": folder,
                "path": path,
            }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    /// Read one text file under `folder`.
    pub fn fs_read(
        &self,
        session: &SessionId,
        folder: &str,
        path: &str,
    ) -> Result<FsFile, ProtocolError> {
        let value = self.call(
            METHOD_FS_READ,
            json!({
                "session_id": session.as_str(),
                "folder": folder,
                "path": path,
            }),
        )?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    /// Write one text file under `folder`. `expected_version` rejects a stale editor.
    pub fn fs_write(
        &self,
        session: &SessionId,
        folder: &str,
        path: &str,
        text: &str,
        expected_version: Option<&str>,
    ) -> Result<FsWritten, ProtocolError> {
        let mut params = json!({
            "session_id": session.as_str(),
            "folder": folder,
            "path": path,
            "text": text,
        });
        if let Some(version) = expected_version {
            params["expected_version"] = json!(version);
        }
        let value = self.call(METHOD_FS_WRITE, params)?;
        serde_json::from_value(value).map_err(|source| ProtocolError::Json(source.to_string()))
    }

    /// Start a shell in `folder`.
    pub fn terminal_open(
        &self,
        session: &SessionId,
        folder: &str,
        cols: u16,
        rows: u16,
    ) -> Result<TerminalOpened, ProtocolError> {
        let value = self.call(
            METHOD_TERMINAL_OPEN,
            json!({
                "session_id": session.as_str(),
                "folder": folder,
                "cols": cols,
                "rows": rows,
            }),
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
mod tests {
    use super::*;
    use crate::codec::{
        ClientFrame, decode_client_frame, encode_error, encode_event, encode_result,
    };
    use crate::error::CODE_METHOD;
    use crate::message::{
        BotPresence, BotVmMode, MemoryMarker, RequestSource, ServerNotice, SessionStarted, ToolKind,
    };
    use crate::socket::prepare_socket_dir;
    use std::io::BufReader;
    use std::os::unix::net::UnixListener;

    #[test]
    fn client_receives_typed_events_and_bot_summaries() -> Result<(), ProtocolError> {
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
        let started = client.session_start()?;
        assert_eq!(started.session_id.as_str(), "s-1");
        assert_eq!(started.project, "/tmp/work");

        let target = TurnSource::Agent {
            agent: "harn".to_string(),
            thread_id: "t-1".to_string(),
        };
        let waiter = Arc::clone(&client);
        let wait = std::thread::spawn(move || wait_for_event(&waiter));
        client.prompt(&started.session_id, &target, "hello")?;
        let notice = wait.join().map_err(|_| ProtocolError::Stopped)??;
        match notice {
            ServerNotice::Assistant { source, text } => {
                assert_eq!(source, target);
                assert_eq!(text, "hello back");
            }
            other => {
                return Err(ProtocolError::Message(format!(
                    "unexpected event {other:?}"
                )));
            }
        }

        let approvals = client.approvals(&started.session_id)?;
        assert_eq!(approvals.len(), 1);
        assert_eq!(approvals[0].title, "Run cargo test");

        let bots = client.bots(&started.session_id)?;
        assert_eq!(bots.len(), 1);
        assert_eq!(bots[0].config.id.as_str(), "qa-1");

        client.cancel(&started.session_id, &target)?;
        drop(client);
        server.join().map_err(|_| ProtocolError::Stopped)??;
        let _ = std::fs::remove_file(&path);
        Ok(())
    }

    fn wait_for_event(client: &Client) -> Result<ServerNotice, ProtocolError> {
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
        loop {
            let bytes = match read_frame(&mut read) {
                Ok(bytes) => bytes,
                Err(ProtocolError::Disconnected) => return Ok(()),
                Err(error) => return Err(error),
            };
            match decode_client_frame(&bytes) {
                ClientFrame::Start { id } => {
                    let started = SessionStarted {
                        session_id: SessionId::new("s-1")?,
                        project: "/tmp/work".to_string(),
                    };
                    write_frame(&mut write, &encode_result(id, &started)?)?;
                }
                ClientFrame::Prompt { id, target, .. } => {
                    let notice = ServerNotice::Assistant {
                        source: target.clone(),
                        text: "hello back".to_string(),
                    };
                    write_frame(&mut write, &encode_event(&notice)?)?;
                    write_frame(
                        &mut write,
                        &encode_event(&ServerNotice::Memory {
                            source: target,
                            marker: MemoryMarker::Saved,
                            text: "memory saved".to_string(),
                        })?,
                    )?;
                    write_frame(&mut write, &encode_result(id, &json!({}))?)?;
                }
                ClientFrame::ApprovalList { id, .. } => {
                    let list = ApprovalList {
                        approvals: vec![PermissionRequest {
                            id: RequestId::new("req-1")?,
                            source: RequestSource::Chief {
                                thread_id: "main".to_string(),
                            },
                            kind: ToolKind::Execute,
                            title: "Run cargo test".to_string(),
                            command: Some("cargo test".to_string()),
                            path: None,
                            project: Some("/tmp/work".to_string()),
                            resource: None,
                            input: "cargo test".to_string(),
                            expires_unix: Some(1_700_000_000),
                            requires_human: false,
                        }],
                    };
                    write_frame(&mut write, &encode_result(id, &list)?)?;
                }
                ClientFrame::BotList { id, .. } => {
                    let list = BotList {
                        bots: vec![BotSummary {
                            config: BotConfig {
                                id: BotId::new("qa-1")?,
                                name: "QA".to_string(),
                                role_prompt: "Test".to_string(),
                                vm_mode: BotVmMode::Browser,
                                model: "gpt-5".to_string(),
                                thinking: "low".to_string(),
                                profile_id: None,
                                credential_aliases: Vec::new(),
                                project: None,
                            },
                            presence: BotPresence::Idle,
                        }],
                    };
                    write_frame(&mut write, &encode_result(id, &list)?)?;
                }
                ClientFrame::Cancel { id, .. } => {
                    write_frame(&mut write, &encode_result(id, &json!({}))?)?;
                    return Ok(());
                }
                ClientFrame::Reject { id, code, message } => {
                    write_frame(&mut write, &encode_error(id, code, &message)?)?;
                }
                other => {
                    let id = frame_id(&other);
                    write_frame(
                        &mut write,
                        &encode_error(id, CODE_METHOD, "unknown method")?,
                    )?;
                }
            }
        }
    }

    fn frame_id(frame: &ClientFrame) -> Option<u64> {
        match frame {
            ClientFrame::Start { id }
            | ClientFrame::Prompt { id, .. }
            | ClientFrame::Cancel { id, .. }
            | ClientFrame::Decide { id, .. }
            | ClientFrame::Answer { id, .. }
            | ClientFrame::ApprovalList { id, .. }
            | ClientFrame::QuestionList { id, .. }
            | ClientFrame::Threads { id, .. }
            | ClientFrame::Open { id, .. }
            | ClientFrame::Models { id, .. }
            | ClientFrame::Model { id, .. }
            | ClientFrame::Thinking { id, .. }
            | ClientFrame::Paths { id, .. }
            | ClientFrame::Delete { id, .. }
            | ClientFrame::Clear { id, .. }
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
            | ClientFrame::BotList { id, .. }
            | ClientFrame::BotSave { id, .. }
            | ClientFrame::BotDelete { id, .. }
            | ClientFrame::BotWake { id, .. }
            | ClientFrame::BotPause { id, .. }
            | ClientFrame::BotLiveView { id, .. }
            | ClientFrame::BotReleaseTakeover { id, .. }
            | ClientFrame::ConfigGet { id, .. }
            | ClientFrame::ConfigSet { id, .. }
            | ClientFrame::FeaturesGet { id, .. }
            | ClientFrame::FeaturesSet { id, .. }
            | ClientFrame::PermissionsGet { id, .. }
            | ClientFrame::PermissionsSet { id, .. }
            | ClientFrame::RulesList { id, .. }
            | ClientFrame::RulesPut { id, .. }
            | ClientFrame::RulesDelete { id, .. }
            | ClientFrame::SetupStatus { id, .. }
            | ClientFrame::SetupSaveKey { id, .. }
            | ClientFrame::FsList { id, .. }
            | ClientFrame::FsRead { id, .. }
            | ClientFrame::FsWrite { id, .. }
            | ClientFrame::TerminalOpen { id, .. }
            | ClientFrame::TerminalWrite { id, .. }
            | ClientFrame::TerminalResize { id, .. }
            | ClientFrame::TerminalClose { id, .. }
            | ClientFrame::GitRepos { id, .. }
            | ClientFrame::GitStatus { id, .. }
            | ClientFrame::GitStage { id, .. }
            | ClientFrame::GitUnstage { id, .. }
            | ClientFrame::GitDiscard { id, .. }
            | ClientFrame::GitDiff { id, .. }
            | ClientFrame::GitCommit { id, .. }
            | ClientFrame::GitSync { id, .. }
            | ClientFrame::GitFetch { id, .. }
            | ClientFrame::GitPull { id, .. }
            | ClientFrame::GitPush { id, .. }
            | ClientFrame::GitBranches { id, .. }
            | ClientFrame::GitCheckout { id, .. }
            | ClientFrame::GitGraph { id, .. }
            | ClientFrame::GitGenerateCommitMessage { id, .. }
            | ClientFrame::ThreadLog { id, .. }
            | ClientFrame::ThreadRewind { id, .. }
            | ClientFrame::ThreadComment { id, .. }
            | ClientFrame::ThreadMount { id, .. }
            | ClientFrame::WorktreeGet { id, .. }
            | ClientFrame::WorktreeCleanup { id, .. } => Some(*id),
            ClientFrame::Reject { id, .. } => *id,
        }
    }
}
