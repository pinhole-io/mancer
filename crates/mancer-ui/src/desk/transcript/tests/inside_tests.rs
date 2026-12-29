#[gpui_kit::test]
fn reply_markdown_wraps_inside_the_thread_column(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::component::text::TextViewState;
    use gpui_kit::{AppContext as _, Entity, ParentElement as _, Render, Styled as _, div, px};

    use super::super::{TranscriptRow, render_transcript_row};

    use crate::desk::pane::THREAD_COLUMN_WIDTH;
    use crate::session::Link;

    struct ReplyProbe {
        desk: Entity<crate::desk::Desk>,
        state: Entity<TextViewState>,
    }

    impl Render for ReplyProbe {
        fn render(
            &mut self,
            _: &mut gpui_kit::Window,
            cx: &mut gpui_kit::Context<Self>,
        ) -> impl gpui_kit::IntoElement {
            let row = TranscriptRow::Reply {
                index: 0,
                text: String::new(),
                state: self.state.clone(),
                show_actions: true,
                can_retry: false,
            };
            div()
                .w(px(THREAD_COLUMN_WIDTH))
                .h(px(700.))
                .child(render_transcript_row(&row, 0, &self.desk, cx))
        }
    }

    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::theme::apply_mancer_theme(cx);
    });

    let bullet = format!(
        "- The daemon owns `mancerd` and listens on a private socket. {}",
        "newline-delimited JSON-RPC ".repeat(16)
    );
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let desk = cx.new(|cx| crate::desk::Desk::build_for_window(Link::pair().0, window, cx));
        let state = cx.new(|cx| TextViewState::markdown(&bullet, cx));
        ReplyProbe { desk, state }
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });

    let bounds = cx
        .debug_bounds("reply-body")
        .unwrap_or_else(|| panic!("reply body is on screen"));
    assert!(
        bounds.size.width <= px(THREAD_COLUMN_WIDTH + 1.),
        "reply width {:?} is wider than the thread column",
        bounds.size.width
    );
    assert!(
        bounds.size.height > px(80.),
        "reply height {:?} means the markdown did not wrap",
        bounds.size.height
    );
}

#[gpui::test]
fn step_list_scrolls_inside_message_scroller_without_pushing_content_down(
    cx: &mut gpui::TestAppContext,
) {
    use gpui::{
        AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
        Render, ScrollDelta, ScrollEvent, SharedString, Styled as _, div, point, px,
    };
    use gpui_kit::component::collapsible::Collapsible;
    use gpui_kit::component::message_scroller::{MessageScroller, MessageScrollerState};
    use gpui_kit::component::v_flex;

    use super::super::step_list_container;

    struct StepListHarness {
        scroller: Entity<MessageScrollerState>,
    }

    impl Render for StepListHarness {
        fn render(
            &mut self,
            _window: &mut gpui::Window,
            _cx: &mut Context<Self>,
        ) -> impl IntoElement {
            let scroller = MessageScroller::new(
                "test-transcript",
                self.scroller.clone(),
                |index, _window, _cx| match index {
                    0 => div()
                        .h(px(400.))
                        .child("Earlier message")
                        .into_any_element(),
                    1 => Collapsible::new()
                        .open(true)
                        .motion_id("test-agent-col")
                        .w_full()
                        .gap_1()
                        .child(
                            div()
                                .debug_selector(|| "trigger".to_string())
                                .h(px(28.))
                                .child("Review code"),
                        )
                        .content(step_list_container(
                            SharedString::from("test-step-list"),
                            20,
                            v_flex().w_full().gap_1().children((0..20).map(|idx| {
                                div()
                                    .debug_selector(move || format!("step-row-{idx}"))
                                    .h(px(28.))
                                    .child(format!("Read file_{idx}.rs"))
                            })),
                        ))
                        .into_any_element(),
                    _ => div()
                        .debug_selector(|| "below-row".to_string())
                        .h(px(40.))
                        .child("Content below")
                        .into_any_element(),
                },
            );
            div().size_full().child(scroller)
        }
    }

    cx.update(gpui_kit::init);
    let scroller_holder: std::rc::Rc<std::cell::RefCell<Option<Entity<MessageScrollerState>>>> =
        std::rc::Rc::new(std::cell::RefCell::new(None));
    let scroller_slot = scroller_holder.clone();
    let (_, cx) = cx.add_window_view(|_, cx| {
        let scroller = cx.new(|cx| MessageScrollerState::new(3, cx));
        *scroller_slot.borrow_mut() = Some(scroller.clone());
        StepListHarness { scroller }
    });
    cx.update(|window, cx| {
        _ = window.draw(cx);
    });
    let _ = cx.refresh();
    cx.update(|window, cx| {
        _ = window.draw(cx);
    });
    let _ = cx.refresh();
    cx.update(|window, cx| {
        _ = window.draw(cx);
    });

    let Some(row0_before) = cx.debug_bounds("step-row-0") else {
        panic!("step-row-0 should be painted");
    };
    let Some(below_bounds) = cx.debug_bounds("below-row") else {
        panic!("below-row should be painted");
    };
    // Expanded list stays bounded around STEP_LIST_SCROLL_MAX_H instead of pushing below-row down by 20 rows (~640px).
    let list_span = below_bounds.origin.y - row0_before.origin.y;
    assert!(
        list_span >= px(160.) && list_span < px(220.),
        "expanded step list height out of expected bounded range: span={list_span:?}"
    );

    let Some(scroller) = scroller_holder.borrow().clone() else {
        panic!("scroller initialized");
    };
    let outer_before = cx.read(|cx| scroller.read(cx).logical_scroll_top());

    // Scroll downward with a pixel-delta trackpad gesture inside the step list.
    let scroll_point = point(
        row0_before.origin.x + px(40.),
        row0_before.origin.y + px(40.),
    );
    cx.simulate_event(ScrollEvent {
        position: scroll_point,
        delta: ScrollDelta::Pixels(point(px(0.), px(-120.))),
        ..Default::default()
    });
    cx.update(|window, cx| {
        _ = window.draw(cx);
    });

    let Some(row0_after_pixels) = cx.debug_bounds("step-row-0") else {
        panic!("step-row-0 bounds after pixel scroll");
    };
    assert!(
        row0_after_pixels.origin.y < row0_before.origin.y - px(50.),
        "step list did not scroll on pixel wheel: before={row0_before:?}, after={row0_after_pixels:?}"
    );

    // Scroll further downward with a line-delta mouse wheel inside the step list.
    cx.simulate_event(ScrollEvent {
        position: scroll_point,
        delta: ScrollDelta::Lines(point(0.0, -3.0)),
        ..Default::default()
    });
    cx.update(|window, cx| {
        _ = window.draw(cx);
    });

    let Some(row0_after_lines) = cx.debug_bounds("step-row-0") else {
        panic!("step-row-0 bounds after line scroll");
    };
    let outer_after = cx.read(|cx| scroller.read(cx).logical_scroll_top());

    assert!(
        row0_after_lines.origin.y < row0_after_pixels.origin.y - px(10.),
        "step list did not scroll on line wheel: before={row0_after_pixels:?}, after={row0_after_lines:?}"
    );
    assert_eq!(
        outer_after.item_ix, outer_before.item_ix,
        "outer MessageScroller should not have scrolled while scrolling the step list"
    );
    assert_eq!(
        outer_after.offset_in_item, outer_before.offset_in_item,
        "outer MessageScroller offset changed while scrolling the step list"
    );
}
