use harn::runtime::{LineKind, ThreadLine};
use mancer_protocol::{LineRole, SlashCommand, TranscriptLine};

use super::*;

#[test]
fn a_reopened_harn_user_line_hides_the_memory_block() {
    let stored = format!(
        "{}\n## Porque reference\n\nNick\n{}\n\nhi",
        mancer_protocol::MEMORY_OPEN,
        mancer_protocol::MEMORY_CLOSE,
    );
    let lines = map_harn_lines(&[ThreadLine {
        kind: LineKind::User,
        text: stored,
    }]);
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].role, LineRole::User);
    assert_eq!(lines[0].text, "hi");
}

#[test]
fn resume_opened_keeps_harn_lines_from_a_delegated_turn() {
    let lines = map_harn_lines(&[
        ThreadLine {
            kind: LineKind::User,
            text: "Hi What can I help you with?".to_string(),
        },
        ThreadLine {
            kind: LineKind::Thinking,
            text: "Reply to the greeting.".to_string(),
        },
        ThreadLine {
            kind: LineKind::Assistant,
            text: "Hi! What can I help you with?".to_string(),
        },
        ThreadLine {
            kind: LineKind::Tool,
            text: "sessions_list".to_string(),
        },
    ]);
    let models = ["openai:gpt-6-luna".to_string()];
    let levels = ["low".to_string()];
    let opened = resume_opened(
        ResumeParts {
            name: "harn",
            id: "18ed40ab850becdc4",
            folder: "/home/nick/Projects/root/projects",
            preview: "",
            updated_at: "2026-12-01T22:04:37Z",
            model: "openai:gpt-6-luna",
            thinking: "low",
            models: &models,
            levels: &levels,
            usage: Some(mancer_protocol::ContextUsage {
                used: 12_345,
                size: 128_000,
                prompt: None,
                cached: None,
            }),
        },
        lines,
        Vec::new(),
        Vec::new(),
        "",
        "",
    );
    assert_eq!(opened.title, "New thread");
    assert_eq!(
        opened.usage,
        Some(mancer_protocol::ContextUsage {
            used: 12_345,
            size: 128_000,
            prompt: None,
            cached: None,
        })
    );
    assert_eq!(opened.lines.len(), 4);
    assert_eq!(opened.lines[0].role, LineRole::User);
    assert_eq!(opened.lines[0].text, "Hi What can I help you with?");
    assert_eq!(opened.lines[1].role, LineRole::Thinking);
    assert_eq!(opened.lines[2].role, LineRole::Assistant);
    assert_eq!(opened.lines[2].text, "Hi! What can I help you with?");
    assert_eq!(opened.lines[3].role, LineRole::Tool);
}

#[test]
fn resume_opened_keeps_cached_acp_lines() {
    let opened = resume_opened(
        ResumeParts {
            name: "cursor",
            id: "thread-1",
            folder: "/tmp/project",
            preview: "A Friendly Hello",
            updated_at: "2026-12-01T22:04:37Z",
            model: "gpt-6-luna",
            thinking: "low",
            models: &[],
            levels: &[],
            usage: None,
        },
        vec![
            TranscriptLine {
                role: LineRole::User,
                text: "hi".to_string(),
            },
            TranscriptLine {
                role: LineRole::Assistant,
                text: "Hello.".to_string(),
            },
        ],
        vec![SlashCommand {
            name: "compact".to_string(),
            description: "Summarize this conversation".to_string(),
            hint: String::new(),
        }],
        Vec::new(),
        "",
        "",
    );
    assert_eq!(opened.title, "A Friendly Hello");
    assert_eq!(opened.target.thread_id(), "thread-1");
    assert_eq!(opened.lines.len(), 2);
    assert_eq!(opened.lines[1].text, "Hello.");
    assert_eq!(opened.folder.as_deref(), Some("/tmp/project"));
    assert_eq!(opened.commands.len(), 1);
    assert_eq!(opened.commands[0].name, "compact");
    assert!(opened.usage.is_some_and(|u| u.used == 0 && u.size > 0));
}
