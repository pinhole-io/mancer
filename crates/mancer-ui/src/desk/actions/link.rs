use super::*;

impl Desk {
    pub(in super::super) fn open_image_lightbox(&mut self, url: String, cx: &mut Context<Self>) {
        if let Some(clean) = super::super::transcript::safe_image_lightbox_url(&url) {
            self.lightbox_image = Some(clean);
            cx.notify();
        }
    }

    pub(in super::super) fn close_image_lightbox(&mut self, cx: &mut Context<Self>) {
        if self.lightbox_image.take().is_some() {
            cx.notify();
        }
    }

    /// Ask where to open a clicked `http` or `https` link.
    pub(in super::super) fn offer_link_choice(
        &mut self,
        url: String,
        position: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(clean) = crate::session::safe_browser_url(&url) else {
            return;
        };
        self.link_choice = Some(super::super::LinkChoice {
            url: clean,
            position,
        });
        cx.notify();
    }

    pub(in super::super) fn close_link_choice(&mut self, cx: &mut Context<Self>) {
        if self.link_choice.take().is_some() {
            cx.notify();
        }
    }

    /// Open the pending link in the built-in browser tab.
    pub(in super::super) fn open_link_in_preview(&mut self, cx: &mut Context<Self>) {
        let Some(choice) = self.link_choice.take() else {
            return;
        };
        cx.emit(super::super::DeskEvent::OpenPreview(choice.url));
        cx.notify();
    }

    /// Open the pending link in the user default browser.
    pub(in super::super) fn open_link_in_default_browser(&mut self, cx: &mut Context<Self>) {
        let Some(choice) = self.link_choice.take() else {
            return;
        };
        cx.open_url(&choice.url);
        cx.notify();
    }

    pub(in super::super) fn sync_ui_states(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pickers_dirty {
            self.pickers_dirty = false;
            if !self.levels.is_empty()
                && !self.thinking.is_empty()
                && !self.levels.iter().any(|level| level == &self.thinking)
            {
                self.thinking = self.levels[0].clone();
            }
            let agent = matches!(self.thread.target, Some(TurnSource::Agent { .. }));
            let allowed = pane::models_for_picker(
                &self.models,
                &crate::prefs::current().picker_models,
                agent,
            );
            let models =
                pane::menu_models(&self.model, &allowed, &self.catalog_levels, &self.thinking);
            let current_model = self.model.clone();
            self.model_combo.update(cx, |combo, cx| {
                combo.set_items(string_choice_vec(&models), window, cx);
                if current_model.is_empty() || !models.iter().any(|model| model == &current_model) {
                    combo.set_selected_values(&[], window, cx);
                } else {
                    combo.set_selected_values(&[current_model], window, cx);
                }
            });

            let levels = pane::shown_levels(&self.levels);
            let current_thinking = self.thinking.clone();
            self.thinking_combo.update(cx, |combo, cx| {
                combo.set_items(string_choice_vec(&levels), window, cx);
                if current_thinking.is_empty()
                    || !levels.iter().any(|level| level == &current_thinking)
                {
                    combo.set_selected_values(&[], window, cx);
                } else {
                    combo.set_selected_values(&[current_thinking], window, cx);
                }
            });

            let build_selected = if self.build_model.is_empty() {
                self.model.clone()
            } else {
                self.build_model.clone()
            };
            let build_names = pane::menu_models(
                &build_selected,
                &allowed,
                &self.catalog_levels,
                &self.thinking,
            );
            self.build_combo.update(cx, |combo, cx| {
                combo.set_items(string_choice_vec(&build_names), window, cx);
                if build_selected.is_empty()
                    || !build_names.iter().any(|model| model == &build_selected)
                {
                    combo.set_selected_values(&[], window, cx);
                } else {
                    combo.set_selected_values(&[build_selected], window, cx);
                }
            });
        }
        if self.drafts_dirty {
            self.drafts_dirty = false;
            let roster = self.roster.clone();
            self.fill_drafts(&roster, window, cx);
        }
        self.sync_bot_builder_states(window, cx);
        self.sync_question_input(window, cx);
    }

    pub(in super::super) fn build_plan(&mut self, cx: &mut Context<Self>) {
        if self.is_current_busy() {
            return;
        }
        let Some(target) = self.thread.target.clone() else {
            return;
        };
        let Some(plan) = self.plans.get(&target).cloned() else {
            return;
        };
        if plan.body.is_empty() && plan.steps.is_empty() {
            return;
        }
        let text = super::super::dock::build_prompt(&plan);
        let chosen = if self.build_model.is_empty() || self.build_model == self.model {
            String::new()
        } else {
            let chosen = self.build_model.clone();
            self.model = chosen.clone();
            self.pickers_dirty = true;
            chosen
        };
        self.lines.push(Entry::User(text.clone()));
        self.thread.chosen = true;
        if self.preview == "New thread" {
            self.preview = clip_preview(&text);
            if let Some(row) = self
                .thread
                .threads
                .iter_mut()
                .find(|row| row.target == target)
            {
                row.title = self.preview.clone();
            }
        }
        self.trim_lines();
        self.start_run(&target);
        self.link.build(target, chosen, text);
        cx.emit(DeskEvent::ShowChat);
        cx.notify();
    }
}
