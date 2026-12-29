use super::*;

impl Desk {
    pub(in super::super) fn refresh_voice_devices(&mut self, cx: &mut Context<Self>) {
        if self.voice_devices_loading {
            return;
        }
        self.voice_devices_loading = true;
        let background = cx.background_executor().clone();
        self.voice_devices_task = Some(cx.spawn(async move |desk, cx| {
            let devices = background
                .spawn(async { skald::list_input_devices() })
                .await;
            let _ = desk.update(cx, |desk, cx| {
                desk.voice_devices = devices;
                desk.voice_devices_loading = false;
                desk.voice_devices_task = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(in super::super) fn toggle_voice(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match std::mem::replace(&mut self.voice, voice::VoiceState::Idle) {
            voice::VoiceState::Idle => {
                let device = voice::selected_device_name(&crate::prefs::current().voice_device);
                match skald::VoiceCapture::start(device) {
                    Ok(capture) => {
                        self.voice = voice::VoiceState::Recording(capture);
                        cx.notify();
                    }
                    Err(error) => {
                        self.push_note(voice::capture_error_message(&error));
                        cx.notify();
                    }
                }
            }
            voice::VoiceState::Recording(capture) => {
                self.voice = voice::VoiceState::Transcribing;
                let desk = cx.weak_entity();
                let background = cx.background_executor().clone();
                self.voice_task = Some(window.spawn(cx, async move |async_cx| {
                    let outcome = background
                        .spawn(async move { voice::stop_and_transcribe(capture) })
                        .await;
                    let _ = async_cx.update(|window, cx| {
                        let _ = desk.update(cx, |desk, cx| {
                            desk.finish_voice(outcome, window, cx);
                        });
                    });
                }));
                cx.notify();
            }
            voice::VoiceState::Transcribing => {
                self.voice = voice::VoiceState::Transcribing;
            }
        }
    }

    pub(super) fn finish_voice(
        &mut self,
        outcome: Result<voice::VoiceResult, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.voice = voice::VoiceState::Idle;
        self.voice_task = None;
        match outcome {
            Ok(result) => {
                if result.text.is_empty() {
                    self.push_note("No speech was transcribed.");
                } else {
                    self.insert_transcript(&result.text, window, cx);
                    if result.truncated {
                        self.push_note(
                            "Voice recording reached the maximum length and was truncated.",
                        );
                    }
                }
            }
            Err(message) => {
                self.push_note(message);
            }
        }
        cx.notify();
    }

    pub(in super::super) fn insert_transcript(
        &mut self,
        transcript: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let existing = self.composer.read(cx).value().to_string();
        let insertion = voice::transcript_insertion(&existing, transcript);
        if insertion.is_empty() {
            return;
        }
        self.composer.update(cx, |composer, cx| {
            let end = composer.text().len();
            composer.set_selected_range(end..end, cx);
            composer.insert(&insertion, window, cx);
            composer.focus(window, cx);
        });
    }

    pub(in super::super) fn send_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).value().to_string();
        self.send_prompt(text, window, cx);
    }

    pub(in super::super) fn on_suggest_key(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.composer.read(cx).focus_handle(cx).is_focused(window) {
            return false;
        }
        if self.suggestion_count() == 0 {
            return false;
        }
        match key {
            "up" => {
                self.step_suggestion(-1);
                cx.notify();
                true
            }
            "down" => {
                self.step_suggestion(1);
                cx.notify();
                true
            }
            "enter" => {
                self.accept_suggestion(window, cx);
                true
            }
            "escape" => {
                self.dismiss_suggestion(cx);
                true
            }
            _ => false,
        }
    }

    pub(in super::super) fn hover_suggestion(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.suggest_index == index {
            return;
        }
        self.suggest_index = index;
        cx.notify();
    }

    pub(super) fn step_suggestion(&mut self, delta: isize) {
        let count = self.suggestion_count();
        self.suggest_index = step_index(self.suggest_index, count, delta);
    }

    pub(super) fn accept_suggestion(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clamp_suggestion();
        if self.slash.is_some() {
            let Some(name) = self
                .filtered_commands()
                .get(self.suggest_index)
                .map(|command| command.name.clone())
            else {
                return;
            };
            self.pick_command(name, window, cx);
            return;
        }
        if self.mention.is_some() {
            let Some(path) = self.paths.get(self.suggest_index).cloned() else {
                return;
            };
            self.pick_path(path, window, cx);
        }
    }

    pub(super) fn dismiss_suggestion(&mut self, cx: &mut Context<Self>) {
        self.suggest_dismissed = self.slash.clone().or(self.mention.clone());
        self.slash = None;
        self.mention = None;
        self.suggest_index = 0;
        cx.notify();
    }

    pub(in super::super) fn clamp_suggestion(&mut self) {
        let count = self.suggestion_count();
        if self.suggest_index >= count {
            self.suggest_index = count.saturating_sub(1);
        }
    }

    pub(in super::super) fn suggestion_count(&self) -> usize {
        if self.slash.is_some() {
            self.filtered_commands().len()
        } else if self.mention.is_some() {
            self.paths.len()
        } else {
            0
        }
    }

    pub(in super::super) fn filtered_commands(&self) -> Vec<mancer_protocol::SlashCommand> {
        let Some(query) = self.slash.as_ref().map(|item| item.query.as_str()) else {
            return Vec::new();
        };
        let Some(stored) = self
            .thread
            .target
            .as_ref()
            .and_then(|target| self.commands.get(target))
        else {
            return Vec::new();
        };
        stored
            .iter()
            .filter(|command| command_matches(&command.name, query))
            .cloned()
            .collect()
    }

    pub(in super::super) fn pick_command(
        &mut self,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(slash) = self.slash.take() else {
            return;
        };
        self.suggest_index = 0;
        self.suggest_dismissed = None;
        self.composer.update(cx, |composer, cx| {
            let token = InlineToken::new(name.clone(), format!("/{name}"));
            let _ = composer.replace_range_with_token(slash.start..slash.end, token, window, cx);
            composer.insert(" ", window, cx);
            composer.focus(window, cx);
        });
    }

    pub(in super::super) fn pick_path(
        &mut self,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mention) = self.mention.take() else {
            return;
        };
        self.suggest_index = 0;
        self.suggest_dismissed = None;
        self.path_query = None;
        self.paths.clear();
        self.composer.update(cx, |composer, cx| {
            let token = InlineToken::new(path.clone(), format!("@{path}"));
            let _ =
                composer.replace_range_with_token(mention.start..mention.end, token, window, cx);
            composer.insert(" ", window, cx);
            composer.focus(window, cx);
        });
    }
}
