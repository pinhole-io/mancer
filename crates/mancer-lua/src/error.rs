use std::path::PathBuf;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum LuaError {
    #[error("{0}")]
    Message(String),
    #[error("the lua thread stopped")]
    Stopped,
    #[error("failed to read {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}
