use super::*;

pub(super) fn masked_field(
    state: &gpui::Entity<gpui_kit::component::input::InputState>,
) -> impl IntoElement {
    crate::clipboard::primary_input(state.clone(), Input::new(state).small().mask_toggle())
}

pub(super) fn actions(cx: &mut Context<Desk>, step: SetupStep, saving: bool) -> impl IntoElement {
    div()
        .w_full()
        .flex()
        .justify_between()
        .child(
            button("setup-back")
                .label("Back")
                .outline()
                .small()
                .disabled(step == SetupStep::Welcome || saving)
                .on_click(cx.listener(|desk, _, _, cx| {
                    desk.setup_step = desk.setup_step.prev();
                    if desk.setup_step == SetupStep::Voice {
                        desk.refresh_voice_devices(cx);
                    }
                    desk.setup_error.clear();
                    cx.notify();
                })),
        )
        .child(div().flex().gap_2().child(skip_or_next(cx, step, saving)))
}

pub(super) fn skip_or_next(
    cx: &mut Context<Desk>,
    step: SetupStep,
    saving: bool,
) -> impl IntoElement {
    let label = match step {
        SetupStep::Key => "Skip",
        SetupStep::Done => "Finish",
        _ => "Next",
    };
    let mut row = div().flex().gap_2();
    if step == SetupStep::Key {
        row = row.child(
            button("setup-skip-key")
                .label(label)
                .outline()
                .small()
                .disabled(saving)
                .on_click(cx.listener(|desk, _, _, cx| {
                    desk.setup_error.clear();
                    desk.advance_setup(cx);
                    cx.notify();
                })),
        );
    }
    let next_label = if step == SetupStep::Done {
        "Finish"
    } else if step == SetupStep::Key {
        "Save key"
    } else {
        "Next"
    };
    row.child(
        button("setup-next")
            .label(next_label)
            .primary()
            .small()
            .disabled(saving)
            .on_click(cx.listener(move |desk, _, _, cx| {
                if step == SetupStep::Done {
                    desk.finish_setup(cx);
                    return;
                }
                if step == SetupStep::Key {
                    desk.submit_key(cx);
                    return;
                }
                if step == SetupStep::Agents {
                    desk.submit_agents(cx);
                    return;
                }
                desk.setup_error.clear();
                desk.advance_setup(cx);
                cx.notify();
            })),
    )
}

impl Desk {
    pub(in super::super) fn open_setup(&mut self) {
        self.setup_forced = true;
        self.setup_open = true;
        self.setup_step = SetupStep::Welcome;
        self.setup_error.clear();
    }

    pub(in super::super) fn finish_setup(&mut self, cx: &mut Context<Self>) {
        crate::prefs::update(|prefs| prefs.setup_done = true);
        self.setup_done_closed();
        cx.notify();
    }

    pub(in super::super) fn advance_setup(&mut self, cx: &mut Context<Self>) {
        self.setup_step = self.setup_step.next();
        if self.setup_step == SetupStep::Voice {
            self.refresh_voice_devices(cx);
        }
    }

    pub(in super::super) fn submit_key(&mut self, cx: &mut Context<Self>) {
        let parsed = if self.key_choice == "gateway" {
            let url = self.gateway_url.read(cx).value().to_string();
            let key = self.gateway_key.read(cx).value().to_string();
            if url.trim().is_empty() && key.trim().is_empty() {
                self.advance_setup(cx);
                cx.notify();
                return;
            }
            parse_setup_key("gateway", &key, Some(&url))
        } else {
            let key = self.openai_key.read(cx).value().to_string();
            if key.trim().is_empty() {
                self.advance_setup(cx);
                cx.notify();
                return;
            }
            parse_setup_key("openai", &key, None)
        };
        match parsed {
            Ok(parsed) => {
                self.setup_saving = true;
                self.setup_error.clear();
                self.link.setup_save(parsed);
            }
            Err(message) => self.setup_error = message.to_string(),
        }
        cx.notify();
    }

    pub(in super::super) fn submit_agents(&mut self, cx: &mut Context<Self>) {
        self.setup_advance_agents = true;
        self.setup_error.clear();
        self.save_agents(cx);
        if !self.saving_agents {
            self.setup_advance_agents = false;
        }
        cx.notify();
    }

    pub(super) fn setup_done_closed(&mut self) {
        self.setup_open = false;
        self.setup_forced = false;
        self.setup_saving = false;
        self.setup_advance_agents = false;
        if self.section == Section::Setup {
            self.section = Section::Appearance;
        }
    }
}
