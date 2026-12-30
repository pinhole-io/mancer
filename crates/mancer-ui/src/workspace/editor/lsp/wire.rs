//! LSP framing, file URIs, and diagnostic decoding.

use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};

use gpui_kit::component::highlighter::{Diagnostic, DiagnosticSeverity};
use gpui_kit::component::{Rope, RopeExt as _};
use lsp_types::{Position, Range};
use serde::Deserialize;
use serde_json::Value;

use super::super::syntax::visible_range;

const MAX_HEADER_BYTES: u64 = 1024;
const MAX_HEADERS: usize = 16;
const MAX_MESSAGE_BYTES: usize = 8 * 1024 * 1024;
const MAX_DIAGNOSTICS: usize = 500;
const MAX_TEXT_CHARS: usize = 2000;
const MAX_RAW_DIAGNOSTIC_BYTES: usize = 16 * 1024;
const MAX_RAW_BYTES: usize = 256 * 1024;

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

/// Write one framed JSON-RPC message.
pub(super) fn write_message(out: &mut impl Write, message: &Value) -> io::Result<()> {
    let body = serde_json::to_vec(message).map_err(|_| invalid("unencodable message"))?;
    write!(out, "Content-Length: {}\r\n\r\n", body.len())?;
    out.write_all(&body)?;
    out.flush()
}

/// Read one framed JSON-RPC message. `None` is a clean end of stream.
pub(super) fn read_message(input: &mut impl BufRead) -> io::Result<Option<Value>> {
    let mut length = None;
    for index in 0..MAX_HEADERS {
        let mut line = String::new();
        let read = input.by_ref().take(MAX_HEADER_BYTES).read_line(&mut line)?;
        if read == 0 {
            return if index == 0 {
                Ok(None)
            } else {
                Err(invalid("truncated header"))
            };
        }
        if !line.ends_with('\n') {
            return Err(invalid("header too long"));
        }
        let line = line.trim_end();
        if line.is_empty() {
            let length = length.ok_or_else(|| invalid("missing Content-Length"))?;
            let mut body = vec![0; length];
            input.read_exact(&mut body)?;
            return serde_json::from_slice(&body)
                .map(Some)
                .map_err(|_| invalid("body is not JSON"));
        }
        if let Some((key, value)) = line.split_once(':')
            && key.eq_ignore_ascii_case("content-length")
        {
            let value: usize = value
                .trim()
                .parse()
                .map_err(|_| invalid("bad Content-Length"))?;
            if value > MAX_MESSAGE_BYTES {
                return Err(invalid("message too large"));
            }
            length = Some(value);
        }
    }
    Err(invalid("too many headers"))
}

/// A `file://` URI for an absolute path.
pub(super) fn file_uri(path: &Path) -> String {
    let mut uri = String::from("file://");
    for &byte in path.as_os_str().as_encoded_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'_' | b'.' | b'~') {
            uri.push(char::from(byte));
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}

/// The path of a `file://` URI. Other schemes and invalid UTF-8 return `None`.
pub(super) fn uri_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    if !rest.starts_with('/') {
        return None;
    }
    let mut bytes = Vec::with_capacity(rest.len());
    let mut iter = rest.bytes();
    while let Some(byte) = iter.next() {
        if byte == b'%' {
            let high = char::from(iter.next()?).to_digit(16)?;
            let low = char::from(iter.next()?).to_digit(16)?;
            bytes.push(u8::try_from(high * 16 + low).ok()?);
        } else {
            bytes.push(byte);
        }
    }
    String::from_utf8(bytes).ok().map(PathBuf::from)
}

/// How a server counts columns.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Encoding {
    Utf8,
    #[default]
    Utf16,
    Utf32,
}

impl Encoding {
    pub(super) fn from_capabilities(capabilities: &Value) -> Self {
        match capabilities.get("positionEncoding").and_then(Value::as_str) {
            Some("utf-8") => Self::Utf8,
            Some("utf-32") => Self::Utf32,
            _ => Self::Utf16,
        }
    }

