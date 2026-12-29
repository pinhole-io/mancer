use super::row::preset_row;
use super::setting_field::{field_label, field_slot};
use super::*;

pub(in super::super) fn agents(
    cx: &mut Context<Desk>,
    drafts: &[AgentDraft],
    names: &[String],
    from_cli: bool,
    error: &str,
    bare: bool,
) -> impl gpui::IntoElement + use<> {
    let mut body = div()
        .id("settings-agents")
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap_2();
    if !bare {
        body = body.flex_1().h_full().overflow_y_scroll().p_4().child(
            div()
                .text_sm()
                .font_semibold()
                .text_color(cx.theme().foreground)
                .child("Agents"),
        );
        body = body.child(agent_notes(cx));
    } else {
        body = body.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(
                "This list does not store API keys. Log in with each CLI before the first prompt.",
            ),
        );
    }
    if from_cli {
        body = body.child(Alert::warning(
            "settings-cli-warning",
            "This list comes from --agent. Stop mancerd and start it without --agent.",
        ));
    }
    if !error.is_empty() {
        body = body.child(Alert::error("settings-error", error.to_string()));
    }
    let mut rows = div().flex().flex_col();
    if !drafts.is_empty() {
        rows = rows.child(agent_head(cx));
    }
    for (index, draft) in drafts.iter().enumerate() {
        rows = rows.child(agent_row(cx, index, draft, from_cli));
    }
    body = body.child(rows);
    if !from_cli {
        body = body.child(preset_row(cx, names));
        if !bare {
            body =
                body.child(
                    div().child(button("save-agents").label("Save").primary().on_click(
                        cx.listener(|desk, _, _, cx| {
                            desk.save_agents(cx);
                            cx.notify();
                        }),
                    )),
                );
        }
    }
    body
}

pub(super) fn agent_notes(cx: &mut Context<Desk>) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child("Each row is a name, a program, and its arguments. This page does not store API keys.")
        .child("Claude Code runs claude-agent-acp. Codex runs codex-acp. Cursor runs agent acp.")
        .child("Log in with that CLI before the first prompt. A missing package is installed with npm.")
}

pub(super) fn agent_head(cx: &gpui::App) -> gpui::Div {
    div()
        .w_full()
        .flex()
        .items_center()
        .gap_2()
        .pb_1()
        .child(agent_col_name().child(field_label(cx, "Name")))
        .child(agent_col_program().child(field_label(cx, "Program")))
        .child(agent_col_args().child(field_label(cx, "Arguments")))
        .child(div().w(px(88.)).flex_shrink_0())
}

pub(super) fn agent_col_name() -> gpui::Div {
    div().w(px(160.)).flex_shrink_0().min_w(px(0.))
}

pub(super) fn agent_col_program() -> gpui::Div {
    div().flex_1().min_w(px(140.))
}

pub(super) fn agent_col_args() -> gpui::Div {
    div().flex_1().min_w(px(120.))
}

