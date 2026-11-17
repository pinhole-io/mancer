//! Local process supervisor.
//!
//! Lua records a service spec. This crate validates it and runs the process.
//! The desktop client does not link this crate.

mod error;
mod spec;
mod supervisor;

pub use error::ServiceError;
pub use spec::{
    Draft, DraftHealth, Health, Lifetime, OnCrash, RestartPolicy, Spec, State, TcpPort, apply_port,
    lua_source, validate_persistent,
};
pub use supervisor::{Notice, Status, Supervisor};
