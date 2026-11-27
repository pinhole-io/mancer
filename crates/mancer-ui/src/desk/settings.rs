//! Settings pane. Agents, Bots, and Style tabs.

use gpui::{Context, Entity, SharedString, Window, div, prelude::*, px};
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, StyledExt as _};
use mancer_protocol::{
    AgentConfig, BotSummary, MAX_AGENT_ARGS, MAX_AGENTS, valid_agent_name, valid_agent_word,
};

use super::bot_builder::{self, BotBuilderPane};
use super::{Desk, DeskEvent};

/// Which surface fills the main pane.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pane {
    Chat,
    Settings,
}

/// Which tab is open inside Settings.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Section {
    Agents,
    Bots,
    Style,
}

/// One agent row on the settings page.
pub(crate) struct AgentDraft {
    pub name: Entity<InputState>,
    pub program: Entity<InputState>,
    pub args: Vec<Entity<InputState>>,
    pub state: String,
    pub error: String,
}

const PRESETS: &[(&str, &str, &str, &str, &[&str])] = &[
    ("add-harn", "Harn", "harn", "harn", &["acp"]),
    (
        "add-claude",
        "Claude Code",
        "claude-code",
        "claude-agent-acp",
        &[],
    ),
    ("add-codex", "Codex", "codex", "codex-acp", &[]),
    ("add-cursor", "Cursor", "cursor", "agent", &["acp"]),
];

pub(super) struct SettingsState<'a> {
    pub(super) drafts: &'a [AgentDraft],
    pub(super) from_cli: bool,
    pub(super) error: &'a str,
    pub(super) bots: &'a [BotSummary],
    pub(super) bot_builder: &'a BotBuilderPane,
    pub(super) section: Section,
    pub(super) guide: Option<&'a crate::guide::GuideShowcase>,
}

/// The settings page. Top `TabBar` switches between Agents, Bots, and Style.
pub(super) fn view(cx: &mut Context<Desk>, state: SettingsState<'_>) -> impl gpui::IntoElement {
    let SettingsState {
        drafts,
        from_cli,
        error,
        bots,
        bot_builder,
        section,
        guide,
    } = state;
    let names = drafts
        .iter()
        .map(|draft| draft.name.read(cx).value().trim().to_string())
        .collect::<Vec<_>>();
    let body = match section {
        Section::Agents => agents(cx, drafts, &names, from_cli, error).into_any_element(),
        Section::Bots => bot_builder::view(cx, bots, bot_builder).into_any_element(),
        Section::Style => style_page(cx, guide).into_any_element(),
    };
    div()
        .flex_1()
        .min_h(px(0.))
        .min_w(px(0.))
        .w_full()
        .flex()
        .flex_col()
        .child(section_tabs(cx, section))
        .child(body)
}

fn section_tabs(cx: &mut Context<Desk>, current: Section) -> impl gpui::IntoElement {
    let selected_index = match current {
        Section::Agents => 0,
        Section::Bots => 1,
        Section::Style => 2,
    };
    div()
        .w_full()
        .h(px(36.))
        .min_h(px(36.))
        .max_h(px(36.))
        .px_4()
        .flex()
        .items_center()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(
            TabBar::new("settings-sections")
                .segmented()
                .small()
                .selected_index(selected_index)
                .on_click(cx.listener(|desk, index: &usize, _, cx| {
                    let section = match *index {
                        1 => Section::Bots,
                        2 => Section::Style,
                        _ => Section::Agents,
                    };
                    desk.section = section;
                    if section == Section::Bots {
                        desk.request_bot_catalog();
                        desk.link.bots();
                    }
                    cx.notify();
                }))
                .child(Tab::new().label("Agents"))
                .child(Tab::new().label("Bots"))
                .child(Tab::new().label("Style")),
        )
}

fn style_page(
    cx: &mut Context<Desk>,
    guide: Option<&crate::guide::GuideShowcase>,
) -> impl gpui::IntoElement {
    let content = match guide {
        Some(showcase) => crate::guide::view(cx, showcase).into_any_element(),
        None => div().into_any_element(),
    };
    div()
        .flex_1()
        .min_w(px(0.))
        .min_h(px(0.))
        .h_full()
        .flex()
        .flex_col()
        .child(content)
}

