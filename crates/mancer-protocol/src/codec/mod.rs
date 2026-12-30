use std::io::{BufRead, Write};

use serde::Serialize;
use serde_json::{Value, json};

use crate::error::{CODE_INVALID, CODE_METHOD, CODE_PARAMS, CODE_PARSE, ProtocolError};
use crate::git::{
    MAX_COMMIT_MESSAGE, MAX_GIT_PATHS, valid_commit_message, valid_git_ref, valid_git_sha,
};
use crate::message::{
    AgentConfig, AskMode, BotConfig, BotId, Decision, FeatureFlags, JobSave, MAX_AGENT_ARGS,
    MAX_AGENTS, MAX_FS_BYTES, MAX_HOST_FOLDER, MAX_LOG_TEXT, MAX_TERMINAL_WRITE, METHOD_ANSWER,
    METHOD_APPROVAL_LIST, METHOD_BOT_DELETE, METHOD_BOT_LIST, METHOD_BOT_LIVE_VIEW,
    METHOD_BOT_PAUSE, METHOD_BOT_RELEASE_TAKEOVER, METHOD_BOT_SAVE, METHOD_BOT_WAKE, METHOD_CANCEL,
    METHOD_CLEAR, METHOD_CONFIG_GET, METHOD_CONFIG_SET, METHOD_DECIDE, METHOD_DELETE, METHOD_EVENT,
    METHOD_FEATURES_GET, METHOD_FEATURES_SET, METHOD_FS_LIST, METHOD_FS_READ, METHOD_FS_WRITE,
    METHOD_GIT_BRANCHES, METHOD_GIT_CHECKOUT, METHOD_GIT_COMMIT, METHOD_GIT_DIFF,
    METHOD_GIT_DISCARD, METHOD_GIT_FETCH, METHOD_GIT_GENERATE_COMMIT_MESSAGE, METHOD_GIT_GRAPH,
    METHOD_GIT_PULL, METHOD_GIT_PUSH, METHOD_GIT_REPOS, METHOD_GIT_STAGE, METHOD_GIT_STATUS,
    METHOD_GIT_SYNC, METHOD_GIT_UNSTAGE, METHOD_JOB_LIST, METHOD_JOB_PAUSE, METHOD_JOB_REMOVE,
    METHOD_JOB_RESUME, METHOD_JOB_RUN, METHOD_JOB_SAVE, METHOD_MODEL, METHOD_MODELS, METHOD_OPEN,
    METHOD_PATHS, METHOD_PERMISSIONS_GET, METHOD_PERMISSIONS_SET, METHOD_PROMPT,
    METHOD_QUESTION_LIST, METHOD_REVIEW_ACCEPT, METHOD_REVIEW_DIFF, METHOD_REVIEW_LIST,
    METHOD_REVIEW_TOSS, METHOD_RULES_DELETE, METHOD_RULES_LIST, METHOD_RULES_PUT,
    METHOD_SERVICE_LIST, METHOD_SERVICE_LOGS, METHOD_SERVICE_PERSIST, METHOD_SERVICE_RESTART,
    METHOD_SERVICE_SET, METHOD_SERVICE_START, METHOD_SERVICE_STOP, METHOD_SETUP_SAVE_KEY,
    METHOD_SETUP_STATUS, METHOD_START, METHOD_TERMINAL_CLOSE, METHOD_TERMINAL_OPEN,
    METHOD_TERMINAL_RESIZE, METHOD_TERMINAL_WRITE, METHOD_THINKING, METHOD_THREAD_COMMENT,
    METHOD_THREAD_LOG, METHOD_THREAD_MOUNT, METHOD_THREAD_REWIND, METHOD_THREADS,
    METHOD_WORKTREE_CLEANUP, METHOD_WORKTREE_GET, OpenTarget, RequestId, RuleApply, ServerNotice,
    SessionId, SetupKey, TurnSource, WorkspacePlan, parse_setup_key, valid_agent_name,
    valid_agent_word, valid_host_folder, valid_job_target, valid_terminal_grid, valid_terminal_id,
    valid_thread_id, valid_workspace_path,
};
use crate::socket::{MAX_FRAME_BYTES, set_mode};

mod bot;
mod client;
mod client_automation;
mod client_settings;
mod client_workspace;
mod encode_rule;
mod frame;
mod git_diff;
mod newline;
mod optional;
mod types;

use bot::{
    answer_params, bot_id_params, bot_live_view_params, bot_save_params, bot_wake_params,
    decide_params, fs_path_params, fs_write_params, reject_params, service_id_params,
    service_set_params, service_start_params,
};
pub use client::decode_client_frame;
use encode_rule::{
    config_get_params, features_params, job_id_params, job_save_params, path_params,
    permissions_params, review_id_params, rules_delete_params, rules_put_params,
    terminal_id_params, terminal_open_params, terminal_resize_params, terminal_write_params,
};
pub use encode_rule::{encode_error, encode_event, encode_request, encode_result};
use frame::RulesPutParams;
pub use frame::{ServerLine, read_frame, write_frame};
use git_diff::{
    git_checkout_params, git_commit_params, git_diff_params, git_graph_params, git_paths_params,
    git_repo_params,
};
use newline::{config_set_params, session_params, setup_key_params, target_params};
pub use optional::{cap, chmod_socket, decode_server_line};
use optional::{
    folder_params, model_params, open_params, prompt_params, thinking_params,
    thread_comment_params, thread_log_params, thread_rewind_params,
};
pub use types::ClientFrame;

#[cfg(test)]
mod tests;
