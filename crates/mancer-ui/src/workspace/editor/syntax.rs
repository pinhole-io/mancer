//! Parse errors from the tree-sitter grammar of a file.

use std::ops::Range;
use std::time::Duration;

use gpui_kit::component::highlighter::{Diagnostic, DiagnosticSeverity, SyntaxHighlighter};
use gpui_kit::component::input::Position;
use gpui_kit::component::{Rope, RopeExt as _};

const MAX_SYNTAX_ERRORS: usize = 100;
const PARSE_BUDGET: Duration = Duration::from_millis(500);

/// Parse `text` and return its syntax errors in document order.
pub(super) fn syntax_errors(language: &str, text: &Rope) -> Vec<Diagnostic> {
    if text.len() == 0 {
        return Vec::new();
    }
    let mut highlighter = SyntaxHighlighter::new(language);
    if !highlighter.update(None, text, Some(PARSE_BUDGET)) {
        return Vec::new();
    }
    let Some(tree) = highlighter.tree() else {
        return Vec::new();
    };
    let mut found = Vec::new();
    let mut stack = vec![tree.root_node()];
    while let Some(node) = stack.pop() {
        if found.len() >= MAX_SYNTAX_ERRORS {
            break;
        }
        if node.is_missing() {
            let message = format!("Missing `{}`", node.kind());
            found.push(syntax_error(text, node.byte_range(), message));
        } else if node.is_error() {
            found.push(syntax_error(
                text,
                node.byte_range(),
                "Syntax error".to_string(),
            ));
        } else if node.has_error() {
            let mut cursor = node.walk();
            let start = stack.len();
            stack.extend(node.children(&mut cursor));
            if let Some(children) = stack.get_mut(start..) {
                children.reverse();
            }
        }
    }
    found
}

fn syntax_error(text: &Rope, range: Range<usize>, message: String) -> Diagnostic {
    Diagnostic::new(visible_range(text, range), message)
        .with_severity(DiagnosticSeverity::Error)
        .with_source("syntax")
}

/// Convert a byte range to editor positions. An empty range covers one character.
pub(super) fn visible_range(text: &Rope, range: Range<usize>) -> Range<Position> {
    let start = text.offset_to_position(range.start);
    let end = text.offset_to_position(range.end.max(range.start));
    if start != end {
        return start..end;
    }
    let line_chars = text.slice_line(start.line as usize).len_chars() as u32;
    if start.character < line_chars {
        start..Position::new(start.line, start.character + 1)
    } else if start.character > 0 {
        Position::new(start.line, start.character - 1)..start
    } else {
        start..end
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn errors(language: &str, source: &str) -> Vec<Diagnostic> {
        syntax_errors(language, &Rope::from(source))
    }

    #[test]
    fn valid_code_has_no_syntax_errors() {
        let cases = [
            ("rust", "fn main() {\n    println!(\"hi\");\n}\n"),
            ("python", "def f(x: int) -> int:\n    return x + 1\n"),
            ("go", "package main\n\nfunc main() {}\n"),
            ("json", "{\"a\": [1, 2]}\n"),
            ("toml", "[package]\nname = \"a\"\n"),
            ("yaml", "a:\n  - b\n"),
            ("javascript", "const a = <div />;\n"),
            ("typescript", "const a: number = 1;\n"),
            ("tsx", "const a = <div />;\n"),
            ("lua", "local a = 1\n"),
            ("java", "class A { void f() {} }\n"),
            ("csharp", "class A { void F() {} }\n"),
            ("elixir", "defmodule A do\n  def f, do: 1\nend\n"),
            ("graphql", "type A { id: ID! }\n"),
            (
                "proto",
                "syntax = \"proto3\";\nmessage A { int32 b = 1; }\n",
            ),
            ("zig", "const a = 1;\n"),
        ];
        for (language, source) in cases {
            assert!(errors(language, source).is_empty(), "{language}");
        }
    }

    #[test]
    fn broken_code_reports_a_syntax_error() {
        let found = errors("rust", "fn main( {\n");
        assert!(!found.is_empty());
        assert_eq!(found[0].severity, DiagnosticSeverity::Error);
    }

    #[test]
    fn syntax_errors_are_capped() {
        let source = "fn (\n".repeat(500);
        assert!(errors("rust", &source).len() <= MAX_SYNTAX_ERRORS);
    }

    #[test]
    fn empty_range_covers_one_character() {
        let text = Rope::from("abc\n");
        assert_eq!(
            visible_range(&text, 1..1),
            Position::new(0, 1)..Position::new(0, 2)
        );
        assert_eq!(
            visible_range(&text, 3..3),
            Position::new(0, 2)..Position::new(0, 3)
        );
    }
}
