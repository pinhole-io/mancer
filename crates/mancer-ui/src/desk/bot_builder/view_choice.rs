use super::*;

pub(in super::super) fn view(
    cx: &mut Context<Desk>,
    bots: &[BotSummary],
    builder: &BotBuilderPane,
) -> impl IntoElement + use<> {
    let mut roster = div()
        .id("settings-bots-list")
        .w(px(210.))
        .flex_shrink_0()
        .h_full()
        .border_r_1()
        .border_color(cx.theme().border)
        .p_2()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            button("bot-builder-new")
                .label("New bot")
                .icon(IconName::Plus)
                .small()
                .outline()
                .w_full()
                .on_click(cx.listener(|desk, _, window, cx| {
                    desk.reset_bot_builder(window, cx);
                    cx.notify();
                })),
        );

    if bots.is_empty() {
        roster = roster.child(
            div()
                .px_2()
                .py_1()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("No saved bots."),
        );
    }
    for bot in bots {
        let bot_id = bot.config.id.clone();
        let selected = builder.selected_id.as_ref() == Some(&bot_id);
        let label: SharedString = if bot.config.name.is_empty() {
            bot_id.as_str().to_string().into()
        } else {
            format!(
                "{} ({})",
                bot.config.name,
                vm_mode_badge(bot.config.vm_mode)
            )
            .into()
        };
        let state: SharedString = presence_short(&bot.presence).into();
        roster = roster.child(
            ListItem::new(SharedString::from(format!("settings-bot-row-{bot_id}")))
                .cursor_pointer()
                .selected(selected)
                .on_click(cx.listener(move |desk, _, window, cx| {
                    desk.select_bot_in_builder(&bot_id, window, cx);
                    cx.notify();
                }))
                .child(
                    h_flex()
                        .w_full()
                        .justify_between()
                        .gap_1()
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .text_xs()
                                .truncate()
                                .child(label),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(state),
                        ),
                ),
        );
    }

    let heading = if let Some(bot_id) = &builder.selected_id {
        format!("Edit bot ({bot_id})")
    } else {
        "Create bot".to_string()
    };

    let mut page = div()
        .id("settings-bots-form")
        .flex_1()
        .min_w(px(0.))
        .h_full()
        .overflow_y_scroll()
        .p_4()
        .flex()
        .flex_col()
        .gap_3()
        .child(
            div()
                .text_sm()
                .font_semibold()
                .text_color(cx.theme().foreground)
                .child(heading),
        )
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(
                    "Bots run in isolated VMs with optional host project mounts and vault credential aliases.",
                ),
        );

    if !builder.error.is_empty() {
        page = page.child(Alert::error("bot-builder-error", builder.error.clone()));
    }
    if !builder.saved_note.is_empty() {
        page = page.child(Alert::info("bot-builder-note", builder.saved_note.clone()));
    }

    let form = v_form()
        .columns(2)
        .small()
        .child(
            Field::new()
                .label("Bot ID")
                .child(crate::clipboard::primary_input(
                    builder.fields.id.clone(),
                    Input::new(&builder.fields.id).small(),
                )),
        )
        .child(
            Field::new()
                .label("Name")
                .child(crate::clipboard::primary_input(
                    builder.fields.name.clone(),
                    Input::new(&builder.fields.name).small(),
                )),
        )
        .child(
            Field::new()
                .col_span(2)
                .label("VM mode")
                .child(vm_mode_selector(cx, builder.vm_mode)),
        )
        .child(Field::new().col_span(2).label("Role prompt").child(
            crate::clipboard::primary_input(
                builder.fields.role_prompt.clone(),
                Textarea::new(&builder.fields.role_prompt).small(),
            ),
        ))
        .child(
            Field::new().label("Model").child(
                Combobox::new(&builder.fields.model_combo)
                    .small()
                    .search_placeholder("Search models...")
                    .menu_width(px(super::super::pane::MODEL_MENU_WIDTH))
                    .w_full()
                    .footer({
                        let desk = cx.entity();
                        move |_, cx| {
                            super::super::pane::manage_models_link(
                                "manage-bot-models",
                                desk.clone(),
                                cx,
                            )
                        }
                    }),
            ),
        )
        .child(
            Field::new().label("Thinking").child(
                Combobox::new(&builder.fields.thinking_combo)
                    .small()
                    .w_full(),
            ),
        )
        .child(
            Field::new()
                .label("Profile ID")
                .child(crate::clipboard::primary_input(
                    builder.fields.profile_id.clone(),
                    Input::new(&builder.fields.profile_id).small(),
                )),
        )
        .child(
            Field::new()
                .label("Credential aliases (comma-separated)")
                .child(crate::clipboard::primary_input(
                    builder.fields.credential_aliases.clone(),
                    Input::new(&builder.fields.credential_aliases).small(),
                )),
        )
        .child(
            Field::new()
                .col_span(2)
                .label("Host project path (optional)")
                .child(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .child(
                            crate::clipboard::primary_input(
                                builder.fields.project.clone(),
                                Input::new(&builder.fields.project).small(),
                            )
                            .flex_1()
                            .min_w(px(0.)),
                        )
                        .child(
                            button("bot-project-browse")
                                .label("Browse")
                                .small()
                                .outline()
                                .on_click(cx.listener(|desk, _, _, cx| {
                                    desk.pick_bot_project(cx);
                                })),
                        ),
                ),
        );

    let mut actions =
        h_flex()
            .pt_1()
            .gap_2()
            .child(
                button("bot-save")
                    .label("Save Bot")
                    .primary()
                    .on_click(cx.listener(|desk, _, _, cx| {
                        desk.save_bot_from_builder(cx);
                        cx.notify();
                    })),
            );

    if let Some(selected_id) = builder.selected_id.clone() {
        let open_id = selected_id.clone();
        actions = actions
            .child(
                button("bot-open-chat")
                    .label("Open Chat")
                    .outline()
                    .on_click(cx.listener(move |desk, _, _, cx| {
                        desk.open_bot(open_id.clone());
                        cx.notify();
                    })),
            )
            .child(
                button("bot-delete")
                    .label("Delete Bot")
                    .danger()
                    .on_click(cx.listener(move |desk, _, _, cx| {
                        desk.delete_bot_from_builder(selected_id.clone());
                        cx.notify();
                    })),
            );
    }

    page = page.child(form).child(actions);

    div()
        .flex_1()
        .min_w(px(0.))
        .min_h(px(0.))
        .h_full()
        .flex()
        .flex_row()
        .child(roster)
        .child(page)
}

