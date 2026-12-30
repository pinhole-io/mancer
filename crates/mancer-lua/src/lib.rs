//! Sandboxed Lua for config, permission rules, and memory middleware.
//!
//! One Lua state lives on a dedicated thread. Hook jobs go to that thread.

mod bots;
mod check;
mod chief;
mod env;
mod error;
mod jobs;
mod memory;
mod permissions;
mod runtime;
mod service_source;
mod services;

pub use bots::BotSpec;
pub use chief::{CHIEF_TOOLS, ChiefSpec, SystemMode};
pub use env::env_key_allowed;
pub use error::LuaError;
pub use jobs::EventPayload;
pub use memory::{InMemoryStore, MemoryStore};
pub use permissions::{Outcome, PermissionSource, Permissions, Query, ScopeTarget};
pub use runtime::{
    AgentSpec, DecideQuery, HookBudget, HookNote, HookScope, JobFire, PromptEffect, Reload,
    Runtime, TurnEnd, UpdateEffect, UpdateInput, WaitScope,
};
pub use service_source::with_restart_policy;

pub const PROMPT_BUDGET: std::time::Duration = std::time::Duration::from_millis(200);
pub const UPDATE_BUDGET: std::time::Duration = std::time::Duration::from_millis(50);
pub const TURN_BUDGET: std::time::Duration = std::time::Duration::from_millis(200);
