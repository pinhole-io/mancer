//! Settings pane. Agents, Bots, and Style tabs.

use gpui::{Context, Entity, MouseButton, SharedString, div, prelude::*, px};
use mancer_protocol::{
    AgentConfig, BotSummary, MAX_AGENT_ARGS, MAX_AGENTS, valid_agent_name, valid_agent_word,
};

use crate::composer::Composer;
use crate::style::{self, Tone};

use super::bot_builder::{self, BotBuilderPane};
use super::{Desk, Menu};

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
    pub name: Entity<Composer>,
    pub program: Entity<Composer>,
    pub args: Vec<Entity<Composer>>,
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
    pub(super) role_focused: bool,
    pub(super) section: Section,
    pub(super) menu_search: Entity<Composer>,
    pub(super) menu_query: &'a str,
}

/// The settings page. The left list is the section. The right area is the active tab.
pub(super) fn view(cx: &mut Context<Desk>, state: SettingsState<'_>) -> impl gpui::IntoElement {
    let SettingsState {
        drafts,
        from_cli,
        error,
        bots,
        bot_builder,
        role_focused,
        section,
        menu_search,
        menu_query,
    } = state;
    let names = drafts
        .iter()
        .map(|draft| draft.name.read(cx).text().trim().to_string())
        .collect::<Vec<_>>();
    let body = match section {
        Section::Agents => agents(cx, drafts, &names, from_cli, error).into_any_element(),
        Section::Bots => {
            bot_builder::view(cx, bots, bot_builder, role_focused, menu_search, menu_query)
                .into_any_element()
        }
        Section::Style => style_page().into_any_element(),
    };
    div()
        .flex_1()
        .min_h(px(0.))
        .min_w(px(0.))
        .w_full()
        .flex()
        .flex_row()
        .child(sections(cx, section))
        .child(body)
}

fn sections(cx: &mut Context<Desk>, current: Section) -> impl gpui::IntoElement {
    div()
        .w(px(160.))
        .flex_shrink_0()
        .h_full()
        .border_r_1()
        .border_color(style::border())
        .p_2()
        .flex()
        .flex_col()
        .gap_1()
        .child(section_row(
            cx,
            "section-agents",
            "Agents",
            Section::Agents,
            current,
        ))
        .child(section_row(
            cx,
            "section-bots",
            "Bots",
            Section::Bots,
            current,
        ))
        .child(section_row(
            cx,
            "section-style",
            "Style",
            Section::Style,
            current,
        ))
}

fn section_row(
    cx: &mut Context<Desk>,
    id: &'static str,
    label: &'static str,
    section: Section,
    current: Section,
) -> impl gpui::IntoElement {
    let on = section == current;
    let mut row = div()
        .id(id)
        .w_full()
        .px_2()
        .py_1()
        .rounded(px(6.))
        .text_sm()
        .cursor_pointer()
        .child(style::line_ink(label));
    if on {
        row = row.bg(style::selected()).text_color(style::text());
    } else {
        row = row
            .text_color(style::muted())
            .hover(|mark| mark.bg(style::row_hover()).text_color(style::text()))
            .active(|mark| mark.bg(style::row_pressed()).text_color(style::text()));
    }
    row.on_mouse_down(
        MouseButton::Left,
        cx.listener(move |desk, _, _, cx| {
            desk.section = section;
            desk.bot_builder.menu = super::bot_builder::BotMenu::Closed;
            if section == Section::Bots {
                desk.request_bot_catalog();
                desk.link.bots();
            }
            cx.notify();
        }),
    )
}

fn style_page() -> impl gpui::IntoElement {
    div()
        .flex_1()
        .min_w(px(0.))
        .min_h(px(0.))
        .h_full()
        .flex()
        .flex_col()
        .child(crate::guide::view())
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
        .child(style::title("Agents"))
        .child(style::meta(
            "Each row is one program and its arguments. The page does not store API keys.",
        ))
        .child(style::meta(
            "A missing claude-agent-acp or codex-acp is installed with npm.",
        ))
        .child(style::meta(
            "Claude Code runs claude-agent-acp. Log in with that CLI before the first prompt.",
        ))
        .child(style::meta(
            "Codex runs codex-acp. Log in with Codex before the first prompt.",
        ))
        .child(style::meta(
            "Cursor runs agent acp. Log in with agent login before the first prompt.",
        ));
    if from_cli {
        body = body.child(style::alarm(
            "This list comes from --agent. Stop mancerd and start it without --agent.",
        ));
    }
    if !error.is_empty() {
        body = body.child(style::alarm(error.to_string()));
    }
    let mut rows = div().flex().flex_col().gap_2();
    for (index, draft) in drafts.iter().enumerate() {
        rows = rows.child(agent_row(cx, index, draft, from_cli));
    }
    body = body.child(rows);
    if !from_cli {
        body = body.child(preset_row(cx, names));
        body = body.child(style::button(
            "save-agents",
            "Save",
            Tone::Primary,
            cx.listener(|desk, _, _, cx| {
                desk.save_agents(cx);
                cx.notify();
            }),
        ));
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
        row = row.child(style::button(
            *id,
            *label,
            Tone::Ghost,
            cx.listener(move |desk, _, _, cx| {
                let words = args.iter().map(String::as_str).collect::<Vec<_>>();
                desk.add_preset(&name, &program, &words, cx);
                cx.notify();
            }),
        ));
    }
    row = row.child(style::button(
        "add-agent",
        "Add agent",
        Tone::Ghost,
        cx.listener(|desk, _, _, cx| {
            desk.add_agent(cx);
            cx.notify();
        }),
    ));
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
            line = line.child(style::mark_button(
                SharedString::from(format!("drop-arg-{index}-{arg_index}")),
                "−",
                false,
                cx.listener(move |desk, _, _, cx| {
                    desk.remove_argument(row, arg_index);
                    cx.notify();
                }),
            ));
        }
    }
    if !draft.state.is_empty() {
        line = line.child(
            style::meta(draft.state.clone())
                .flex_none()
                .max_w(px(88.))
                .truncate(),
        );
    }
    if !from_cli {
        let row = index;
        line = line
            .child(style::mark_button(
                SharedString::from(format!("add-arg-{index}")),
                "+",
                false,
                cx.listener(move |desk, _, _, cx| {
                    desk.add_argument(row, cx);
                    cx.notify();
                }),
            ))
            .child(style::mark_button(
                SharedString::from(format!("drop-agent-{index}")),
                "×",
                true,
                cx.listener(move |desk, _, _, cx| {
                    desk.remove_draft(row);
                    cx.notify();
                }),
            ));
    }
    let mut block = div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap_1()
        .child(line);
    if !draft.error.is_empty() {
        block = block.child(style::alarm(draft.error.clone()));
    }
    block
}

