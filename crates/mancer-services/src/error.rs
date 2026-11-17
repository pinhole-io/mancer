use thiserror::Error;

#[derive(Debug, Error)]
pub enum ServiceError {
    #[error("{0}")]
    Message(String),
}

pub(crate) fn message(text: impl Into<String>) -> ServiceError {
    ServiceError::Message(text.into())
}
