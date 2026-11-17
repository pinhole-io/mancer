use std::path::PathBuf;

use thiserror::Error;

pub const CODE_PARSE: i64 = -32700;
pub const CODE_INVALID: i64 = -32600;
pub const CODE_METHOD: i64 = -32601;
pub const CODE_PARAMS: i64 = -32602;
pub const CODE_SESSION_OPEN: i64 = -32001;
pub const CODE_NO_SESSION: i64 = -32002;
pub const CODE_NO_PERMISSION: i64 = -32003;
pub const CODE_TURN: i64 = -32004;
pub const CODE_INTERNAL: i64 = -32005;

#[derive(Debug, Error)]
pub enum ProtocolError {
    #[error("the socket frame is larger than 1 MiB")]
    FrameTooLarge,
    #[error("the peer closed the socket")]
    Disconnected,
    #[error("the socket client stopped")]
    Stopped,
    #[error("{0}")]
    Message(String),
    #[error("failed to use {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{0}")]
    Json(String),
}

impl ProtocolError {
    pub fn code(&self) -> i64 {
        match self {
            Self::FrameTooLarge | Self::Json(_) => CODE_PARSE,
            Self::Message(_) => CODE_INVALID,
            Self::Disconnected | Self::Stopped | Self::Io { .. } => CODE_INTERNAL,
        }
    }
}
