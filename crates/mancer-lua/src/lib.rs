//! Sandboxed Lua for config, permission rules, and memory middleware.
//!
//! One Lua state lives on a dedicated thread. Hook jobs go to that thread.

mod error;
mod jobs;
mod memory;
mod permissions;
mod runtime;
mod services;

pub use error::LuaError;
pub use memory::{InMemoryStore, MemoryStore};
pub use permissions::{Outcome, Permissions, Query};
pub use runtime::{AgentSpec, HookNote, JobFire, PromptEffect, Reload, Runtime, UpdateEffect};

pub const PROMPT_BUDGET: std::time::Duration = std::time::Duration::from_millis(200);
pub const UPDATE_BUDGET: std::time::Duration = std::time::Duration::from_millis(50);
pub const TURN_BUDGET: std::time::Duration = std::time::Duration::from_millis(200);
