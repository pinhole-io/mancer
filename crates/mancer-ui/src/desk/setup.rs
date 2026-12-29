//! First-launch setup. It walks through the key, appearance, agents, features, and voice.

use gpui::{Context, IntoElement, SharedString, div, prelude::*, px, relative};
use gpui_kit::component::StyledExt as _;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::Input;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use mancer_protocol::parse_setup_key;

use super::Desk;
use super::settings::{self, Section};
use crate::control::button;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum SetupStep {
    Welcome,
    Key,
    Appearance,
    Agents,
    Features,
    Voice,
    Done,
}

impl SetupStep {
    const TOTAL: u8 = 7;

    fn title(self) -> &'static str {
        match self {
            Self::Welcome => "Welcome",
            Self::Key => "Model key",
            Self::Appearance => "Appearance",
            Self::Agents => "Agents",
            Self::Features => "Features",
            Self::Voice => "Voice",
            Self::Done => "Done",
        }
    }

    fn index(self) -> u8 {
        match self {
            Self::Welcome => 1,
            Self::Key => 2,
            Self::Appearance => 3,
            Self::Agents => 4,
            Self::Features => 5,
            Self::Voice => 6,
            Self::Done => 7,
        }
    }

    fn next(self) -> Self {
        match self {
            Self::Welcome => Self::Key,
            Self::Key => Self::Appearance,
            Self::Appearance => Self::Agents,
            Self::Agents => Self::Features,
            Self::Features => Self::Voice,
            Self::Voice => Self::Done,
            Self::Done => Self::Done,
        }
    }

    fn prev(self) -> Self {
        match self {
            Self::Welcome => Self::Welcome,
            Self::Key => Self::Welcome,
            Self::Appearance => Self::Key,
            Self::Agents => Self::Appearance,
            Self::Features => Self::Agents,
            Self::Voice => Self::Features,
            Self::Done => Self::Voice,
        }
    }
}

/// Show the flow when setup is unfinished and no model key is present.
pub(super) fn should_show(setup_done: bool, key_present: bool) -> bool {
    !setup_done && !key_present
}

/// A modal over the whole window. The scrim takes clicks and focus.
pub(super) fn layer(desk: &mut Desk, cx: &mut Context<Desk>) -> impl IntoElement {
    let body = if desk.setup_open {
        view(desk, cx).into_any_element()
    } else {
        checking(cx).into_any_element()
    };
    div()
        .id("setup-modal")
        .track_focus(&desk.setup_focus)
        .absolute()
        .inset_0()
        .size_full()
        .occlude()
        .flex()
        .items_center()
        .justify_center()
        .bg(cx.theme().overlay)
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx: &mut gpui::App| {
            cx.stop_propagation()
        })
        .on_mouse_down(gpui::MouseButton::Right, |_, _, cx: &mut gpui::App| {
            cx.stop_propagation()
        })
        .on_mouse_down(gpui::MouseButton::Middle, |_, _, cx: &mut gpui::App| {
            cx.stop_propagation()
        })
        .on_key_down(|_, _, cx: &mut gpui::App| cx.stop_propagation())
        .child(
            div()
                .occlude()
                .w(px(720.))
                .max_w(relative(0.92))
                .max_h(relative(0.82))
                .bg(cx.theme().background)
                .border_1()
                .border_color(cx.theme().border)
                .rounded(cx.theme().radius_lg)
                .overflow_hidden()
                .flex()
                .flex_col()
                .child(body),
        )
}

fn checking(cx: &mut Context<Desk>) -> impl IntoElement {
    div()
        .w_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_3()
        .p_6()
        .child(
            div()
                .text_sm()
                .text_color(cx.theme().foreground)
                .child("Checking the model key."),
        )
        .child(
            button("setup-skip-check")
                .label("Skip setup")
                .outline()
                .small()
                .on_click(cx.listener(|desk, _, _, cx| {
                    desk.finish_setup(cx);
                })),
        )
}

