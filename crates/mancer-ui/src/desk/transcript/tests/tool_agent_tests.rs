use super::*;

#[test]
fn thinking_joins_and_a_tool_stays_separate() -> Result<(), String> {
    let mut lines = Vec::new();
    append_thinking(&mut lines, true, "Look ");
    append_thinking(&mut lines, true, "at the file.");
    lines.push(plain_tool("shell call echo hello"));
    append_thinking(&mut lines, true, "Next.");
    if lines.len() != 3 {
        return Err(format!("line count was {}", lines.len()));
    }
    let Entry::Thinking(text) = &lines[0] else {
        return Err("the first line was not reasoning".to_string());
    };
    if text != "Look at the file." {
        return Err(text.clone());
    }
    let Entry::Tool(card) = &lines[1] else {
        return Err("the tool line was missing".to_string());
    };
    if card.title != "shell call echo hello" {
        return Err(card.title.clone());
    }
    Ok(())
}

#[test]
fn sub_agent_cards_group_by_agent_and_parent_cards_stay_open() -> Result<(), String> {
    let lines = vec![
        Entry::User("go".to_string()),
        named_card("parent-0", "Started Project inventory, Types"),
        named_card("agent-aaa", "Project inventory"),
        named_card("parent-1", "Wait for agents"),
        named_card("agent-aaa-1", "Project inventory: List ."),
        named_card("agent-bbb-1", "Types: Read types.ts"),
        named_card("agent-aaa-2", "Project inventory: Read README.md"),
        named_card("agent-ccc", "review-tests"),
        named_card("call-9", "Run echo a: b"),
        Entry::Reply("done".to_string()),
        named_card("agent-aaa-3", "Project inventory: Read App.tsx"),
        Entry::User("next".to_string()),
        named_card("agent-aaa-4", "Project inventory: Read main.rs"),
    ];
    let blocks = transcript_blocks(&lines);
    let labels: Vec<String> = blocks.iter().map(block_label).collect();
    let expected = [
        "line 0",
        "agent aaa @2 [4, 6, 10]",
        "agent bbb @5 [5]",
        "agent ccc @7 []",
        "card 8",
        "line 9",
        "line 11",
        "agent aaa @12 [12]",
    ];
    if labels != expected {
        return Err(format!("blocks were {labels:?}"));
    }
    let Block::SubAgent { name, summary, .. } = &blocks[1] else {
        return Err("the inventory group was missing".to_string());
    };
    if name != "Project inventory" || *summary != Some(2) {
        return Err(format!("{name} / {summary:?}"));
    }
    Ok(())
}

#[test]
fn step_lists_scroll_after_six_items() {
    assert_eq!(step_list_scroll_limit(0), None);
    assert_eq!(step_list_scroll_limit(5), None);
    assert_eq!(step_list_scroll_limit(6), None);
    assert_eq!(step_list_scroll_limit(7), Some(gpui::px(164.)));
    assert_eq!(step_list_scroll_limit(20), Some(gpui::px(164.)));
}

#[test]
fn a_parent_title_with_a_colon_stays_a_card() -> Result<(), String> {
    let blocks = transcript_blocks(&[named_card("call-9", "Run echo a: b")]);
    let Block::Card(index) = blocks.first().ok_or("missing block")? else {
        return Err(format!(
            "block was {}",
            blocks.first().map(block_label).unwrap_or_default()
        ));
    };
    if *index != 0 || blocks.len() != 1 {
        return Err(format!("blocks were {}", blocks.len()));
    }
    Ok(())
}

#[test]
fn sub_agent_card_strips_the_owner_prefix() -> Result<(), String> {
    let card = ToolCard {
        id: "agent-abc-call-3".to_string(),
        title: "Project inventory: Read README.md".to_string(),
        input: String::new(),
        output: String::new(),
        changes: Vec::new(),
    };
    let (agent_id, name, action) = sub_agent_card(&card).ok_or("missing agent")?;
    if agent_id != "abc" || name != "Project inventory" || action != "Read README.md" {
        return Err(format!("{agent_id} / {name} / {action}"));
    }
    let bare = ToolCard {
        id: "agent-abc-call-3".to_string(),
        title: "Read README.md".to_string(),
        input: String::new(),
        output: String::new(),
        changes: Vec::new(),
    };
    let (_, name, action) = sub_agent_card(&bare).ok_or("missing fallback")?;
    if name != "Agent" || action != "Read README.md" {
        return Err(format!("{name} / {action}"));
    }
    if sub_agent_card(&ToolCard {
        id: "call-9".to_string(),
        title: "Run echo a: b".to_string(),
        input: String::new(),
        output: String::new(),
        changes: Vec::new(),
    })
    .is_some()
    {
        return Err("a parent call was treated as a child".to_string());
    }
    Ok(())
}