fn agents(
    cx: &mut Context<Desk>,
    drafts: &[AgentDraft],
    names: &[String],
    from_cli: bool,
    error: &str,
) -> impl gpui::IntoElement {
    let mut body = div()
        .id("settings-agents")
        .flex_1()
        .min_w(px(0.))
        .h_full()
        .overflow_y_scroll()
        .p_4()
        .flex()
        .flex_col()
        .gap_4()
        .child(
            div()
                .text_sm()
                .font_semibold()
                .text_color(cx.theme().foreground)
                .child("Agents"),
        )
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(
                    "Each row is one program and its arguments. The page does not store API keys.",
                ),
        )
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("A missing claude-agent-acp or codex-acp is installed with npm."),
        )
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(
                    "Claude Code runs claude-agent-acp. Log in with that CLI before the first prompt.",
                ),
        )
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("Codex runs codex-acp. Log in with Codex before the first prompt."),
        )
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("Cursor runs agent acp. Log in with agent login before the first prompt."),
        );
    if from_cli {
        body = body.child(Alert::warning(
            "settings-cli-warning",
            "This list comes from --agent. Stop mancerd and start it without --agent.",
        ));
    }
    if !error.is_empty() {
        body = body.child(Alert::error("settings-error", error.to_string()));
    }
    let mut rows = div().flex().flex_col().gap_2();
    for (index, draft) in drafts.iter().enumerate() {
        rows = rows.child(agent_row(cx, index, draft, from_cli));
    }
    body = body.child(rows);
    if !from_cli {
        body = body.child(preset_row(cx, names));
        body = body.child(
            div().child(
                Button::new("save-agents")
                    .label("Save")
                    .primary()
                    .on_click(cx.listener(|desk, _, _, cx| {
                        desk.save_agents(cx);
                        cx.notify();
                    })),
            ),
        );
    }
    body
}

fn preset_row(cx: &mut Context<Desk>, names: &[String]) -> impl gpui::IntoElement {
    let mut row = div().flex().flex_wrap().items_center().gap_2();
    for (id, label, name, program, args) in PRESETS {
        if names.iter().any(|current| current == name) {
            continue;
        }
        let name = (*name).to_string();
        let program = (*program).to_string();
        let args = args
            .iter()
            .map(|arg| (*arg).to_string())
            .collect::<Vec<_>>();
        row = row.child(
            Button::new(*id)
                .label(*label)
                .small()
                .outline()
                .on_click(cx.listener(move |desk, _, window, cx| {
                    let words = args.iter().map(String::as_str).collect::<Vec<_>>();
                    desk.add_preset(&name, &program, &words, window, cx);
                    cx.notify();
                })),
        );
    }
    row = row.child(
        Button::new("add-agent")
            .label("Add agent")
            .icon(IconName::Plus)
            .small()
            .ghost()
            .on_click(cx.listener(|desk, _, window, cx| {
                desk.add_agent(window, cx);
                cx.notify();
            })),
    );
    row
}

