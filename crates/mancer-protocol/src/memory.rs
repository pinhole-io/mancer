//! The memory block the daemon inserts at the start of a prompt.

pub const MEMORY_OPEN: &str = "<!-- mancer-memory -->";
pub const MEMORY_CLOSE: &str = "<!-- /mancer-memory -->";

/// Remove a leading memory block and the blank line after it.
///
/// The typed text stays, including later newlines. A missing closer leaves the
/// original string in place.
pub fn strip_memory(text: &str) -> String {
    if !text.starts_with(MEMORY_OPEN) {
        return text.to_string();
    }
    let Some(close_at) = text.find(MEMORY_CLOSE) else {
        return text.to_string();
    };
    let mut rest = &text[close_at + MEMORY_CLOSE.len()..];
    rest = strip_one_break(rest);
    rest = strip_one_break(rest);
    rest.to_string()
}

/// A sidebar title that is still the memory marker.
pub fn is_memory_marker(preview: &str) -> bool {
    preview.trim_start().starts_with("<!-- mancer-memory")
}

fn strip_one_break(text: &str) -> &str {
    text.strip_prefix("\r\n")
        .or_else(|| text.strip_prefix('\n'))
        .unwrap_or(text)
}