fn view(desk: &mut Desk, cx: &mut Context<Desk>) -> impl IntoElement {
    let step = desk.setup_step;
    let fonts = cx.text_system().all_font_names();
    let mut body = div()
        .id("mancer-setup")
        .min_h(px(0.))
        .overflow_y_scroll()
        .flex_shrink(1.)
        .flex()
        .flex_col()
        .px_4()
        .py_3()
        .gap_3();
    body = match step {
        SetupStep::Welcome => body.child(welcome(cx)),
        SetupStep::Key => body.child(key_form(desk, cx)),
        SetupStep::Appearance => body.child(settings::appearance(cx, &fonts, true)),
        SetupStep::Agents => {
            let names = desk
                .drafts
                .iter()
                .map(|draft| draft.name.read(cx).value().trim().to_string())
                .collect::<Vec<_>>();
            body.child(settings::agents(
                cx,
                &desk.drafts,
                &names,
                desk.settings_from_cli,
                &desk.settings_error,
                true,
            ))
        }
        SetupStep::Features => body.child(settings::features(cx, desk.features, true)),
        SetupStep::Voice => body.child(settings::voice(
            cx,
            &desk.voice_devices,
            desk.voice_devices_loading,
            true,
        )),
        SetupStep::Done => body.child(done(cx)),
    };
    let busy = desk.setup_saving || (step == SetupStep::Agents && desk.saving_agents);
    div()
        .w_full()
        .max_h(relative(1.))
        .min_h(px(0.))
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(header(cx, step))
        .child(div().px_4().pt_3().flex_shrink_0().child(intro(cx, step)))
        .child(body)
        .when(!desk.setup_error.is_empty(), |card| {
            let message = desk.setup_error.clone();
            card.child(
                div()
                    .px_4()
                    .pb_2()
                    .flex_shrink_0()
                    .child(Alert::error("setup-error", message)),
            )
        })
        .child(
            div()
                .px_4()
                .py_3()
                .flex_shrink_0()
                .border_t_1()
                .border_color(cx.theme().border)
                .child(actions(cx, step, busy)),
        )
}

fn header(cx: &mut Context<Desk>, step: SetupStep) -> impl IntoElement {
    div()
        .px_4()
        .pt_4()
        .pb_3()
        .flex_shrink_0()
        .border_b_1()
        .border_color(cx.theme().border)
        .flex()
        .items_center()
        .justify_between()
        .child(
            div()
                .text_sm()
                .font_semibold()
                .text_color(cx.theme().foreground)
                .child(step.title()),
        )
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(format!("Step {} of {}", step.index(), SetupStep::TOTAL)),
        )
}

fn intro(cx: &mut Context<Desk>, step: SetupStep) -> impl IntoElement {
    let text = match step {
        SetupStep::Welcome => "Mancer is the desk. A thread runs one agent.",
        SetupStep::Key => {
            "Set one model key. Skip this step when the key is already in the environment."
        }
        SetupStep::Appearance => "Choose the theme, the fonts, and the text size.",
        SetupStep::Agents => {
            "Harn is the default agent. Add Claude Code, Codex, or Cursor when you want them."
        }
        SetupStep::Features => {
            "Each switch turns one part of the desk on. Off stops that part. Saved work stays."
        }
        SetupStep::Voice => "Choose the microphone used for voice input in the composer.",
        SetupStep::Done => "The desk is next. The tray lists threads that are working.",
    };
    div()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text)
}

fn welcome(cx: &mut Context<Desk>) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .text_sm()
        .text_color(cx.theme().foreground)
        .child("Threads keep one conversation each.")
        .child("The tray icon lists threads that are working.")
        .child("An approval waits until you decide.")
}

fn done(cx: &mut Context<Desk>) -> impl IntoElement {
    div()
        .text_sm()
        .text_color(cx.theme().foreground)
        .child("Finish opens the desk. You can open this flow again from Settings.")
}

fn key_form(desk: &Desk, cx: &mut Context<Desk>) -> impl IntoElement {
    let openai = desk.key_choice == "openai";
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(choice(cx, "openai", "OpenAI key", openai))
        .child(choice(cx, "gateway", "Gateway URL and key", !openai))
        .when(openai, |column| {
            column
                .child(field_label(cx, "OpenAI API key"))
                .child(masked_field(&desk.openai_key))
        })
        .when(!openai, |column| {
            column
                .child(field_label(cx, "Gateway URL"))
                .child(crate::clipboard::primary_input(
                    desk.gateway_url.clone(),
                    Input::new(&desk.gateway_url).small(),
                ))
                .child(field_label(cx, "Gateway key"))
                .child(masked_field(&desk.gateway_key))
        })
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("Other provider keys stay in the environment."),
        )
}