fn agent_row(
    cx: &mut Context<Desk>,
    index: usize,
    draft: &AgentDraft,
    from_cli: bool,
) -> impl gpui::IntoElement {
    let mut line = div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .items_center()
        .gap_2()
        .child(field_slot(draft.name.clone()))
        .child(field_slot(draft.program.clone()));
    for (arg_index, field) in draft.args.iter().enumerate() {
        line = line.child(field_slot(field.clone()));
        if !from_cli {
            let row = index;
            line = line.child(
                Button::new(SharedString::from(format!("drop-arg-{index}-{arg_index}")))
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
    if !draft.state.is_empty() {
        line = line.child(
            div()
                .flex_none()
                .max_w(px(88.))
                .truncate()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(draft.state.clone()),
        );
    }
    if !from_cli {
        let row = index;
        line = line
            .child(
                Button::new(SharedString::from(format!("add-arg-{index}")))
                    .icon(IconName::Plus)
                    .xsmall()
                    .ghost()
                    .on_click(cx.listener(move |desk, _, window, cx| {
                        desk.add_argument(row, window, cx);
                        cx.notify();
                    })),
            )
            .child(
                Button::new(SharedString::from(format!("drop-agent-{index}")))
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
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap_1()
        .child(line);
    if !draft.error.is_empty() {
        block = block.child(Alert::error(
            SharedString::from(format!("agent-error-{index}")),
            draft.error.clone(),
        ));
    }
    block
}

fn field_slot(field: Entity<InputState>) -> gpui::Div {
    crate::clipboard::primary_input(field.clone(), Input::new(&field).small())
        .flex_1()
        .min_w(px(0.))
}

impl Desk {
    pub(super) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pane = Pane::Settings;
        self.settings_error.clear();
        self.expect_roster = true;
        if !self.roster.is_empty() {
            let roster = self.roster.clone();
            self.fill_drafts(&roster, window, cx);
        }
        self.link.config_get();
        self.link.bots();
        cx.emit(DeskEvent::OpenSettings);
    }

    pub(super) fn show_agents(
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
                cx.emit(DeskEvent::NotifySuccess("Agents saved.".into()));
            }
        }
    }

    pub(super) fn fill_drafts(
        &mut self,
        agents: &[AgentConfig],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut drafts = Vec::new();
        for agent in agents {
            let program = agent.argv.first().map(String::as_str).unwrap_or("");
            let args = agent
                .argv
                .iter()
                .skip(1)
                .map(String::as_str)
                .collect::<Vec<_>>();
            drafts.push(self.make_draft(
                &agent.name,
                program,
                args,
                &agent.state,
                &agent.error,
                window,
                cx,
            ));
        }
        self.drafts = drafts;
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn make_draft<'a>(
        &mut self,
        name: &str,
        program: &str,
        args: impl IntoIterator<Item = &'a str>,
        state: &str,
        error: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AgentDraft {
        let name_val = name.to_string();
        let program_val = program.to_string();
        let name_state = cx.new(|cx| InputState::new(window, cx).placeholder("name"));
        name_state.update(cx, |s, cx| s.set_value(name_val, window, cx));

        let program_state = cx.new(|cx| InputState::new(window, cx).placeholder("program"));
        program_state.update(cx, |s, cx| s.set_value(program_val, window, cx));

        let mut arg_states = Vec::new();
        for arg in args {
            let val = arg.to_string();
            let field = cx.new(|cx| InputState::new(window, cx).placeholder("argument"));
            field.update(cx, |s, cx| s.set_value(val, window, cx));
            arg_states.push(field);
        }
        self.draft_seq = self.draft_seq.saturating_add(1);
        AgentDraft {
            name: name_state,
            program: program_state,
            args: arg_states,
            state: state.to_string(),
            error: error.to_string(),
        }
    }

    pub(super) fn add_preset(
        &mut self,
        name: &str,
        program: &str,
        args: &[&str],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings_from_cli || self.drafts.len() >= MAX_AGENTS {
            return;
        }
        if self
            .drafts
            .iter()
            .any(|draft| draft.name.read(cx).value().trim() == name)
        {
            return;
        }
        let draft = self.make_draft(name, program, args.iter().copied(), "", "", window, cx);
        self.drafts.push(draft);
    }

    pub(super) fn add_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_from_cli || self.drafts.len() >= MAX_AGENTS {
            self.settings_error = "too many agents".to_string();
            return;
        }
        let draft = self.make_draft("", "", std::iter::empty(), "", "", window, cx);
        self.drafts.push(draft);
    }

    pub(super) fn remove_draft(&mut self, index: usize) {
        if self.settings_from_cli {
            return;
        }
        if index < self.drafts.len() {
            self.drafts.remove(index);
        }
    }

    pub(super) fn add_argument(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let full = self
            .drafts
            .get(index)
            .is_some_and(|draft| draft.args.len() + 1 >= MAX_AGENT_ARGS);
        if full {
            self.settings_error = "too many arguments".to_string();
            return;
        }
        if self.drafts.get(index).is_none() {
            return;
        }
        let field = cx.new(|cx| InputState::new(window, cx).placeholder("argument"));
        if let Some(draft) = self.drafts.get_mut(index) {
            draft.args.push(field);
        }
    }

    pub(super) fn remove_argument(&mut self, index: usize, arg: usize) {
        let Some(draft) = self.drafts.get_mut(index) else {
            return;
        };
        if arg < draft.args.len() {
            draft.args.remove(arg);
        }
    }

    pub(super) fn save_agents(&mut self, cx: &mut Context<Self>) {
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
                cx.emit(DeskEvent::NotifyError(message.into()));
            }
        }
    }
}

pub(super) fn collect_agents(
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
