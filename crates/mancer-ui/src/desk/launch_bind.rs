use super::desk_asset::MancerAssets;
use super::*;

pub(crate) fn launch() {
    // WebKit looks for its helper under /usr. Expose the local build there
    // before GPUI starts threads.
    page_host::expose_page_helpers();
    let mut app = gpui_kit::application().with_assets(MancerAssets);
    match crate::image_http::ImageHttpClient::new() {
        Ok(http) => app = app.with_http_client(std::sync::Arc::new(http)),
        Err(error) => eprintln!("mancer: image http client disabled: {error}"),
    }
    app.run(|cx: &mut App| {
        cx.set_app_identity("mancer", "Mancer");
        gpui_kit::init(cx);
        crate::theme::apply_mancer_theme(cx);
        dock::register_all_panels(cx);
        cx.bind_keys(app_key_bindings(cx));
        let (notes_tx, notes_rx) = mpsc::channel();
        let link = Link::start(socket_path(), notes_tx);
        let bounds = Bounds::centered(None, size(px(1100.), px(760.)), cx);
        let desk_holder: std::rc::Rc<std::cell::RefCell<Option<Entity<Desk>>>> =
            std::rc::Rc::new(std::cell::RefCell::new(None));
        let holder_for_window = desk_holder.clone();
        let (window_handle, _workspace) = match gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Mancer".into()),
                    ..Default::default()
                }),
                app_id: Some("mancer".to_string()),
                ..Default::default()
            },
            cx,
            move |window, cx| {
                let desk = cx.new(|cx| Desk::build_for_window(link, window, cx));
                *holder_for_window.borrow_mut() = Some(desk.clone());
                cx.set_global(dock::DeskGlobal(desk.clone()));
                cx.new(|cx| dock::MancerWorkspace::new(desk, window, cx))
            },
        ) {
            Ok(pair) => pair,
            Err(error) => {
                eprintln!("mancer: {error}");
                return;
            }
        };
        let Some(desk) = desk_holder.borrow_mut().take() else {
            return;
        };
        let Some(root_window) = window_handle.downcast::<gpui_kit::base::Root>() else {
            eprintln!("mancer: open_window did not mount Root");
            return;
        };
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let _ = root_window.update(cx, |_, window, cx| {
            bind_suggestion_keys(&desk, cx);
            desk.update(cx, |desk, cx| {
                desk.window_active = window.is_window_active();
                cx.observe_window_activation(window, |desk, window, _cx| {
                    desk.window_active = window.is_window_active();
                })
                .detach();
                let focus = desk.composer.focus_handle(cx);
                focus.focus(window, cx);

                let composer = desk.composer.clone();
                cx.subscribe_in(
                    &composer,
                    window,
                    |desk, composer, event: &InputEvent, window, cx| match event {
                        InputEvent::PressEnter {
                            secondary: false,
                            shift: false,
                        } => {
                            let text = composer.read(cx).value().to_string();
                            desk.send_prompt(text, window, cx);
                        }
                        InputEvent::Change => {
                            let (text, cursor) = {
                                let read = composer.read(cx);
                                (read.value().to_string(), read.cursor())
                            };
                            desk.on_draft(&text, cursor, cx);
                        }
                        _ => {}
                    },
                )
                .detach();

                let search = desk.search.clone();
                cx.subscribe_in(
                    &search,
                    window,
                    |desk, search, event: &InputEvent, _, cx| {
                        if matches!(event, InputEvent::Change) {
                            desk.filter = search.read(cx).value().to_string();
                            cx.notify();
                        }
                    },
                )
                .detach();

                let model_combo = desk.model_combo.clone();
                cx.subscribe(
                    &model_combo,
                    |desk, _, event: &ComboboxEvent<SearchableVec<ChoiceItem>>, cx| {
                        if let ComboboxEvent::Change(values) = event
                            && let Some(model) = values.first().cloned()
                        {
                            desk.choose_model(model);
                            cx.notify();
                        }
                    },
                )
                .detach();

                let thinking_combo = desk.thinking_combo.clone();
                cx.subscribe(
                    &thinking_combo,
                    |desk, _, event: &ComboboxEvent<SearchableVec<ChoiceItem>>, cx| {
                        if let ComboboxEvent::Change(values) = event
                            && let Some(level) = values.first().cloned()
                        {
                            desk.choose_thinking(level);
                            cx.notify();
                        }
                    },
                )
                .detach();

                let build_combo = desk.build_combo.clone();
                cx.subscribe(
                    &build_combo,
                    |desk, _, event: &ComboboxEvent<SearchableVec<ChoiceItem>>, cx| {
                        if let ComboboxEvent::Change(values) = event
                            && let Some(model) = values.first().cloned()
                        {
                            if model == desk.model {
                                desk.build_model.clear();
                            } else {
                                desk.build_model = model;
                            }
                            cx.notify();
                        }
                    },
                )
                .detach();

                let bot_model = desk.bot_builder.fields.model_combo.clone();
                cx.subscribe_in(
                    &bot_model,
                    window,
                    |desk, _, event: &ComboboxEvent<SearchableVec<ChoiceItem>>, window, cx| {
                        if let ComboboxEvent::Change(values) = event {
                            let value = values.first().cloned().unwrap_or_default();
                            desk.on_bot_model_picked(value, window, cx);
                        }
                    },
                )
                .detach();

                let bot_thinking = desk.bot_builder.fields.thinking_combo.clone();
                cx.subscribe(
                    &bot_thinking,
                    |desk, _, event: &ComboboxEvent<SearchableVec<ChoiceItem>>, cx| {
                        if let ComboboxEvent::Change(values) = event {
                            desk.bot_builder.thinking = values.first().cloned().unwrap_or_default();
                            desk.bot_builder.pickers_dirty = true;
                            cx.notify();
                        }
                    },
                )
                .detach();

                let job_time = desk.schedule.job_fields.time.clone();
                cx.subscribe(&job_time, |desk, _, event: &TimeFieldEvent, cx| {
                    let TimeFieldEvent::Change(time) = event;
                    if let Some(form) = desk.schedule.job_form.as_mut() {
                        form.hour = u8::try_from(time.hour()).unwrap_or(8);
                        form.minute = u8::try_from(time.minute()).unwrap_or(0);
                        cx.notify();
                    }
                })
                .detach();

                let editor = desk.editor.clone();
                cx.subscribe(&editor, |desk, _, event: &EditorEvent, cx| {
                    desk.on_editor(event, cx);
                })
                .detach();
                if let Some(tree_state) = desk.tree.state.clone() {
                    cx.subscribe(&tree_state, |desk, _, event: &TreeEvent, cx| {
                        desk.on_tree_event(event, cx);
                    })
                    .detach();
                }
                let terminal = desk.terminal.clone();
                cx.subscribe(&terminal, |desk, terminal, event: &TerminalEvent, cx| {
                    desk.on_terminal(&terminal, event, cx);
                })
                .detach();
            });
        });
        let weak_desk = desk.downgrade();
        cx.spawn(async move |cx| {
            let mut tick = 0u8;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let mut batch = Vec::new();
                while let Ok(note) = notes_rx.try_recv() {
                    batch.push(note);
                }
                tick = tick.wrapping_add(1);
                let pulse = tick.is_multiple_of(20);
                let tool_tick = tick.is_multiple_of(25);
                let focus = crate::instance::focus_pending();
                if batch.is_empty() && !pulse && !tool_tick && !focus {
                    continue;
                }
                let applied = cx.update(|cx| {
                    if focus {
                        raise_open_window(cx);
                    }
                    let window_active = root_window.is_active(cx).unwrap_or(false);
                    weak_desk.update(cx, |desk, cx| {
                        desk.window_active = window_active;
                        let fresh = !batch.is_empty();
                        if fresh {
                            desk.apply(batch, cx);
                        }
                        let settled = tool_tick && desk.tick_tools();
                        if pulse && desk.generating() {
                            desk.pulse();
                            cx.notify();
                        } else if fresh || settled {
                            cx.notify();
                        }
                    })
                });
                if applied.is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.activate(true);
    });
}

