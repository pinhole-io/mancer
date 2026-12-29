use super::view_choice::thinking_levels;
use super::*;

impl Desk {
    pub(in super::super) fn sync_bot_builder_states(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(project) = self.bot_builder.pending_project.take() {
            self.bot_builder
                .fields
                .project
                .update(cx, |s, cx| s.set_value(project, window, cx));
        }
        if self.bot_builder.fields_dirty {
            self.bot_builder.fields_dirty = false;
            self.bot_builder
                .fields
                .id
                .update(cx, |s, cx| s.set_value("", window, cx));
            self.bot_builder
                .fields
                .name
                .update(cx, |s, cx| s.set_value("", window, cx));
            self.bot_builder
                .fields
                .role_prompt
                .update(cx, |s, cx| s.set_value("", window, cx));
            self.bot_builder
                .fields
                .profile_id
                .update(cx, |s, cx| s.set_value("", window, cx));
            self.bot_builder
                .fields
                .credential_aliases
                .update(cx, |s, cx| s.set_value("", window, cx));
            self.bot_builder
                .fields
                .project
                .update(cx, |s, cx| s.set_value("", window, cx));
        }
        if self.bot_builder.pickers_dirty {
            self.bot_builder.pickers_dirty = false;
            let reject_thinking = self
                .bot_builder
                .catalog_levels
                .get(&self.bot_builder.model)
                .is_some_and(|levels| {
                    !levels.is_empty()
                        && !self.bot_builder.thinking.is_empty()
                        && !levels
                            .iter()
                            .any(|level| level == &self.bot_builder.thinking)
                });
            if reject_thinking {
                self.bot_builder.thinking.clear();
            }
            let allowed = super::super::pane::listed_models(
                &self.bot_builder.models,
                &crate::prefs::current().picker_models,
            );
            let model_source = super::super::pane::compatible_models(
                &allowed,
                &self.bot_builder.catalog_levels,
                &self.bot_builder.thinking,
            );
            let model_items = choice_vec(filtered_model_choices(
                &model_source,
                &self.bot_builder.model,
                "",
            ));
            let selected_model = self.bot_builder.model.clone();
            self.bot_builder.fields.model_combo.update(cx, |combo, cx| {
                combo.set_items(model_items, window, cx);
                combo.set_selected_values(&[selected_model], window, cx);
            });

            let levels = thinking_levels(&self.bot_builder);
            let thinking_items = choice_vec(thinking_choices(&levels, &self.bot_builder.thinking));
            let selected_thinking = self.bot_builder.thinking.clone();
            self.bot_builder
                .fields
                .thinking_combo
                .update(cx, |combo, cx| {
                    combo.set_items(thinking_items, window, cx);
                    combo.set_selected_values(&[selected_thinking], window, cx);
                });
        }
    }

    pub(in super::super) fn on_bot_model_picked(
        &mut self,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.bot_builder.model = value;
        let levels = thinking_levels(&self.bot_builder);
        if !self.bot_builder.thinking.is_empty()
            && !levels
                .iter()
                .any(|level| level == &self.bot_builder.thinking)
        {
            self.bot_builder.thinking.clear();
        }
        self.bot_builder.pickers_dirty = true;
        self.sync_bot_builder_states(window, cx);
        cx.notify();
    }

    pub(in super::super) fn open_bot_builder_new(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pane = Pane::Settings;
        self.section = Section::Bots;
        self.reset_bot_builder(window, cx);
        self.request_bot_catalog();
        self.link.bots();
        cx.emit(DeskEvent::OpenSettings);
    }

    pub(in super::super) fn open_bot_builder_for(
        &mut self,
        bot_id: &BotId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pane = Pane::Settings;
        self.section = Section::Bots;
        self.select_bot_in_builder(bot_id, window, cx);
        self.request_bot_catalog();
        self.link.bots();
        cx.emit(DeskEvent::OpenSettings);
    }

    pub(in super::super) fn request_bot_catalog(&self) {
        self.link.models(TurnSource::Chief {
            thread_id: "main".to_string(),
        });
    }

    pub(in super::super) fn reset_bot_builder(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.bot_builder.selected_id = None;
        self.bot_builder.vm_mode = BotVmMode::Coding;
        self.bot_builder.model.clear();
        self.bot_builder.thinking.clear();
        self.bot_builder.error.clear();
        self.bot_builder.saved_note.clear();
        self.bot_builder.fields_dirty = true;
        self.bot_builder.pickers_dirty = true;
        self.sync_bot_builder_states(window, cx);
    }

