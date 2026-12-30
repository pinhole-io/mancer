use super::*;

#[test]
fn a_tool_row_summary_stays_on_one_line() -> Result<(), String> {
    let raw = "{\n  \"path\": \"test.txt\",\n  \"content\": \"hi\"\n}";
    let line = clip_preview(raw);
    if line.contains('\n') {
        return Err(format!("the summary kept a newline: {line}"));
    }
    if !line.contains("test.txt") {
        return Err(format!("the summary dropped the path: {line}"));
    }
    Ok(())
}

#[test]
fn a_tool_row_hides_json_and_a_single_step_has_no_menu() -> Result<(), String> {
    let line = visible_tool_line(
        r#"Create test.txt: Write test.txt {"path":"test.txt","content":"hello"}"#,
    );
    if line.contains('{') || line.contains("hello") {
        return Err(format!("the row still shows code: {line}"));
    }
    if line != "Create test.txt: Write test.txt" {
        return Err(format!("the action was {line}"));
    }
    let cut = visible_tool_line(r#"Create test.txt: List . { "ok": true, "path": ".""#);
    if cut != "Create test.txt: List ." {
        return Err(format!("a cut-off object stayed visible: {cut}"));
    }
    let starting = agent_rows(
        &[r#"Spawn: Create test.txt {"action":"spawn"}"#.to_string()],
        "harn",
    );
    let spawned = starting
        .iter()
        .find(|row| row.name == "Create test.txt")
        .ok_or("missing agent")?;
    if !spawned.tools.is_empty() || spawned.summary != "Starting" {
        return Err(format!(
            "a starting agent offered a menu: {} / {}",
            spawned.summary,
            spawned.tools.len()
        ));
    }
    let rows = agent_rows(
        &[
            r#"Spawn: Create test.txt {"action":"spawn"}"#.to_string(),
            r#"Wait for agents {"action":"wait","id":"abc"}"#.to_string(),
            line.clone(),
        ],
        "harn",
    );
    let writer = rows
        .iter()
        .find(|row| row.name == "Create test.txt")
        .ok_or("missing writer")?;
    if writer.tools.len() != 1 {
        return Err(format!(
            "a single step became a menu: {}",
            writer.tools.len()
        ));
    }
    if rows.iter().any(|row| {
        row.name.contains('{')
            || row.summary.contains('{')
            || row.tools.iter().any(|tool| tool.contains('{'))
    }) {
        return Err(format!("a row kept JSON: {rows:?}"));
    }
    Ok(())
}

#[gpui::test]
fn waiting_row_stays_while_the_turn_runs(cx: &mut gpui::TestAppContext) {
    use gpui::{Context, Entity, Render, Window, div, prelude::*};
    use mancer_protocol::TurnSource;

    use super::super::{Entry, ToolCard, TranscriptRow};
    use crate::session::Link;

    struct WaitProbe {
        desk: Entity<crate::desk::Desk>,
    }

    impl Render for WaitProbe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::theme::apply_mancer_theme(cx);
    });

    let target = TurnSource::Agent {
        agent: "harn".to_string(),
        thread_id: "t-wait".to_string(),
    };
    let (view, cx) = cx.add_window_view({
        let target = target.clone();
        move |window, cx| {
            let desk = cx.new(|cx| {
                let mut desk = crate::desk::Desk::build_for_window(Link::pair().0, window, cx);
                desk.thread.target = Some(target.clone());
                desk.thread.chosen = true;
                desk.lines = vec![
                    Entry::User("implement".to_string()),
                    Entry::Tool(ToolCard {
                        id: "agent-1-call-1".to_string(),
                        title: "Combo impl: Read README.md".to_string(),
                        input: String::new(),
                        output: "ok".to_string(),
                        changes: Vec::new(),
                    }),
                ];
                desk.runs.insert(
                    target,
                    crate::desk::ActiveRun {
                        title: "harn".to_string(),
                        lines: Vec::new(),
                        tools: super::super::ToolFace::new(),
                        held: String::new(),
                        tool_open: None,
                        open_tool: None,
                        agent_open: None,
                        parked: false,
                        seeded_from_history: true,
                        received_chunk: true,
                    },
                );
                desk
            });
            WaitProbe { desk }
        }
    });

    let wait_after_finished_tool = cx.update(|_, cx| {
        view.update(cx, |probe, cx| {
            probe.desk.update(cx, |desk, cx| {
                matches!(
                    desk.sync_transcript_states(cx).last(),
                    Some(TranscriptRow::Waiting)
                )
            })
        })
    });
    assert!(
        wait_after_finished_tool,
        "a running turn hid Thinking after a finished tool"
    );

    cx.update(|_, cx| {
        view.update(cx, |probe, cx| {
            probe.desk.update(cx, |desk, cx| {
                desk.lines.push(Entry::Tool(ToolCard {
                    id: "agent-1-call-2".to_string(),
                    title: "Combo impl: Read features.py".to_string(),
                    input: String::new(),
                    output: String::new(),
                    changes: Vec::new(),
                }));
                cx.notify();
            });
        });
    });
    let wait_during_running_tool = cx.update(|_, cx| {
        view.update(cx, |probe, cx| {
            probe.desk.update(cx, |desk, cx| {
                matches!(
                    desk.sync_transcript_states(cx).last(),
                    Some(TranscriptRow::Waiting)
                )
            })
        })
    });
    assert!(
        wait_during_running_tool,
        "a running tool hid the Thinking row and the transcript jumped"
    );

    cx.update(|_, cx| {
        view.update(cx, |probe, cx| {
            probe.desk.update(cx, |desk, cx| {
                if let Some(Entry::Tool(card)) = desk.lines.last_mut() {
                    card.output = "ok".to_string();
                }
                cx.notify();
            });
        });
    });
    let wait_after_second_tool = cx.update(|_, cx| {
        view.update(cx, |probe, cx| {
            probe.desk.update(cx, |desk, cx| {
                matches!(
                    desk.sync_transcript_states(cx).last(),
                    Some(TranscriptRow::Waiting)
                )
            })
        })
    });
    assert!(
        wait_after_second_tool,
        "Thinking left after the tool finished"
    );

    cx.update(|_, cx| {
        view.update(cx, |probe, cx| {
            probe.desk.update(cx, |desk, cx| {
                desk.runs.clear();
                cx.notify();
            });
        });
    });
    let wait_after_turn = cx.update(|_, cx| {
        view.update(cx, |probe, cx| {
            probe.desk.update(cx, |desk, cx| {
                matches!(
                    desk.sync_transcript_states(cx).last(),
                    Some(TranscriptRow::Waiting)
                )
            })
        })
    });
    assert!(!wait_after_turn, "Thinking stayed after the turn ended");
}

