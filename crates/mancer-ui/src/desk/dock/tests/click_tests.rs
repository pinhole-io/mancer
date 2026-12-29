use super::*;

#[gpui_kit::test]
fn a_link_click_asks_for_preview_or_the_default_browser(cx: &mut TestAppContext) {
    let (desk, _workspace, cx) = init_test_workspace(cx);
    cx.update(|_, cx| {
        desk.update(cx, |desk, cx| {
            desk.offer_link_choice(
                "http://127.0.0.1:41000/".to_string(),
                gpui_kit::point(px(48.), px(96.)),
                cx,
            );
        });
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    assert!(
        cx.debug_bounds("link-choice-card").is_some(),
        "link choice card is on screen"
    );
    assert!(cx.debug_bounds("link-choice-preview").is_some());
    assert!(cx.debug_bounds("link-choice-browser").is_some());
    cx.update(|_, cx| {
        assert_eq!(
            desk.read(cx)
                .link_choice
                .as_ref()
                .map(|choice| choice.url.as_str()),
            Some("http://127.0.0.1:41000/")
        );
    });
}

#[gpui_kit::test]
fn unfocused_thread_events_post_system_notifications_and_click_opens_thread(
    cx: &mut TestAppContext,
) {
    use mancer_protocol::{
        PermissionRequest, RequestId, RequestSource, ServerNotice, ThreadRow, ToolKind, TurnSource,
    };

    cx.update(|cx| {
        cx.set_app_identity("mancer", "Mancer");
    });
    let (desk, _workspace, cx) = init_test_workspace(cx);
    let open = TurnSource::Agent {
        agent: "harn".to_string(),
        thread_id: "t-open".to_string(),
    };
    let other = TurnSource::Agent {
        agent: "claude-code".to_string(),
        thread_id: "t-other".to_string(),
    };

    cx.update(|_, cx| {
        desk.update(cx, |desk, cx| {
            desk.window_active = true;
            desk.thread.target = Some(open.clone());
            desk.thread.threads = vec![
                ThreadRow {
                    target: open.clone(),
                    title: "Open thread".to_string(),
                    updated_at: String::new(),
                    folder: None,
                    busy: false,
                },
                ThreadRow {
                    target: other.clone(),
                    title: "Background fix".to_string(),
                    updated_at: String::new(),
                    folder: None,
                    busy: true,
                },
            ];
            // Initial approvals load must not notify.
            desk.apply(
                vec![crate::session::Note::Approvals(vec![PermissionRequest {
                    id: RequestId::new("req-init").unwrap_or_else(|error| panic!("{error:?}")),
                    source: RequestSource::Agent {
                        agent: "claude-code".to_string(),
                        thread_id: "t-other".to_string(),
                    },
                    kind: ToolKind::Edit,
                    title: "Edit Cargo.toml".to_string(),
                    command: None,
                    path: None,
                    project: None,
                    resource: None,
                    input: String::new(),
                    expires_unix: None,
                    requires_human: false,
                }])],
                cx,
            );
            // Focused thread TurnEnded must not notify.
            desk.apply(
                vec![crate::session::Note::Notice(ServerNotice::TurnEnded {
                    source: open.clone(),
                })],
                cx,
            );
            // Cancelled background turn must not notify on TurnEnded.
            desk.apply(
                vec![
                    crate::session::Note::Cancelled {
                        target: other.clone(),
                    },
                    crate::session::Note::Notice(ServerNotice::TurnEnded {
                        source: other.clone(),
                    }),
                ],
                cx,
            );
        });
    });
    cx.run_until_parked();
    assert!(cx.delivered_system_notifications().is_empty());

    // Start a new background turn, then emit Error + TurnEnded + PromptFailed:
    // only one failure notification should post.
    cx.update(|_, cx| {
        desk.update(cx, |desk, cx| {
            desk.apply(
                vec![
                    crate::session::Note::Notice(ServerNotice::TurnStarted {
                        source: other.clone(),
                        text: "work".to_string(),
                    }),
                    crate::session::Note::Notice(ServerNotice::Error {
                        source: Some(other.clone()),
                        message: "boom".to_string(),
                    }),
                    crate::session::Note::Notice(ServerNotice::TurnEnded {
                        source: other.clone(),
                    }),
                    crate::session::Note::PromptFailed {
                        target: other.clone(),
                        message: "boom".to_string(),
                    },
                ],
                cx,
            );
        });
    });
    cx.run_until_parked();
    let delivered = cx.delivered_system_notifications();
    assert_eq!(delivered.len(), 1);
    assert_eq!(delivered[0].title, "Turn failed");
    assert_eq!(delivered[0].body, "claude-code: Background fix");

    // Clicking the notification switches the pending target to that thread.
    let tag = delivered[0].tag.clone();
    cx.simulate_system_notification_response(gpui::SystemNotificationResponse {
        tag,
        action_id: None,
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let pending = desk.read(cx).thread.pending_target.clone();
        assert_eq!(pending, Some(mancer_protocol::OpenTarget::from(other)));
    });
}

#[gpui_kit::test]
fn notification_click_keeps_a_waiting_question(cx: &mut TestAppContext) {
    use mancer_protocol::{
        QuestionRequest, RequestId, RequestSource, ServerNotice, ThreadRow, TurnSource,
    };

    cx.update(|cx| {
        cx.set_app_identity("mancer", "Mancer");
    });
    let (desk, _workspace, cx) = init_test_workspace(cx);
    let open = TurnSource::Agent {
        agent: "harn".to_string(),
        thread_id: "t-open".to_string(),
    };
    let other = TurnSource::Agent {
        agent: "harn".to_string(),
        thread_id: "t-ask".to_string(),
    };
    let question_id = RequestId::new("q-wait").unwrap_or_else(|error| panic!("{error:?}"));

    cx.update(|_, cx| {
        desk.update(cx, |desk, cx| {
            desk.window_active = true;
            desk.thread.target = Some(open.clone());
            desk.thread.threads = vec![
                ThreadRow {
                    target: open.clone(),
                    title: "Open thread".to_string(),
                    updated_at: String::new(),
                    folder: None,
                    busy: false,
                },
                ThreadRow {
                    target: other.clone(),
                    title: "Fun questions".to_string(),
                    updated_at: String::new(),
                    folder: None,
                    busy: true,
                },
            ];
            desk.apply(
                vec![crate::session::Note::Questions(vec![QuestionRequest {
                    id: question_id.clone(),
                    source: RequestSource::Agent {
                        agent: "harn".to_string(),
                        thread_id: "t-ask".to_string(),
                    },
                    prompt: "What is your favorite color?".to_string(),
                    choices: Vec::new(),
                }])],
                cx,
            );
        });
    });
    cx.run_until_parked();
    assert!(cx.delivered_system_notifications().is_empty());

    cx.update(|_, cx| {
        desk.update(cx, |desk, cx| {
            desk.apply(
                vec![crate::session::Note::Notice(
                    ServerNotice::QuestionRequested {
                        request: QuestionRequest {
                            id: question_id.clone(),
                            source: RequestSource::Agent {
                                agent: "harn".to_string(),
                                thread_id: "t-ask".to_string(),
                            },
                            prompt: "What is your favorite color?".to_string(),
                            choices: Vec::new(),
                        },
                    },
                )],
                cx,
            );
        });
    });
    cx.run_until_parked();
    let delivered = cx.delivered_system_notifications();
    assert_eq!(delivered.len(), 1);
    assert_eq!(delivered[0].title, "Question waiting");
    assert_eq!(delivered[0].body, "harn: Fun questions");
    assert!(!delivered[0].body.contains("favorite"));

    let tag = delivered[0].tag.clone();
    cx.simulate_system_notification_response(gpui::SystemNotificationResponse {
        tag,
        action_id: None,
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let desk = desk.read(cx);
        assert_eq!(
            desk.thread.pending_target.clone(),
            Some(mancer_protocol::OpenTarget::from(other.clone()))
        );
        assert_eq!(desk.questions.len(), 1);
        assert!(
            desk.questions
                .values()
                .any(|request| request.id == question_id)
        );
        assert!(desk.answering.is_empty());
    });
}