    fn units(self, ch: char) -> usize {
        match self {
            Self::Utf8 => ch.len_utf8(),
            Self::Utf16 => ch.len_utf16(),
            Self::Utf32 => 1,
        }
    }

    /// The byte offset of a server position. Positions past the end clamp.
    pub(super) fn offset(self, text: &Rope, position: Position) -> usize {
        let row = position.line as usize;
        if row >= text.lines_len() {
            return text.len();
        }
        let start = text.line_start_offset(row);
        let target = position.character as usize;
        let mut units = 0;
        let mut bytes = 0;
        for ch in text.slice_line(row).chars() {
            if units >= target {
                break;
            }
            units += self.units(ch);
            bytes += ch.len_utf8();
        }
        start + bytes
    }

    /// The server position of a byte offset.
    pub(super) fn position(self, text: &Rope, offset: usize) -> Position {
        let point = text.offset_to_point(offset);
        let units: usize = text
            .slice_line(point.row)
            .slice(..point.column)
            .chars()
            .map(|ch| self.units(ch))
            .sum();
        Position::new(column(point.row), column(units))
    }

    /// A server position in editor character columns.
    pub(crate) fn to_editor(self, text: &Rope, position: Position) -> Position {
        text.offset_to_position(self.offset(text, position))
    }

    /// A server range in editor character columns. `None` when it is reversed.
    pub(super) fn range_to_editor(self, text: &Rope, range: Range) -> Option<Range> {
        let start = self.offset(text, range.start);
        let end = self.offset(text, range.end);
        (start <= end).then(|| editor_range(text, start..end))
    }
}

