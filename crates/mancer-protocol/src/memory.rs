//! The memory block the daemon inserts at the start of a prompt.

pub const MEMORY_OPEN: &str = "<!-- mancer-memory -->";
pub const MEMORY_CLOSE: &str = "<!-- /mancer-memory -->";
pub const SYSTEM_OPEN: &str = "<!-- mancer-system -->";
pub const SYSTEM_CLOSE: &str = "<!-- /mancer-system -->";

/// Put standing instructions in front of the typed text.
pub fn wrap_system(system: &str, typed: &str) -> String {
    format!("{SYSTEM_OPEN}\n{system}\n{SYSTEM_CLOSE}\n\n{typed}")
}

/// Remove a leading system block and the blank line after it.
pub fn strip_system(text: &str) -> String {
    if !text.starts_with(SYSTEM_OPEN) {
        return text.to_string();
    }
    let Some(close_at) = text.find(SYSTEM_CLOSE) else {
        return text.to_string();
    };
    let mut rest = &text[close_at + SYSTEM_CLOSE.len()..];
    rest = strip_one_break(rest);
    rest = strip_one_break(rest);
    rest.to_string()
}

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

/// The typed text, without a leading system block or memory block.
///
/// Leading space before a block is dropped. Text with no block stays as it is.
pub fn visible_user_text(text: &str) -> String {
    let start = text.trim_start();
    let stripped = strip_memory(&strip_system(start));
    if stripped.len() == start.len() {
        text.to_string()
    } else {
        stripped
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn memory_prompt(typed: &str) -> String {
        format!("{MEMORY_OPEN}\n## Porque reference\n\nNick\n{MEMORY_CLOSE}\n\n{typed}")
    }

    #[test]
    fn visible_user_text_drops_a_leading_memory_block() {
        assert_eq!(visible_user_text(&memory_prompt("hi")), "hi");
    }

    #[test]
    fn visible_user_text_keeps_a_marker_inside_the_question() {
        let text = format!("see {MEMORY_OPEN} later");
        assert_eq!(visible_user_text(&text), text);
    }

    #[test]
    fn visible_user_text_drops_system_then_memory() {
        let stored = wrap_system("rules", &memory_prompt("hi"));
        assert_eq!(visible_user_text(&stored), "hi");
    }

    #[test]
    fn visible_user_text_keeps_leading_space_on_a_plain_question() {
        assert_eq!(visible_user_text("  hi"), "  hi");
    }
}