pub(super) fn agent_row(
    cx: &mut Context<Desk>,
    index: usize,
    draft: &AgentDraft,
    from_cli: bool,
) -> impl gpui::IntoElement + use<> {
    let mut args = div()
        .id(SharedString::from(format!("settings-agent-args-{index}")))
        .debug_selector(move || format!("settings-agent-args-{index}"))
        .w_full()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_1();
    for (arg_index, field) in draft.args.iter().enumerate() {
        args = args.child(field_slot(field.clone()).w(px(112.)).flex_none());
        if !from_cli {
            let row = index;
            args = args.child(
                icon_button(SharedString::from(format!("drop-arg-{index}-{arg_index}")))
                    .icon(IconName::Minus)
                    .xsmall()
                    .ghost()
                    .on_click(cx.listener(move |desk, _, _, cx| {
                        desk.remove_argument(row, arg_index);
                        cx.notify();
                    })),
            );
        }
    }
    if !from_cli {
        let row = index;
        args = args.child(
            icon_button(SharedString::from(format!("add-arg-{index}")))
                .icon(IconName::Plus)
                .xsmall()
                .ghost()
                .on_click(cx.listener(move |desk, _, window, cx| {
                    desk.add_argument(row, window, cx);
                    cx.notify();
                })),
        );
    }
    let mut end = div()
        .w(px(88.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_end()
        .gap_1();
    if !draft.state.is_empty() {
        end = end.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(draft.state.clone()),
        );
    }
    if !from_cli {
        let row = index;
        end = end.child(
            icon_button(SharedString::from(format!("drop-agent-{index}")))
                .icon(IconName::Close)
                .xsmall()
                .danger()
                .ghost()
                .on_click(cx.listener(move |desk, _, _, cx| {
                    desk.remove_draft(row);
                    cx.notify();
                })),
        );
    }
    let mut block = div()
        .id(SharedString::from(format!("settings-agent-row-{index}")))
        .debug_selector(move || format!("settings-agent-row-{index}"))
        .w_full()
        .min_w(px(0.))
        .py_1()
        .flex()
        .flex_col()
        .gap_1()
        .border_b_1()
        .border_color(cx.theme().border);
    let line = div()
        .w_full()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(
            agent_col_name().child(
                field_slot(draft.name.clone())
                    .id(SharedString::from(format!("settings-agent-name-{index}")))
                    .debug_selector(move || format!("settings-agent-name-{index}"))
                    .w_full(),
            ),
        )
        .child(
            agent_col_program().child(
                field_slot(draft.program.clone())
                    .id(SharedString::from(format!(
                        "settings-agent-program-{index}"
                    )))
                    .debug_selector(move || format!("settings-agent-program-{index}"))
                    .w_full(),
            ),
        )
        .child(agent_col_args().child(args))
        .child(end);
    block = block.child(line);
    if !draft.error.is_empty() {
        block = block.child(Alert::error(
            SharedString::from(format!("agent-error-{index}")),
            draft.error.clone(),
        ));
    }
    block
}

impl Desk {
    pub(in super::super) fn show_agents(
        &mut self,
        section: mancer_protocol::AgentSection,
        cx: &mut Context<Self>,
    ) {
        let refresh = self.expect_roster || self.settings_error == "agents are updating";
        self.roster = section.agents;
        self.settings_from_cli = section.from_cli;
        if refresh {
            self.drafts_dirty = true;
            self.expect_roster = false;
            self.settings_error.clear();
            if self.saving_agents {
                self.saving_agents = false;
                if self.setup_advance_agents {
                    self.setup_advance_agents = false;
                    self.setup_error.clear();
                    self.advance_setup(cx);
                } else {
                    cx.emit(DeskEvent::NotifySuccess("Agents saved.".into()));
                }
            }
        }
    }

    pub(in super::super) fn add_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_from_cli || self.drafts.len() >= MAX_AGENTS {
            self.settings_error = "too many agents".to_string();
            return;
        }
        let draft = self.make_draft("", "", std::iter::empty(), "", "", window, cx);
        self.drafts.push(draft);
    }

    pub(in super::super) fn save_agents(&mut self, cx: &mut Context<Self>) {
        if self.settings_from_cli {
            self.settings_error = "stop mancerd and start it without --agent".to_string();
            return;
        }
        match collect_agents(&self.drafts, cx) {
            Ok(agents) => {
                self.settings_error.clear();
                self.expect_roster = true;
                self.saving_agents = true;
                self.link.config_set(agents);
            }
            Err(message) => {
                self.settings_error = message.clone();
                if !self.setup_open {
                    cx.emit(DeskEvent::NotifyError(message.into()));
                }
            }
        }
    }
}

pub(in super::super) fn collect_agents(
    drafts: &[AgentDraft],
    cx: &Context<Desk>,
) -> Result<Vec<AgentConfig>, String> {
    if drafts.is_empty() {
        return Err("the list needs at least one agent".to_string());
    }
    if drafts.len() > MAX_AGENTS {
        return Err("too many agents".to_string());
    }
    let mut seen = Vec::new();
    let mut agents = Vec::new();
    for draft in drafts {
        let name = draft.name.read(cx).value().trim().to_string();
        if !valid_agent_name(&name) {
            return Err("invalid agent name".to_string());
        }
        if seen.iter().any(|current: &String| current == &name) {
            return Err("duplicate agent name".to_string());
        }
        seen.push(name.clone());
        let program = draft.program.read(cx).value().trim().to_string();
        if !valid_agent_word(&program) {
            return Err("invalid argument".to_string());
        }
        let mut argv = vec![program];
        for field in &draft.args {
            let word = field.read(cx).value().trim().to_string();
            if word.is_empty() {
                continue;
            }
            if !valid_agent_word(&word) {
                return Err("invalid argument".to_string());
            }
            argv.push(word);
        }
        if argv.len() > MAX_AGENT_ARGS {
            return Err("too many arguments".to_string());
        }
        agents.push(AgentConfig {
            name,
            argv,
            state: String::new(),
            error: String::new(),
        });
    }
    Ok(agents)
}