#[gpui::test]
fn shrinking_waiting_row_splices_without_resetting_scroll_position(cx: &mut gpui::TestAppContext) {
    use std::rc::Rc;

    use gpui::{Context, Entity, Render, Window, div, prelude::*, px};
    use gpui_kit::component::message_scroller::MessageScroller;
    use mancer_protocol::TurnSource;

    use super::super::{Entry, ToolCard, render_transcript_row};
    use crate::session::Link;

    struct TranscriptProbe {
        desk: Entity<crate::desk::Desk>,
    }

    impl Render for TranscriptProbe {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let rows = Rc::new(
                self.desk
                    .update(cx, |desk, cx| desk.sync_transcript_states(cx)),
            );
            let scroller = self.desk.read(cx).scroller.clone();
            let desk_handle = self.desk.clone();
            div().w(px(720.)).h(px(260.)).child(MessageScroller::new(
                "transcript-probe",
                scroller,
                move |index, _, cx| {
                    let Some(row) = rows.get(index) else {
                        return div().into_any_element();
                    };
                    render_transcript_row(row, index, &desk_handle, cx)
                },
            ))
        }
    }

    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::theme::apply_mancer_theme(cx);
    });

    let target = TurnSource::Chief {
        thread_id: "main".to_string(),
    };
    let (view, cx) = cx.add_window_view({
        let target = target.clone();
        move |window, cx| {
            let desk = cx.new(|cx| {
                let mut desk = crate::desk::Desk::build_for_window(Link::pair().0, window, cx);
                desk.thread.target = Some(target.clone());
                desk.thread.chosen = true;
                for i in 0..8 {
                    desk.lines.push(Entry::User(format!("User turn {i}")));
                    desk.lines
                        .push(Entry::Reply(format!("Assistant reply {i}\nline 2\nline 3")));
                }
                desk.lines.push(Entry::Tool(ToolCard {
                    id: "agent-1-call-1".to_string(),
                    title: "Gates evidence: Reading host.rs".to_string(),
                    input: String::new(),
                    output: "ok".to_string(),
                    changes: Vec::new(),
                }));
                desk.runs.insert(
                    target,
                    crate::desk::ActiveRun {
                        title: "Chief".to_string(),
                        lines: Vec::new(),
                        tools: super::super::ToolFace::new(),
                        held: String::new(),
                        tool_open: None,
                        open_tool: None,
                        agent_open: None,
                        parked: false,
                        seeded_from_history: true,
                        received_chunk: true,
                    },
                );
                desk
            });
            TranscriptProbe { desk }
        }
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        _ = window.draw(cx);
    });

    let scroller = cx.read(|cx| view.read(cx).desk.read(cx).scroller.clone());
    let len_with_wait = cx.read(|cx| scroller.read(cx).item_count());

    // Scroll up to read earlier messages; tail following must stop.
    cx.update(|window, cx| {
        scroller.update(cx, |s, cx| {
            assert!(s.scroll_to_item(2, cx));
        });
        _ = window.draw(cx);
    });
    cx.run_until_parked();

    let (following_before, top_before) = cx.read(|cx| {
        let s = scroller.read(cx);
        (s.is_following_tail(), s.logical_scroll_top())
    });
    assert!(
        !following_before,
        "scrolled-up reader stopped tail following"
    );
    assert_eq!(top_before.item_ix, 2);

    // A later running tool stays in the same agent card. The wait row stays.
    cx.update(|window, cx| {
        view.update(cx, |probe, cx| {
            probe.desk.update(cx, |desk, cx| {
                desk.lines.push(Entry::Tool(ToolCard {
                    id: "agent-1-call-2".to_string(),
                    title: "Gates evidence: Reading tests.rs".to_string(),
                    input: String::new(),
                    output: String::new(),
                    changes: Vec::new(),
                }));
                cx.notify();
            });
            cx.notify();
        });
        _ = window.draw(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        _ = window.draw(cx);
    });

    let (len_after_tool, following_after, top_after) = cx.read(|cx| {
        let s = scroller.read(cx);
        (
            s.item_count(),
            s.is_following_tail(),
            s.logical_scroll_top(),
        )
    });
    assert_eq!(len_after_tool, len_with_wait);
    assert!(
        !following_after,
        "a running tool reset scroll back to tail following"
    );
    assert_eq!(
        top_after.item_ix, top_before.item_ix,
        "a running tool jumped scroll item from {} to {}",
        top_before.item_ix, top_after.item_ix
    );
}