#[test]
fn a_tool_run_waits_then_shows_the_latest() -> Result<(), String> {
    let lines = vec![
        Entry::User("go".to_string()),
        plain_tool("shell call one"),
        plain_tool("grep call two"),
        Entry::Reply("done".to_string()),
        plain_tool("read call three"),
    ];
    let blocks = transcript_blocks(&lines);
    if blocks.len() != 4 {
        return Err(format!("block count was {}", blocks.len()));
    }
    let Block::Tools { start, items } = &blocks[1] else {
        return Err("the first tools were not grouped".to_string());
    };
    if *start != 1 || items.len() != 2 || items[1] != "grep call two" {
        return Err("the first group was wrong".to_string());
    }
    let Block::Tools { start, items } = &blocks[3] else {
        return Err("the later tool was grouped with the first run".to_string());
    };
    if *start != 4 || items.len() != 1 {
        return Err("the later group was wrong".to_string());
    }
    let mut face = ToolFace::new();
    face.note(1, 1);
    face.note(1, 2);
    if face.label_at(1, 2) != 0 {
        return Err("the label jumped before the delay".to_string());
    }
    if face.tick() {
        return Err("the first tick settled".to_string());
    }
    if !face.tick() || face.label_at(1, 2) != 1 {
        return Err("the label did not move to the latest tool".to_string());
    }
    Ok(())
}

#[test]
fn a_tool_body_keeps_each_source_line() -> Result<(), String> {
    let lines = tool_text_lines("{\n  \"scope\": []\n}\n");
    if lines != ["{", "  \"scope\": []", "}", " "] {
        return Err(format!("lines were {lines:?}"));
    }
    if tool_text_lines("") != ["(empty)"] {
        return Err("an empty body was not marked".to_string());
    }
    Ok(())
}

#[test]
fn each_agent_keeps_its_own_summary() -> Result<(), String> {
    let items = vec![
        "Spawn: create worktree file, check the file".to_string(),
        "List agents".to_string(),
        "create worktree file: Write WORKTREE_TEST.txt".to_string(),
        "Wait for agents".to_string(),
        "check the file: Read WORKTREE_TEST.txt".to_string(),
        "List agents".to_string(),
    ];
    let rows = agent_rows(&items, "Harn");
    if rows.len() != 3 {
        return Err(format!("agent count was {}", rows.len()));
    }
    if rows[0].name != "Harn" || rows[0].summary != "List agents" {
        return Err(format!("harn was {} / {}", rows[0].name, rows[0].summary));
    }
    if rows[1].name != "create worktree file" || rows[1].summary != "Write WORKTREE_TEST.txt" {
        return Err(format!(
            "implementer was {} / {}",
            rows[1].name, rows[1].summary
        ));
    }
    if rows[2].name != "check the file" || rows[2].summary != "Read WORKTREE_TEST.txt" {
        return Err(format!("tester was {} / {}", rows[2].name, rows[2].summary));
    }
    Ok(())
}

#[test]
fn a_tool_ask_shows_its_name() -> Result<(), String> {
    let request = PermissionRequest {
        id: RequestId::new("ask").map_err(|error| error.to_string())?,
        source: mancer_protocol::RequestSource::Chief {
            thread_id: "main".to_string(),
        },
        kind: ToolKind::Execute,
        title: "dispatch: This tool is not in the default read-only set.".to_string(),
        command: None,
        path: None,
        project: None,
        resource: None,
        input: String::new(),
        expires_unix: None,
        requires_human: false,
    };
    let label = describe(&request);
    if label != request.title {
        return Err(label);
    }
    Ok(())
}

#[gpui::test]
fn a_reopened_thread_keeps_the_turn_failure_note(cx: &mut gpui::TestAppContext) {
    use gpui::{Context, Entity, Render, Window, div, prelude::*};
    use mancer_protocol::{LineRole, OpenedThread, ServerNotice, TranscriptLine, TurnSource};

    use crate::session::{Link, Note};

    struct Probe {
        desk: Entity<crate::desk::Desk>,
    }

    impl Render for Probe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::theme::apply_mancer_theme(cx);
    });
    let (view, cx) = cx.add_window_view(|window, cx| Probe {
        desk: cx.new(|cx| crate::desk::Desk::build_for_window(Link::pair().0, window, cx)),
    });
    let error = "connection failed: error decoding response body";
    let notes = cx.update(|_, cx| {
        view.update(cx, |probe, cx| {
            probe.desk.update(cx, |desk, cx| {
                let source = TurnSource::Agent {
                    agent: "harn".to_string(),
                    thread_id: "t-1".to_string(),
                };
                desk.apply(
                    vec![
                        Note::Notice(ServerNotice::TurnStarted {
                            source: source.clone(),
                            text: "build".to_string(),
                        }),
                        Note::Notice(ServerNotice::Error {
                            source: Some(source.clone()),
                            message: error.to_string(),
                        }),
                        Note::Notice(ServerNotice::TurnEnded {
                            source: source.clone(),
                        }),
                        Note::PromptFailed {
                            target: source.clone(),
                            message: "the turn failed".to_string(),
                        },
                    ],
                    cx,
                );
                desk.show_thread(OpenedThread {
                    target: source,
                    folder: None,
                    title: "build".to_string(),
                    updated_at: String::new(),
                    model: String::new(),
                    thinking: String::new(),
                    levels: Vec::new(),
                    models: Vec::new(),
                    lines: vec![TranscriptLine {
                        role: LineRole::User,
                        text: "build".to_string(),
                    }],
                    commands: Vec::new(),
                    plan: Vec::new(),
                    plan_title: String::new(),
                    plan_body: String::new(),
                    usage: None,
                    records: Vec::new(),
                    log_seq: 0,
                });
                desk.lines
                    .iter()
                    .filter_map(|entry| match entry {
                        Entry::Note(text) => Some(text.to_string()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            })
        })
    });
    assert_eq!(notes, [error]);
}
