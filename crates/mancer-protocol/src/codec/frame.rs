use super::newline::{drain_until_newline, pop_newline};
use super::*;

pub fn read_frame(reader: &mut impl BufRead) -> Result<Vec<u8>, ProtocolError> {
    let mut buf = Vec::new();
    loop {
        let available = reader.fill_buf().map_err(|source| ProtocolError::Io {
            path: std::path::PathBuf::from("socket"),
            source,
        })?;
        if available.is_empty() {
            if buf.is_empty() {
                return Err(ProtocolError::Disconnected);
            }
            return Err(ProtocolError::Message(
                "the frame has no newline".to_string(),
            ));
        }
        if let Some(pos) = available.iter().position(|byte| *byte == b'\n') {
            if buf.len().saturating_add(pos) > MAX_FRAME_BYTES {
                reader.consume(pos.saturating_add(1));
                return Err(ProtocolError::FrameTooLarge);
            }
            buf.extend_from_slice(&available[..=pos]);
            reader.consume(pos.saturating_add(1));
            pop_newline(&mut buf);
            return Ok(buf);
        }
        if buf.len().saturating_add(available.len()) > MAX_FRAME_BYTES {
            drain_until_newline(reader)?;
            return Err(ProtocolError::FrameTooLarge);
        }
        let count = available.len();
        buf.extend_from_slice(available);
        reader.consume(count);
    }
}

pub fn write_frame(writer: &mut impl Write, bytes: &[u8]) -> Result<(), ProtocolError> {
    if bytes.len() > MAX_FRAME_BYTES {
        return Err(ProtocolError::FrameTooLarge);
    }
    writer
        .write_all(bytes)
        .and_then(|_| writer.write_all(b"\n"))
        .and_then(|_| writer.flush())
        .map_err(|source| ProtocolError::Io {
            path: std::path::PathBuf::from("socket"),
            source,
        })
}

pub(super) struct RulesPutParams {
    pub(super) session_id: SessionId,
    pub(super) rule_id: String,
    pub(super) previous_id: Option<String>,
    pub(super) mode: RuleApply,
    pub(super) description: String,
    pub(super) paths: Vec<String>,
    pub(super) body: String,
}

#[derive(Debug)]
pub enum ServerLine {
    Result { id: u64, result: Value },
    Error { id: u64, message: String },
    Event(ServerNotice),
}
