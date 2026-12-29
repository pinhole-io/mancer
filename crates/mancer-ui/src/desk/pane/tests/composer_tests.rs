#[gpui::test]
fn composer_keeps_height_when_cancel_replaces_send(cx: &mut gpui::TestAppContext) {
    use crate::session::Link;
    use gpui::{Context, Entity, Render, ScrollHandle, SharedString, Window, div, prelude::*, px};
    use mancer_protocol::ContextUsage;

    struct ComposerProbe {
        desk: Entity<crate::desk::Desk>,
        running: bool,
    }

    impl Render for ComposerProbe {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let running = self.running;
            let panel = self.desk.update(cx, |desk, cx| {
                let composer = desk.composer.clone();
                let model_combo = desk.model_combo.clone();
                let thinking_combo = desk.thinking_combo.clone();
                super::super::input_panel(
                    cx,
                    composer,
                    model_combo,
                    thinking_combo,
                    super::super::PanelState {
                        model: SharedString::from("openrouter:deepseek/deepseek-v4.1-flash-1214"),
                        thinking: SharedString::from("medium"),
                        folder: Some(SharedString::from("test4")),
                        folder_path: Some(SharedString::from("/tmp/test4")),
                        can_pick_folder: true,
                        has_folder: true,
                        usage: Some(ContextUsage {
                            used: 20_000,
                            size: 1_000_000,
                            ..Default::default()
                        }),
                        ready: false,
                        running,
                        voice: super::super::super::voice::VoicePhase::Idle,
                        focused: true,
                        show_mentions: false,
                        paths: Vec::new(),
                        show_commands: false,
                        commands: Vec::new(),
                        suggest_index: 0,
                        suggest_lift: 0.0,
                        suggest_scroll: ScrollHandle::new(),
                    },
                )
                .into_any_element()
            });
            div()
                .w(px(super::super::THREAD_COLUMN_WIDTH))
                .p_2()
                .child(panel)
        }
    }

    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::theme::apply_mancer_theme(cx);
    });

    let (view, cx) = cx.add_window_view(|window, cx| {
        let desk = cx.new(|cx| crate::desk::Desk::build_for_window(Link::pair().0, window, cx));
        ComposerProbe {
            desk,
            running: false,
        }
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });

    let Some(idle_card) = cx.debug_bounds("composer-card") else {
        panic!("composer card bounds missing while idle");
    };
    let (Some(idle_left), Some(idle_right)) = (
        cx.debug_bounds("composer-left-tools"),
        cx.debug_bounds("composer-right-tools"),
    ) else {
        panic!("composer toolbar bounds missing while idle");
    };
    assert!(
        (idle_left.origin.y - idle_right.origin.y).abs() <= px(2.),
        "idle toolbar wrapped: left={idle_left:?}, right={idle_right:?}"
    );

    cx.update(|window, cx| {
        view.update(cx, |probe, cx| {
            probe.running = true;
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });

    let Some(running_card) = cx.debug_bounds("composer-card") else {
        panic!("composer card bounds missing while running");
    };
    let (Some(running_left), Some(running_right)) = (
        cx.debug_bounds("composer-left-tools"),
        cx.debug_bounds("composer-right-tools"),
    ) else {
        panic!("composer toolbar bounds missing while running");
    };
    assert!(
        (running_card.size.height - idle_card.size.height).abs() <= px(1.),
        "composer height jumped from {:?} to {:?}",
        idle_card.size.height,
        running_card.size.height
    );
    assert!(
        (running_left.origin.y - running_right.origin.y).abs() <= px(2.),
        "running toolbar wrapped: left={running_left:?}, right={running_right:?}"
    );
}

#[gpui::test]
fn model_picker_shows_the_full_model_name(cx: &mut gpui::TestAppContext) {
    use crate::session::Link;
    use gpui::{
        Context, Entity, Modifiers, Render, ScrollHandle, SharedString, Window, div, prelude::*,
        px, size,
    };
    use gpui_kit::base::Root;

    const MODEL: &str = "openrouter:deepseek/deepseek-v4.1-flash";
    const CHIP: &str = "deepseek/deepseek-v4.1-flash";

    struct ComposerProbe {
        desk: Entity<crate::desk::Desk>,
    }

    impl Render for ComposerProbe {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let panel = self.desk.update(cx, |desk, cx| {
                let composer = desk.composer.clone();
                let model_combo = desk.model_combo.clone();
                let thinking_combo = desk.thinking_combo.clone();
                super::super::input_panel(
                    cx,
                    composer,
                    model_combo,
                    thinking_combo,
                    super::super::PanelState {
                        model: SharedString::from(MODEL),
                        thinking: SharedString::from("none"),
                        folder: None,
                        folder_path: None,
                        can_pick_folder: false,
                        has_folder: false,
                        usage: None,
                        ready: true,
                        running: false,
                        voice: super::super::super::voice::VoicePhase::Idle,
                        focused: true,
                        show_mentions: false,
                        paths: Vec::new(),
                        show_commands: false,
                        commands: Vec::new(),
                        suggest_index: 0,
                        suggest_lift: 0.0,
                        suggest_scroll: ScrollHandle::new(),
                    },
                )
                .into_any_element()
            });
            div()
                .size_full()
                .p_2()
                .child(panel)
                .child(
                    div().flex().child(
                        div()
                            .debug_selector(|| "model-name-xs".to_string())
                            .text_xs()
                            .whitespace_nowrap()
                            .child(CHIP),
                    ),
                )
                .child(
                    div().flex().child(
                        div()
                            .debug_selector(|| "model-name-sm".to_string())
                            .text_sm()
                            .whitespace_nowrap()
                            .child(MODEL),
                    ),
                )
        }
    }

    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::theme::apply_mancer_theme(cx);
    });

    let (_, cx) = cx.add_window_view(|window, cx| {
        let desk = cx.new(|cx| crate::desk::Desk::build_for_window(Link::pair().0, window, cx));
        let probe = cx.new(|_| ComposerProbe { desk });
        Root::new(probe, window, cx)
    });
    cx.simulate_resize(size(px(1200.), px(800.)));
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });

    let Some(chip) = cx.debug_bounds("model-chip") else {
        panic!("model chip bounds missing");
    };
    cx.simulate_click(chip.center(), Modifiers::default());
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });

    let Some(label) = cx.debug_bounds("model-chip-label") else {
        panic!("model chip label bounds missing");
    };
    let Some(xs) = cx.debug_bounds("model-name-xs") else {
        panic!("unconstrained model name bounds missing");
    };
    let Some(sm) = cx.debug_bounds("model-name-sm") else {
        panic!("menu model name bounds missing");
    };
    let Some(menu) = cx.debug_bounds("manage-models") else {
        panic!("model menu did not open");
    };

    assert!(
        label.size.width + px(1.) >= xs.size.width,
        "chip clipped the model name: label={:?} full={:?}",
        label.size.width,
        xs.size.width
    );
    assert!(
        menu.size.width + px(1.) >= sm.size.width,
        "menu clipped the model name: menu={:?} full={:?}",
        menu.size.width,
        sm.size.width
    );
}

