use super::*;

#[test]
fn only_the_final_reply_of_a_finished_turn_shows_actions() {
    let lines = vec![
        Entry::User("first".to_string()),
        Entry::Reply("Narration before tool.".to_string()),
        named_card("call-1", "Run cargo test"),
        Entry::Reply("First turn final answer.".to_string()),
        Entry::User("second".to_string()),
        Entry::Reply("Wave 1 failed.".to_string()),
        named_card("agent-1", "Init workspace skeleton"),
        Entry::Reply("Skeleton child is running.".to_string()),
    ];

    // While turn 2 is still running, only turn 1's final reply shows actions.
    assert!(!reply_shows_actions(&lines, 1, true));
    assert!(reply_shows_actions(&lines, 3, true));
    assert!(!reply_shows_actions(&lines, 5, true));
    assert!(!reply_shows_actions(&lines, 7, true));

    // Once turn 2 finishes, turn 2's final reply shows actions too — never its earlier ones.
    assert!(!reply_shows_actions(&lines, 1, false));
    assert!(reply_shows_actions(&lines, 3, false));
    assert!(!reply_shows_actions(&lines, 5, false));
    assert!(reply_shows_actions(&lines, 7, false));
}

#[test]
fn human_labels_and_statuses_are_readable() -> Result<(), String> {
    assert_eq!(humanize_agent_name("review-core"), "Review core");
    assert_eq!(humanize_agent_name("review_tests"), "Review tests");
    assert_eq!(
        humanize_agent_name("Project inventory"),
        "Project inventory"
    );
    assert_eq!(humanize_agent_name("Explorer"), "Explorer");
    assert_eq!(humanize_agent_name("state.rs"), "state.rs");

    assert_eq!(active_action_label("Read state.rs"), "Reading state.rs");
    assert_eq!(
        active_action_label("Run cargo clippy"),
        "Running cargo clippy"
    );
    assert_eq!(active_action_label("Search foo"), "Searching foo");
    assert_eq!(active_action_label("Custom tool"), "Custom tool");

    let card = ToolCard {
        id: "agent-abc-1".to_string(),
        title: "Run cargo clippy".to_string(),
        input: String::new(),
        output: String::new(),
        changes: Vec::new(),
    };
    assert_eq!(sub_agent_status_label(true, false, "", &[]), "Starting...");
    assert_eq!(
        sub_agent_status_label(true, false, "", std::slice::from_ref(&card)),
        "Running cargo clippy"
    );
    assert_eq!(
        sub_agent_status_label(false, true, "all good", std::slice::from_ref(&card)),
        "Done"
    );
    assert_eq!(
        sub_agent_status_label(
            false,
            true,
            "shell cargo clippy\nFailed: build failed",
            std::slice::from_ref(&card),
        ),
        "Failed: build failed"
    );

    let summary_card = ToolCard {
        id: "agent-abc".to_string(),
        title: "review-core".to_string(),
        input: String::new(),
        output: String::new(),
        changes: Vec::new(),
    };
    assert_eq!(
        sub_agent_summary_card(&summary_card),
        Some(("abc", "review-core"))
    );
    assert_eq!(sub_agent_summary_card(&card), None);
    Ok(())
}