pub(super) fn raise_open_window(cx: &mut App) {
    if cx.windows().is_empty() {
        return;
    }
    for handle in cx.windows() {
        let _ = handle.update(cx, |_, window, _| window.activate_window());
    }
    crate::instance::clear_focus();
    let _ = crate::instance::raise_via_compositor();
}

pub(super) fn bind_suggestion_keys(desk: &Entity<Desk>, cx: &mut App) {
    let desk = desk.clone();
    cx.intercept_keystrokes(move |event, window, cx| {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let key = event.keystroke.key.as_str();
        if key == "escape" {
            let closed = desk.update(cx, |desk, cx| {
                if desk.link_choice.is_some() {
                    desk.close_link_choice(cx);
                    return true;
                }
                if !desk.surface_open {
                    return false;
                }
                desk.surface_open = false;
                cx.notify();
                true
            });
            if closed {
                cx.stop_propagation();
                return;
            }
        }
        if !matches!(key, "up" | "down" | "enter" | "escape") {
            return;
        }
        let handled = desk.update(cx, |desk, cx| desk.on_suggest_key(key, window, cx));
        if handled {
            cx.stop_propagation();
        }
    })
    .detach();
}

pub(crate) fn app_key_bindings(cx: &gpui::App) -> Vec<KeyBinding> {
    [
        bind_key("secondary-b", Box::new(ToggleCode), None, cx),
        bind_key("secondary-`", Box::new(ToggleTerminal), None, cx),
        bind_key("secondary-shift-g", Box::new(ToggleGit), None, cx),
        bind_key("secondary-s", Box::new(SaveFile), Some("CodeEditor"), cx),
        bind_key(
            "ctrl-space",
            Box::new(gpui_kit::component::input::ShowCompletions),
            Some("CodeEditor"),
            cx,
        ),
        bind_key(
            "f12",
            Box::new(gpui_kit::component::input::GoToDefinition),
            Some("CodeEditor"),
            cx,
        ),
        // Standard CUA and hardware clipboard keys for gpui-kit inputs.
        bind_key("ctrl-insert", Box::new(Copy), Some("Input"), cx),
        bind_key("copy", Box::new(Copy), Some("Input"), cx),
        bind_key("shift-insert", Box::new(Paste), Some("Input"), cx),
        bind_key("paste", Box::new(Paste), Some("Input"), cx),
        bind_key("shift-delete", Box::new(Cut), Some("Input"), cx),
        bind_key("cut", Box::new(Cut), Some("Input"), cx),
        // Read-only selectable views (`TextView`, `Diff`).
        bind_key("ctrl-insert", Box::new(Copy), Some("TextView"), cx),
        bind_key("copy", Box::new(Copy), Some("TextView"), cx),
        bind_key("ctrl-insert", Box::new(Copy), Some("Diff"), cx),
        bind_key("copy", Box::new(Copy), Some("Diff"), cx),
        // Terminal clipboard shortcuts (Ctrl+C remains SIGINT, overriding Root's ctrl-c Copy).
        bind_key("ctrl-c", Box::new(SendInterrupt), Some("Terminal"), cx),
        bind_key("ctrl-shift-c", Box::new(Copy), Some("Terminal"), cx),
        bind_key("ctrl-insert", Box::new(Copy), Some("Terminal"), cx),
        bind_key("copy", Box::new(Copy), Some("Terminal"), cx),
        bind_key("ctrl-shift-v", Box::new(Paste), Some("Terminal"), cx),
        bind_key("shift-insert", Box::new(Paste), Some("Terminal"), cx),
        bind_key("paste", Box::new(Paste), Some("Terminal"), cx),
    ]
    .into_iter()
    .flatten()
    .collect()
}

pub(super) fn bind_key(
    keystrokes: &str,
    action: Box<dyn gpui::Action>,
    context: Option<&str>,
    cx: &gpui::App,
) -> Option<KeyBinding> {
    let context_predicate = context.and_then(|ctx| {
        gpui::KeyBindingContextPredicate::parse(ctx)
            .ok()
            .map(std::rc::Rc::new)
    });
    match KeyBinding::load(keystrokes, action, context_predicate, false, None, cx) {
        Ok(binding) => Some(binding),
        Err(error) => {
            eprintln!("mancer: invalid keybinding {keystrokes}: {error}");
            None
        }
    }
}

pub(super) fn socket_path() -> PathBuf {
    match std::env::var_os("MANCER_SOCKET") {
        Some(value) => PathBuf::from(value),
        None => default_socket_path(),
    }
}