pub(super) fn vm_mode_selector(
    cx: &mut Context<Desk>,
    active: BotVmMode,
) -> impl IntoElement + use<> {
    ButtonGroup::new("bot-vm-mode")
        .small()
        .outline()
        .child(
            button("vm-coding")
                .label("Coding (code)")
                .selected(active == BotVmMode::Coding),
        )
        .child(
            button("vm-browser")
                .label("Browser (browser)")
                .selected(active == BotVmMode::Browser),
        )
        .child(
            button("vm-hybrid")
                .label("Hybrid (hybrid)")
                .selected(active == BotVmMode::Hybrid),
        )
        .on_click(cx.listener(|desk, clicks: &Vec<usize>, _, cx| {
            if let Some(index) = clicks.first().copied() {
                desk.bot_builder.vm_mode = match index {
                    1 => BotVmMode::Browser,
                    2 => BotVmMode::Hybrid,
                    _ => BotVmMode::Coding,
                };
                cx.notify();
            }
        }))
}

pub(in super::super) fn filtered_model_choices(
    models: &[String],
    selected: &str,
    query: &str,
) -> Vec<(String, String)> {
    let mut names = models.to_vec();
    if !selected.is_empty() && !names.iter().any(|model| model == selected) {
        names.insert(0, selected.to_string());
    }
    let mut rows = Vec::new();
    let needle = query.trim().to_ascii_lowercase();
    if needle.is_empty() || "default".contains(&needle) {
        rows.push((String::new(), "Default".to_string()));
    }
    for model in menu_hits(&names, query) {
        rows.push((model.clone(), model));
    }
    rows
}

pub(in super::super) fn thinking_choices(
    levels: &[String],
    _selected: &str,
) -> Vec<(String, String)> {
    let levels = if levels.is_empty() {
        FALLBACK_THINKING
            .iter()
            .map(|level| (*level).to_string())
            .collect::<Vec<_>>()
    } else {
        levels.to_vec()
    };
    let mut rows = vec![(String::new(), "Default".to_string())];
    for level in levels {
        rows.push((level.clone(), level));
    }
    rows
}

pub(super) fn thinking_levels(builder: &BotBuilderPane) -> Vec<String> {
    builder
        .catalog_levels
        .get(&builder.model)
        .filter(|levels| !levels.is_empty())
        .cloned()
        .unwrap_or_else(|| {
            FALLBACK_THINKING
                .iter()
                .map(|level| (*level).to_string())
                .collect()
        })
}