fn field_slot(field: Entity<Composer>) -> gpui::Div {
    div().flex_1().min_w(px(0.)).child(field)
}

impl Desk {
    pub(super) fn open_settings(&mut self, cx: &mut Context<Self>) {
        self.pane = Pane::Settings;
        self.menu = Menu::Closed;
        self.settings_error.clear();
        self.expect_roster = true;
        if !self.roster.is_empty() {
            self.fill_drafts(&self.roster.clone(), cx);
        }
        self.link.config_get();
        self.link.bots();
    }

    pub(super) fn show_agents(
        &mut self,
        section: mancer_protocol::AgentSection,
        cx: &mut Context<Self>,
    ) {
        let refresh = self.expect_roster || self.settings_error == "agents are updating";
        self.roster = section.agents.clone();
        self.settings_from_cli = section.from_cli;
        if refresh {
            self.fill_drafts(&section.agents, cx);
            self.expect_roster = false;
            self.settings_error.clear();
        }
    }

    pub(super) fn fill_drafts(&mut self, agents: &[AgentConfig], cx: &mut Context<Self>) {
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
                cx,
            ));
        }
        self.drafts = drafts;
    }

    pub(super) fn make_draft<'a>(
        &mut self,
        name: &str,
        program: &str,
        args: impl IntoIterator<Item = &'a str>,
        state: &str,
        error: &str,
        cx: &mut Context<Self>,
    ) -> AgentDraft {
        let mut draft = AgentDraft {
            name: cx.new(|cx| Composer::line("name", cx)),
            program: cx.new(|cx| Composer::line("program", cx)),
            args: Vec::new(),
            state: state.to_string(),
            error: error.to_string(),
        };
        fill_field(&draft.name, name.to_string(), cx);
        fill_field(&draft.program, program.to_string(), cx);
        for arg in args {
            let field = cx.new(|cx| Composer::line("argument", cx));
            fill_field(&field, arg.to_string(), cx);
            draft.args.push(field);
        }
        self.draft_seq = self.draft_seq.saturating_add(1);
        draft
    }

    pub(super) fn add_preset(
        &mut self,
        name: &str,
        program: &str,
        args: &[&str],
        cx: &mut Context<Self>,
    ) {
        if self.settings_from_cli || self.drafts.len() >= MAX_AGENTS {
            return;
        }
        if self
            .drafts
            .iter()
            .any(|draft| draft.name.read(cx).text().trim() == name)
        {
            return;
        }
        let draft = self.make_draft(name, program, args.iter().copied(), "", "", cx);
        self.drafts.push(draft);
    }

    pub(super) fn add_agent(&mut self, cx: &mut Context<Self>) {
        if self.settings_from_cli || self.drafts.len() >= MAX_AGENTS {
            self.settings_error = "too many agents".to_string();
            return;
        }
        let draft = self.make_draft("", "", std::iter::empty(), "", "", cx);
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

    pub(super) fn add_argument(&mut self, index: usize, cx: &mut Context<Self>) {
        let full = self
            .drafts
            .get(index)
            .is_some_and(|draft| draft.args.len() + 1 >= MAX_AGENT_ARGS);
        if full {
            self.settings_error = "too many arguments".to_string();
            return;
        }
        let Some(draft) = self.drafts.get_mut(index) else {
            return;
        };
        draft.args.push(cx.new(|cx| Composer::line("argument", cx)));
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
                self.link.config_set(agents);
            }
            Err(message) => self.settings_error = message,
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
        let name = draft.name.read(cx).text().trim().to_string();
        if !valid_agent_name(&name) {
            return Err("invalid agent name".to_string());
        }
        if seen.iter().any(|current: &String| current == &name) {
            return Err("duplicate agent name".to_string());
        }
        seen.push(name.clone());
        let program = draft.program.read(cx).text().trim().to_string();
        if !valid_agent_word(&program) {
            return Err("invalid argument".to_string());
        }
        let mut argv = vec![program];
        for field in &draft.args {
            let word = field.read(cx).text().trim().to_string();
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

pub(super) fn fill_field(field: &Entity<Composer>, text: String, cx: &mut Context<Desk>) {
    field.update(cx, |composer, cx| {
        let cursor = text.len();
        composer.apply_text(text, cursor, cx);
    });
}