#[gpui_kit::test]
fn composer_submit_mention_insert_and_safe_text_view_links(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::base::Root;
    use gpui_kit::{AppContext as _, Entity, px, size};
    use mancer_protocol::TurnSource;

    use crate::desk::dock::{DeskGlobal, MancerWorkspace, register_all_panels};
    use crate::mention::Mention;
    use crate::session::{Command, Link};

    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::theme::apply_mancer_theme(cx);
        register_all_panels(cx);
    });

    let (link, rx) = Link::pair();
    let desk_holder: std::rc::Rc<std::cell::RefCell<Option<Entity<crate::desk::Desk>>>> =
        std::rc::Rc::new(std::cell::RefCell::new(None));
    let desk_slot = desk_holder.clone();
    let link_cell = std::rc::Rc::new(std::cell::RefCell::new(Some(link)));
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let link = match link_cell.borrow_mut().take() {
            Some(link) => link,
            None => Link::pair().0,
        };
        let desk = cx.new(|cx| crate::desk::Desk::build_for_window(link, window, cx));
        cx.set_global(DeskGlobal(desk.clone()));
        let workspace =
            cx.new(|cx| MancerWorkspace::new_with_layout(desk.clone(), false, window, cx));
        *desk_slot.borrow_mut() = Some(desk);
        Root::new(workspace, window, cx)
    });
    cx.simulate_resize(size(px(1200.), px(800.)));
    cx.run_until_parked();

    let Some(desk) = desk_holder.borrow_mut().take() else {
        panic!("desk was not initialized");
    };

    // Test @ mention insertion into TextareaState.
    cx.update(|window, cx| {
        desk.update(cx, |desk, cx| {
            desk.composer.update(cx, |composer, cx| {
                composer.set_value("Read @ma", window, cx);
            });
            desk.mention = Some(Mention {
                start: 5,
                end: 8,
                query: "ma".to_string(),
            });
            desk.pick_path("src/main.rs".to_string(), window, cx);
            let value = desk.composer.read(cx).value().to_string();
            assert!(
                value.contains("src/main.rs"),
                "composer value did not insert mention: {value}"
            );
        });
    });

    // Test submitting composer text dispatches Command::Prompt.
    cx.update(|window, cx| {
        desk.update(cx, |desk, cx| {
            desk.thread.target = Some(TurnSource::Chief {
                thread_id: "thread-1".to_string(),
            });
            desk.composer.update(cx, |composer, cx| {
                composer.set_value("Check src/main.rs", window, cx);
            });
            desk.send_draft(window, cx);
        });
    });
    let mut saw_prompt = false;
    while let Ok(cmd) = rx.try_recv() {
        if let Command::Prompt { text, .. } = cmd {
            assert_eq!(text, "Check src/main.rs");
            saw_prompt = true;
        }
    }
    assert!(saw_prompt, "send_draft() did not emit Command::Prompt");

    // Test TextView sync + link filtering on assistant reply.
    let ok_link = gpui_kit::base::text::Link::new("https://example.com/docs");
    assert!(safe_text_view_link(&ok_link).is_some());
    let file_link = gpui_kit::base::text::Link::new("file:///etc/passwd");
    assert!(safe_text_view_link(&file_link).is_none());
    let js_link = gpui_kit::base::text::Link::new("javascript:alert(1)");
    assert!(safe_text_view_link(&js_link).is_none());

    cx.update(|window, cx| {
        desk.update(cx, |desk, cx| {
            desk.lines.push(Entry::Reply(
                "See [good](https://example.com) and [bad](file:///etc/passwd)".to_string(),
            ));
            desk.sync_transcript_states(cx);
            assert!(!desk.reply_views.is_empty());
        });
        window.draw(cx).clear(cx);
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn retry_from_drops_tail_and_emits_resume_user_only_on_chief_or_bot(
    cx: &mut gpui_kit::TestAppContext,
) {
    use gpui_kit::base::Root;
    use gpui_kit::{AppContext as _, Entity};
    use mancer_protocol::TurnSource;

    use super::super::{Entry, TranscriptRow};
    use crate::desk::dock::{DeskGlobal, MancerWorkspace, register_all_panels};
    use crate::session::{Command, Link};

    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::theme::apply_mancer_theme(cx);
        register_all_panels(cx);
    });

    let (link, rx) = Link::pair();
    let desk_holder: std::rc::Rc<std::cell::RefCell<Option<Entity<crate::desk::Desk>>>> =
        std::rc::Rc::new(std::cell::RefCell::new(None));
    let desk_slot = desk_holder.clone();
    let link_cell = std::rc::Rc::new(std::cell::RefCell::new(Some(link)));
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let link = link_cell
            .borrow_mut()
            .take()
            .unwrap_or_else(|| Link::pair().0);
        let desk = cx.new(|cx| crate::desk::Desk::build_for_window(link, window, cx));
        cx.set_global(DeskGlobal(desk.clone()));
        let workspace =
            cx.new(|cx| MancerWorkspace::new_with_layout(desk.clone(), false, window, cx));
        *desk_slot.borrow_mut() = Some(desk);
        Root::new(workspace, window, cx)
    });
    cx.run_until_parked();

    let Some(desk) = desk_holder.borrow_mut().take() else {
        panic!("desk was initialized");
    };

    // Agent threads hide retry and ignore retry_from.
    cx.update(|_, cx| {
        desk.update(cx, |desk, cx| {
            desk.thread.target = Some(TurnSource::Agent {
                agent: "harn".to_string(),
                thread_id: "t-1".to_string(),
            });
            desk.lines = vec![
                Entry::User("first".to_string()),
                Entry::Reply("answer".to_string()),
            ];
            let rows = desk.sync_transcript_states(cx);
            assert!(matches!(
                rows[0],
                TranscriptRow::User {
                    can_retry: false,
                    ..
                }
            ));
            assert!(matches!(
                rows[1],
                TranscriptRow::Reply {
                    can_retry: false,
                    ..
                }
            ));
            desk.retry_from(0, cx);
            assert_eq!(desk.lines.len(), 2);
        });
    });
    assert!(rx.try_recv().is_err());

    // Chief threads expose retry, drop the tail, keep one user row, and send resume_user.
    cx.update(|_, cx| {
        desk.update(cx, |desk, cx| {
            desk.thread.target = Some(TurnSource::Chief {
                thread_id: "main".to_string(),
            });
            desk.lines = vec![
                Entry::User("first ask".to_string()),
                Entry::Note("missing API key".into()),
                Entry::User("try again".to_string()),
                Entry::Reply("What would you like me to try again?".to_string()),
            ];
            let rows = desk.sync_transcript_states(cx);
            assert!(matches!(
                rows[0],
                TranscriptRow::User {
                    can_retry: true,
                    ..
                }
            ));
            assert!(matches!(
                rows[3],
                TranscriptRow::Reply {
                    can_retry: true,
                    ..
                }
            ));

            desk.retry_from(0, cx);
            assert_eq!(desk.lines.len(), 1);
            assert!(matches!(&desk.lines[0], Entry::User(text) if text == "first ask"));
        });
    });

    let cmd = match rx.try_recv() {
        Ok(cmd) => cmd,
        Err(err) => panic!("retry emitted Command::Prompt: {err}"),
    };
    assert!(matches!(
        cmd,
        Command::Prompt {
            target: TurnSource::Chief { thread_id },
            text,
            resume_user: Some(0),
        } if thread_id == "main" && text == "first ask"
    ));
}
