use super::meter_row::{context_meter_display, render_context_meter};
use super::*;

pub(in super::super) fn input_panel(
    cx: &mut Context<Desk>,
    composer: Entity<TextareaState>,
    model_combo: Entity<ComboboxState<SearchableVec<ChoiceItem>>>,
    thinking_combo: Entity<ComboboxState<SearchableVec<ChoiceItem>>>,
    state: PanelState,
) -> impl IntoElement {
    let PanelState {
        model,
        thinking,
        folder,
        folder_path,
        can_pick_folder,
        has_folder,
        usage,
        ready,
        running,
        voice,
        focused,
        show_mentions,
        paths,
        show_commands,
        commands,
        suggest_index,
        suggest_lift,
        suggest_scroll,
    } = state;

    let left_tools = h_flex()
        .id("composer-left-tools")
        .debug_selector(|| "composer-left-tools".to_string())
        .flex_shrink_0()
        .max_w_full()
        .items_center()
        .gap_1()
        .child(
            icon_button("add-context")
                .icon(IconName::Plus)
                .xsmall()
                .ghost()
                .disabled(!has_folder)
                .on_click(cx.listener(|desk, _, window, cx| {
                    desk.add_context(window, cx);
                })),
        )
        .child(
            icon_button("insert-slash")
                .icon(Icon::from(AssetIcon::Slash))
                .xsmall()
                .ghost()
                .on_click(cx.listener(|desk, _, window, cx| {
                    desk.insert_slash(window, cx);
                })),
        )
        .child({
            let (mic_icon, mic_tip) = match voice {
                super::super::voice::VoicePhase::Idle => {
                    (Icon::from(IconName::Mic), "Record voice")
                }
                super::super::voice::VoicePhase::Recording => {
                    (Icon::from(AssetIcon::MicOff), "Stop recording")
                }
                super::super::voice::VoicePhase::Transcribing => {
                    (Icon::from(IconName::Mic), "Transcribing...")
                }
            };
            icon_button("voice-input")
                .icon(mic_icon)
                .xsmall()
                .tooltip(mic_tip)
                .when(voice == super::super::voice::VoicePhase::Idle, |btn| {
                    btn.ghost()
                })
                .when(voice == super::super::voice::VoicePhase::Recording, |btn| {
                    btn.danger()
                })
                .when(
                    voice == super::super::voice::VoicePhase::Transcribing,
                    |btn| btn.ghost().loading(true).disabled(true),
                )
                .on_click(cx.listener(|desk, _, window, cx| {
                    desk.toggle_voice(window, cx);
                }))
        })
        .when(voice != super::super::voice::VoicePhase::Idle, |row| {
            let status = match voice {
                super::super::voice::VoicePhase::Idle => "",
                super::super::voice::VoicePhase::Recording => "Recording",
                super::super::voice::VoicePhase::Transcribing => "Transcribing...",
            };
            row.child(
                div()
                    .debug_selector(|| "composer-voice-status".to_string())
                    .text_xs()
                    .text_color(if voice == super::super::voice::VoicePhase::Recording {
                        cx.theme().danger
                    } else {
                        cx.theme().muted_foreground
                    })
                    .child(status),
            )
        })
        .when_some(usage.and_then(context_meter_display), |row, meter| {
            row.child(render_context_meter(meter, cx))
        });

    // Keep controls on one line at normal widths. The right cluster takes the
    // leftover space so Cancel can replace Send without wrapping the row.
    // Wrap onto a right-aligned second row only when the pane is too narrow.
    // Do not clip this row. The model menu opens above it.
    let mut right_tools = h_flex()
        .id("composer-right-tools")
        .debug_selector(|| "composer-right-tools".to_string())
        .ml_auto()
        .flex_grow_1()
        .flex_shrink_1()
        .flex_basis(px(0.))
        .min_w(px(0.))
        .max_w_full()
        .items_center()
        .justify_end()
        .gap_1();
    if let Some(folder_chip) = folder {
        let folder_tip = folder_path.unwrap_or_else(|| folder_chip.clone());
        right_tools = right_tools.child(
            button("folder-chip")
                .label(folder_chip)
                .icon(IconName::Folder)
                .xsmall()
                .ghost()
                .min_w(px(48.))
                .max_w(px(140.))
                .flex_shrink_1()
                .overflow_hidden()
                .tooltip(folder_tip)
                .disabled(!can_pick_folder)
                .on_click(cx.listener(|desk, _, _, cx| {
                    desk.pick_folder(cx);
                    cx.notify();
                })),
        );
    }

    let model_fallback = model.clone();
    let thinking_fallback = thinking.clone();
    right_tools = right_tools
        .child(
            div()
                .flex_shrink_1()
                .min_w(px(72.))
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(|desk, _, _, _| {
                        desk.refresh_models_if_needed();
                    }),
                )
                .child(
                    Combobox::new(&model_combo)
                        .small()
                        .appearance(false)
                        .p_0()
                        .border_0()
                        .h_auto()
                        .menu_width(px(MODEL_MENU_WIDTH))
                        .search_placeholder("Search models...")
                        .footer({
                            let desk = cx.entity();
                            move |_, cx| manage_models_link("manage-models", desk.clone(), cx)
                        })
                        .render_trigger(move |trigger, _, cx| {
                            let label = trigger
                                .selection()
                                .first()
                                .map(|(_, item)| item.label.clone())
                                .unwrap_or_else(|| model_fallback.clone());
                            chip_trigger(
                                "model-chip",
                                label,
                                trigger.is_open(),
                                MODEL_CHIP_LABEL_MAX,
                                cx,
                            )
                        }),
                ),
        )
        .child(
            div().flex_shrink_0().child(
                Combobox::new(&thinking_combo)
                    .small()
                    .appearance(false)
                    .p_0()
                    .border_0()
                    .h_auto()
                    .menu_width(px(160.))
                    .search_placeholder("Search thinking...")
                    .render_trigger(move |trigger, _, cx| {
                        let label = trigger
                            .selection()
                            .first()
                            .map(|(_, item)| item.label.clone())
                            .unwrap_or_else(|| thinking_fallback.clone());
                        chip_trigger(
                            "thinking-chip",
                            label,
                            trigger.is_open(),
                            CHIP_LABEL_MAX,
                            cx,
                        )
                    }),
            ),
        );

    if running {
        right_tools = right_tools.child(
            button("cancel-turn")
                .label("Cancel")
                .xsmall()
                .h(px(24.))
                .flex_shrink_0()
                .danger()
                .on_click(cx.listener(|desk, _, _, cx| {
                    desk.cancel_current_turn();
                    cx.notify();
                })),
        );
    } else {
        right_tools = right_tools.child(
            icon_button("send-prompt")
                .icon(IconName::ArrowUp)
                .xsmall()
                .size(px(24.))
                .flex_shrink_0()
                .when(ready, |btn| btn.primary())
                .when(!ready, |btn| btn.ghost().disabled(true))
                .on_click(cx.listener(|desk, _, window, cx| {
                    desk.send_draft(window, cx);
                })),
        );
    }

    let toolbar = div()
        .id("composer-toolbar")
        .debug_selector(|| "composer-toolbar".to_string())
        .w_full()
        .min_w(px(0.))
        .px_2()
        .pb_2()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_x_2()
        .gap_y_1()
        .child(left_tools)
        .child(right_tools);

    // The list opens over the composer. Keep the caret there, or the next key
    // goes to the popup and the user cannot type or move the highlight.
    let composer_focus = composer.read(cx).focus_handle(cx);
    let desk_for_commands = cx.entity();
    let command_scroll = suggest_scroll.clone();
    if show_commands {
        command_scroll.scroll_to_item(suggest_index);
    }
    let command_anchor = Popover::new("command-suggestions")
        .anchor(Anchor::BottomLeft)
        .open(show_commands)
        .overlay_closable(false)
        .offset(px(6. + suggest_lift))
        .track_focus(&composer_focus)
        .trigger(MentionAnchor)
        .content(move |_, _, _| {
            let desk = desk_for_commands.clone();
            let commands = commands.clone();
            let scroll = command_scroll.clone();
            div()
                .id("command-suggestions-list")
                .w(px(360.))
                .max_h(px(240.))
                .overflow_y_scroll()
                .when(show_commands, |list| list.track_scroll(&scroll))
                .flex()
                .flex_col()
                .gap(px(2.))
                .children(
                    commands
                        .into_iter()
                        .enumerate()
                        .map(move |(index, command)| {
                            let desk = desk.clone();
                            let name = command.name.clone();
                            let description: SharedString = command.description.into();
                            let item_id: SharedString = format!("command-{index}").into();
                            let label: SharedString = format!("/{name}").into();
                            let show_description = !description.is_empty();
                            let picked_index = index;
                            let hover = desk.clone();
                            ListItem::new(item_id)
                                .cursor_pointer()
                                .selected(index == suggest_index)
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .child(div().text_xs().truncate().child(label))
                                        .when(show_description, |row| {
                                            row.child(
                                                div()
                                                    .text_xs()
                                                    .truncate()
                                                    .opacity(0.7)
                                                    .child(description),
                                            )
                                        }),
                                )
                                .on_mouse_enter(move |_, _, cx| {
                                    hover.update(cx, |desk, cx| {
                                        desk.hover_suggestion(picked_index, cx);
                                    });
                                })
                                .on_click(move |_, window, cx| {
                                    let picked = name.clone();
                                    desk.update(cx, |desk, cx| {
                                        desk.pick_command(picked, window, cx);
                                        cx.notify();
                                    });
                                })
                        }),
                )
        });

    let desk_for_mentions = cx.entity();
    let mention_scroll = suggest_scroll.clone();
    if show_mentions {
        mention_scroll.scroll_to_item(suggest_index);
    }
    let mention_anchor = Popover::new("mention-suggestions")
        .anchor(Anchor::BottomLeft)
        .open(show_mentions)
        .overlay_closable(false)
        .offset(px(6. + suggest_lift))
        .track_focus(&composer_focus)
        .trigger(MentionAnchor)
        .content(move |_, _, _| {
            let desk = desk_for_mentions.clone();
            let paths = paths.clone();
            let scroll = mention_scroll.clone();
            div()
                .id("mention-suggestions-list")
                .w(px(360.))
                .max_h(px(200.))
                .overflow_y_scroll()
                .when(show_mentions, |list| list.track_scroll(&scroll))
                .flex()
                .flex_col()
                .gap(px(2.))
                .children(paths.into_iter().enumerate().map(move |(index, path)| {
                    let desk = desk.clone();
                    let label: SharedString = path.clone().into();
                    let item_id: SharedString = format!("mention-path-{index}").into();
                    let picked_index = index;
                    let hover = desk.clone();
                    ListItem::new(item_id)
                        .cursor_pointer()
                        .selected(index == suggest_index)
                        .child(div().text_xs().truncate().child(label))
                        .on_mouse_enter(move |_, _, cx| {
                            hover.update(cx, |desk, cx| {
                                desk.hover_suggestion(picked_index, cx);
                            });
                        })
                        .on_click(move |_, window, cx| {
                            let picked = path.clone();
                            desk.update(cx, |desk, cx| {
                                desk.pick_path(picked, window, cx);
                                cx.notify();
                            });
                        })
                }))
        });

    let border_color = if focused {
        cx.theme().ring
    } else {
        cx.theme().border
    };
    let card = div()
        .id("composer-card")
        .debug_selector(|| "composer-card".to_string())
        .w_full()
        .min_w(px(0.))
        .rounded(cx.theme().radius_lg)
        .bg(cx.theme().input)
        .border_1()
        .border_color(border_color)
        .flex()
        .flex_col()
        .child(
            div().px_1().pt_1().child(crate::clipboard::primary_input(
                composer.clone(),
                Textarea::new(&composer)
                    .appearance(false)
                    .bordered(false)
                    .token(|ctx, _, _| InputToken::new(ctx).icon(IconName::File)),
            )),
        )
        .child(toolbar);

    div().w_full().pt_2().pb_3().flex().justify_center().child(
        thread_column()
            .flex()
            .flex_col()
            .child(command_anchor)
            .child(mention_anchor)
            .child(card),
    )
}