fn choice(
    cx: &mut Context<Desk>,
    id: &'static str,
    label: &'static str,
    selected: bool,
) -> impl IntoElement {
    div()
        .id(SharedString::from(format!("setup-choice-{id}")))
        .h(px(32.))
        .px_2()
        .flex()
        .items_center()
        .rounded(cx.theme().radius)
        .text_sm()
        .cursor_pointer()
        .when(selected, |row| row.bg(cx.theme().list_active))
        .when(!selected, |row| {
            row.hover(|row| row.bg(cx.theme().list_hover))
        })
        .on_click(cx.listener(move |desk, _, _, cx| {
            desk.key_choice = id.to_string();
            cx.notify();
        }))
        .child(label)
}

fn field_label(cx: &mut Context<Desk>, text: &'static str) -> impl IntoElement {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text)
}

fn masked_field(state: &gpui::Entity<gpui_kit::component::input::InputState>) -> impl IntoElement {
    crate::clipboard::primary_input(state.clone(), Input::new(state).small().mask_toggle())
}

fn actions(cx: &mut Context<Desk>, step: SetupStep, saving: bool) -> impl IntoElement {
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

fn skip_or_next(cx: &mut Context<Desk>, step: SetupStep, saving: bool) -> impl IntoElement {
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
    pub(super) fn open_setup(&mut self) {
        self.setup_forced = true;
        self.setup_open = true;
        self.setup_step = SetupStep::Welcome;
        self.setup_error.clear();
    }

    pub(super) fn finish_setup(&mut self, cx: &mut Context<Self>) {
        crate::prefs::update(|prefs| prefs.setup_done = true);
        self.setup_done_closed();
        cx.notify();
    }

    pub(super) fn advance_setup(&mut self, cx: &mut Context<Self>) {
        self.setup_step = self.setup_step.next();
        if self.setup_step == SetupStep::Voice {
            self.refresh_voice_devices(cx);
        }
    }

    pub(super) fn submit_key(&mut self, cx: &mut Context<Self>) {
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

    pub(super) fn submit_agents(&mut self, cx: &mut Context<Self>) {
        self.setup_advance_agents = true;
        self.setup_error.clear();
        self.save_agents(cx);
        if !self.saving_agents {
            self.setup_advance_agents = false;
        }
        cx.notify();
    }

    fn setup_done_closed(&mut self) {
        self.setup_open = false;
        self.setup_forced = false;
        self.setup_saving = false;
        self.setup_advance_agents = false;
        if self.section == Section::Setup {
            self.section = Section::Appearance;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{SetupStep, should_show};

    #[test]
    fn setup_stays_closed_after_it_is_done() {
        assert!(!should_show(true, false));
        assert!(should_show(false, false));
        assert!(!should_show(false, true));
    }

    #[test]
    fn setup_steps_walk_through_voice_before_done() {
        let mut forward = vec![SetupStep::Welcome];
        while let Some(&last) = forward.last() {
            let next = last.next();
            if next == last {
                break;
            }
            forward.push(next);
        }
        assert_eq!(
            forward,
            vec![
                SetupStep::Welcome,
                SetupStep::Key,
                SetupStep::Appearance,
                SetupStep::Agents,
                SetupStep::Features,
                SetupStep::Voice,
                SetupStep::Done,
            ]
        );
        assert_eq!(forward.len(), usize::from(SetupStep::TOTAL));
        for (idx, step) in forward.iter().enumerate() {
            assert_eq!(usize::from(step.index()), idx + 1);
        }

        let mut backward = vec![SetupStep::Done];
        while let Some(&last) = backward.last() {
            let prev = last.prev();
            if prev == last {
                break;
            }
            backward.push(prev);
        }
        backward.reverse();
        assert_eq!(backward, forward);
    }
}