fn column(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

/// A byte range in editor character columns.
pub(super) fn editor_range(text: &Rope, range: std::ops::Range<usize>) -> Range {
    Range::new(
        text.offset_to_position(range.start),
        text.offset_to_position(range.end),
    )
}

#[derive(Debug, Deserialize)]
struct WireDiagnostic {
    range: Range,
    severity: Option<u8>,
    code: Option<Value>,
    source: Option<String>,
    message: String,
}

/// Diagnostics a server published for one document.
#[derive(Debug)]
pub(crate) struct Published {
    pub(crate) path: PathBuf,
    pub(crate) version: Option<i64>,
    encoding: Encoding,
    items: Vec<WireDiagnostic>,
    /// The same items as the server sent them, for code action requests.
    raw: Vec<Value>,
}

fn bounded(text: &str) -> String {
    text.chars().take(MAX_TEXT_CHARS).collect()
}

impl Published {
    /// Decode `textDocument/publishDiagnostics` params. Malformed items are skipped.
    pub(super) fn decode(params: &Value, encoding: Encoding) -> Option<Self> {
        let path = uri_path(params.get("uri")?.as_str()?)?;
        let mut items = Vec::new();
        let mut raw = Vec::new();
        let mut raw_bytes = 0;
        for item in params
            .get("diagnostics")?
            .as_array()?
            .iter()
            .take(MAX_DIAGNOSTICS)
        {
            let Ok(decoded) = WireDiagnostic::deserialize(item) else {
                continue;
            };
            items.push(decoded);
            let size = serde_json::to_vec(item).map_or(usize::MAX, |bytes| bytes.len());
            if size <= MAX_RAW_DIAGNOSTIC_BYTES && raw_bytes + size <= MAX_RAW_BYTES {
                raw_bytes += size;
                raw.push(item.clone());
            }
        }
        Some(Self {
            path,
            version: params.get("version").and_then(Value::as_i64),
            encoding,
            items,
            raw,
        })
    }

    pub(super) fn raw(&self) -> &[Value] {
        &self.raw
    }

    /// Editor diagnostics against `text`, in document order.
    pub(crate) fn to_editor(&self, text: &Rope, server: &str) -> Vec<Diagnostic> {
        let mut out: Vec<(usize, Diagnostic)> = self
            .items
            .iter()
            .map(|item| {
                let start = self.encoding.offset(text, item.range.start);
                let end = self.encoding.offset(text, item.range.end);
                let severity = match item.severity {
                    Some(1) | None => DiagnosticSeverity::Error,
                    Some(2) => DiagnosticSeverity::Warning,
                    Some(3) => DiagnosticSeverity::Info,
                    Some(_) => DiagnosticSeverity::Hint,
                };
                let source = item.source.as_deref().unwrap_or(server);
                let mut diagnostic =
                    Diagnostic::new(visible_range(text, start..end), bounded(&item.message))
                        .with_severity(severity)
                        .with_source(bounded(source));
                match &item.code {
                    Some(Value::String(code)) => diagnostic = diagnostic.with_code(bounded(code)),
                    Some(Value::Number(code)) => {
                        diagnostic = diagnostic.with_code(code.to_string())
                    }
                    _ => {}
                }
                (start, diagnostic)
            })
            .collect();
        out.sort_by_key(|(start, _)| *start);
        out.into_iter().map(|(_, diagnostic)| diagnostic).collect()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_message_round_trips() {
        let mut buffer = Vec::new();
        let message = json!({"jsonrpc": "2.0", "method": "x"});
        write_message(&mut buffer, &message).unwrap();
        let mut input = buffer.as_slice();
        assert_eq!(read_message(&mut input).unwrap(), Some(message));
        assert_eq!(read_message(&mut input).unwrap(), None);
    }

    #[test]
    fn oversized_or_missing_lengths_are_rejected() {
        let huge = format!("Content-Length: {}\r\n\r\n", MAX_MESSAGE_BYTES + 1);
        assert!(read_message(&mut huge.as_bytes()).is_err());
        assert!(read_message(&mut &b"X: 1\r\n\r\n{}"[..]).is_err());
        let long = "a".repeat(4096);
        assert!(read_message(&mut long.as_bytes()).is_err());
    }

    #[test]
    fn file_uris_round_trip_special_characters() {
        let path = Path::new("/tmp/a b/#c%d/é.rs");
        let uri = file_uri(path);
        assert_eq!(uri, "file:///tmp/a%20b/%23c%25d/%C3%A9.rs");
        assert_eq!(uri_path(&uri).as_deref(), Some(path));
        assert_eq!(uri_path("https://example.com/a"), None);
        assert_eq!(uri_path("file:///a%zz"), None);
    }

    #[test]
    fn utf16_columns_become_character_columns() {
        let params = json!({
            "uri": "file:///a.rs",
            "version": 3,
            "diagnostics": [
                {"range": {"start": {"line": 0, "character": 2}, "end": {"line": 0, "character": 3}},
                 "severity": 2, "code": 7, "message": "warn"},
                {"message": "no range"}
            ]
        });
        let published = Published::decode(&params, Encoding::Utf16).unwrap();
        assert_eq!(published.version, Some(3));
        let found = published.to_editor(&Rope::from("😀x\n"), "server");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].range, Position::new(0, 1)..Position::new(0, 2));
        assert_eq!(found[0].severity, DiagnosticSeverity::Warning);
        assert_eq!(found[0].code.as_deref(), Some("7"));
    }

    #[test]
    fn offsets_and_server_columns_convert_both_ways() {
        let text = Rope::from("a😀b\ncd");
        let b = "a😀".len();
        for (encoding, character) in [
            (Encoding::Utf8, 5),
            (Encoding::Utf16, 3),
            (Encoding::Utf32, 2),
        ] {
            let server = encoding.position(&text, b);
            assert_eq!(server, Position::new(0, character));
            assert_eq!(encoding.offset(&text, server), b);
            assert_eq!(encoding.to_editor(&text, server), Position::new(0, 2));
        }
        assert_eq!(
            Encoding::Utf16.position(&text, text.len()),
            Position::new(1, 2)
        );
        let reversed = Range::new(Position::new(1, 1), Position::new(0, 0));
        assert_eq!(Encoding::Utf16.range_to_editor(&text, reversed), None);
    }
}