#[gpui::test]
fn unfinished_sub_agent_is_interrupted_after_the_turn_ends(cx: &mut gpui::TestAppContext) {
    use gpui::{Context, Entity, Render, Window, div, prelude::*};

    use super::super::TranscriptRow;
    use crate::session::Link;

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
    let (view, cx) = cx.add_window_view(|window, cx| {
        let desk = cx.new(|cx| {
            let mut desk = crate::desk::Desk::build_for_window(Link::pair().0, window, cx);
            let mut done = named_card("agent-b2", "catalog-domain");
            if let Entry::Tool(card) = &mut done {
                card.output = "Done".to_string();
            }
            desk.lines = vec![
                Entry::User("build".to_string()),
                named_card("agent-a1", "accounts-domain"),
                done,
                Entry::Note("connection failed: error decoding response body".into()),
            ];
            desk
        });
        Probe { desk }
    });
    let statuses = cx.update(|_, cx| {
        view.update(cx, |probe, cx| {
            probe.desk.update(cx, |desk, cx| {
                desk.sync_transcript_states(cx)
                    .into_iter()
                    .filter_map(|row| match row {
                        TranscriptRow::SubAgent { status, .. } => Some(status),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            })
        })
    });
    assert_eq!(statuses, ["Interrupted", "Done"]);
}