    pub(in super::super) fn select_bot_in_builder(
        &mut self,
        bot_id: &BotId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(config) = self
            .bots
            .iter()
            .find(|bot| &bot.config.id == bot_id)
            .map(|bot| bot.config.clone())
        else {
            return;
        };
        self.load_bot_into_builder(&config, window, cx);
    }

    pub(in super::super) fn load_bot_into_builder(
        &mut self,
        config: &BotConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.bot_builder.selected_id = Some(config.id.clone());
        self.bot_builder.vm_mode = config.vm_mode;
        self.bot_builder.model = config.model.clone();
        self.bot_builder.thinking = config.thinking.clone();
        self.bot_builder.error.clear();
        self.bot_builder.saved_note.clear();
        self.bot_builder.fields_dirty = false;
        self.bot_builder.pickers_dirty = true;
        self.bot_builder.fields.id.update(cx, |s, cx| {
            s.set_value(config.id.as_str().to_string(), window, cx)
        });
        self.bot_builder
            .fields
            .name
            .update(cx, |s, cx| s.set_value(config.name.clone(), window, cx));
        self.bot_builder.fields.role_prompt.update(cx, |s, cx| {
            s.set_value(config.role_prompt.clone(), window, cx)
        });
        self.bot_builder.fields.profile_id.update(cx, |s, cx| {
            s.set_value(config.profile_id.clone().unwrap_or_default(), window, cx)
        });
        self.bot_builder
            .fields
            .credential_aliases
            .update(cx, |s, cx| {
                s.set_value(
                    format_credential_aliases(&config.credential_aliases),
                    window,
                    cx,
                )
            });
        self.bot_builder.fields.project.update(cx, |s, cx| {
            s.set_value(config.project.clone().unwrap_or_default(), window, cx)
        });
        self.sync_bot_builder_states(window, cx);
    }

    pub(in super::super) fn pick_bot_project(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose a host project folder".into()),
        });
        cx.spawn(async move |desk, cx| {
            let chosen = match receiver.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                _ => None,
            };
            let Some(path) = chosen else {
                return;
            };
            let text = path.to_string_lossy().into_owned();
            let _ = desk.update(cx, |desk, cx| {
                desk.bot_builder.pending_project = Some(text);
                cx.notify();
            });
        })
        .detach();
    }

    pub(in super::super) fn save_bot_from_builder(&mut self, cx: &mut Context<Self>) {
        let id = self.bot_builder.fields.id.read(cx).value().to_string();
        let name = self.bot_builder.fields.name.read(cx).value().to_string();
        let role_prompt = self
            .bot_builder
            .fields
            .role_prompt
            .read(cx)
            .value()
            .to_string();
        let model = self.bot_builder.model.clone();
        let thinking = self.bot_builder.thinking.clone();
        let profile_id = self
            .bot_builder
            .fields
            .profile_id
            .read(cx)
            .value()
            .to_string();
        let credential_aliases = self
            .bot_builder
            .fields
            .credential_aliases
            .read(cx)
            .value()
            .to_string();
        let project = self.bot_builder.fields.project.read(cx).value().to_string();

        let draft = RawBotDraft {
            id: &id,
            name: &name,
            role_prompt: &role_prompt,
            vm_mode: self.bot_builder.vm_mode,
            model: &model,
            thinking: &thinking,
            profile_id: &profile_id,
            credential_aliases: &credential_aliases,
            project: &project,
        };
        match validate_bot_draft(draft) {
            Ok(config) => {
                self.bot_builder.error.clear();
                self.bot_builder.saved_note = "Saving...".to_string();
                self.link.bot_save(config);
            }
            Err(message) => {
                self.bot_builder.saved_note.clear();
                self.bot_builder.error = message.clone();
                cx.emit(DeskEvent::NotifyError(message.into()));
            }
        }
    }

    pub(in super::super) fn delete_bot_from_builder(&mut self, bot_id: BotId) {
        self.bot_builder.error.clear();
        self.bot_builder.saved_note = "Deleting...".to_string();
        self.link.bot_delete(bot_id);
    }
}