#[gpui::test]
fn composer_voice_status_renders_and_transcript_inserts_without_sending(
    cx: &mut gpui::TestAppContext,
) {
    use crate::session::Link;
    use gpui::{Context, Entity, Render, ScrollHandle, SharedString, Window, div, prelude::*, px};
    use mancer_protocol::TurnSource;

    struct VoiceProbe {
        desk: Entity<crate::desk::Desk>,
        voice: super::super::super::voice::VoicePhase,
    }

    impl Render for VoiceProbe {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let voice = self.voice;
            let panel = self.desk.update(cx, |desk, cx| {
                let composer = desk.composer.clone();
                let model_combo = desk.model_combo.clone();
                let thinking_combo = desk.thinking_combo.clone();
                super::super::input_panel(
                    cx,
                    composer,
                    model_combo,
                    thinking_combo,
                    super::super::PanelState {
                        model: SharedString::from("openai:gpt-6.1-terra"),
                        thinking: SharedString::from("none"),
                        folder: None,
                        folder_path: None,
                        can_pick_folder: false,
                        has_folder: false,
                        usage: None,
                        ready: voice == super::super::super::voice::VoicePhase::Idle,
                        running: false,
                        voice,
                        focused: true,
                        show_mentions: false,
                        paths: Vec::new(),
                        show_commands: false,
                        commands: Vec::new(),
                        suggest_index: 0,
                        suggest_lift: 0.0,
                        suggest_scroll: ScrollHandle::new(),
                    },
                )
                .into_any_element()
            });
            div()
                .w(px(super::super::THREAD_COLUMN_WIDTH))
                .p_2()
                .child(panel)
        }
    }

    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::theme::apply_mancer_theme(cx);
    });

    let (link, rx) = Link::pair();
    let link_cell = std::rc::Rc::new(std::cell::RefCell::new(Some(link)));
    let (view, cx) = cx.add_window_view(move |window, cx| {
        let link = link_cell
            .borrow_mut()
            .take()
            .unwrap_or_else(|| Link::pair().0);
        let desk = cx.new(|cx| crate::desk::Desk::build_for_window(link, window, cx));
        VoiceProbe {
            desk,
            voice: super::super::super::voice::VoicePhase::Recording,
        }
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    assert!(
        cx.debug_bounds("composer-voice-status").is_some(),
        "recording status should appear on composer"
    );

    cx.update(|window, cx| {
        let desk = view.read(cx).desk.clone();
        desk.update(cx, |desk, cx| {
            desk.thread.target = Some(TurnSource::Chief {
                thread_id: "main".to_string(),
            });
            desk.voice = super::super::super::voice::VoiceState::Transcribing;
            desk.composer.update(cx, |composer, cx| {
                composer.set_value("draft", window, cx);
            });
            desk.send_prompt("draft".to_string(), window, cx);
            desk.voice = super::super::super::voice::VoiceState::Idle;
            desk.insert_transcript("spoken words", window, cx);
            assert_eq!(
                desk.composer.read(cx).value().as_ref(),
                "draft spoken words"
            );
        });
        view.update(cx, |probe, cx| {
            probe.voice = super::super::super::voice::VoicePhase::Idle;
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
    cx.run_until_parked();

    assert!(
        rx.try_recv().is_err(),
        "voice transcription and guarded send must not dispatch a prompt"
    );
    assert!(
        cx.debug_bounds("composer-voice-status").is_none(),
        "idle voice status should disappear"
    );
}
