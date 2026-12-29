use super::*;
use agent_client_protocol::v1::schema::{
    SessionConfigOption, SessionConfigOptionCategory, SessionConfigSelectOption,
};

#[test]
fn a_model_option_fills_the_picker() {
    let options = vec![
        SessionConfigOption::select(
            "model",
            "Model",
            "openai:gpt-6-luna",
            vec![
                SessionConfigSelectOption::new("openai:gpt-6-luna", "luna"),
                SessionConfigSelectOption::new("openai:gpt-6-terra", "terra"),
            ],
        ),
        SessionConfigOption::select(
            "thinking",
            "Thinking",
            "low",
            vec![
                SessionConfigSelectOption::new("none", "none"),
                SessionConfigSelectOption::new("low", "low"),
            ],
        ),
    ];
    let picked = picker(&options);
    assert_eq!(picked.model, "openai:gpt-6-luna");
    assert_eq!(picked.models.len(), 2);
    assert_eq!(picked.thinking, "low");
    assert_eq!(picked.thinking_id, "thinking");
    assert_eq!(picked.levels, vec!["none".to_string(), "low".to_string()]);
}

#[test]
fn thought_level_and_reasoning_effort_fill_the_thinking_chip() {
    let claude = picker(&[SessionConfigOption::select(
        "thought_level",
        "Effort",
        "medium",
        vec![
            SessionConfigSelectOption::new("low", "low"),
            SessionConfigSelectOption::new("medium", "medium"),
        ],
    )]);
    assert_eq!(claude.thinking, "medium");
    assert_eq!(claude.thinking_id, "thought_level");
    assert_eq!(claude.levels, vec!["low".to_string(), "medium".to_string()]);
    let codex = picker(&[SessionConfigOption::select(
        "reasoning_effort",
        "Reasoning",
        "high",
        vec![SessionConfigSelectOption::new("high", "high")],
    )]);
    assert_eq!(codex.thinking, "high");
    assert_eq!(codex.thinking_id, "reasoning_effort");
    assert_eq!(codex.levels, vec!["high".to_string()]);
}

#[test]
fn claude_effort_is_the_reasoning_list() {
    let mut model = SessionConfigOption::select(
        "model",
        "Model",
        "default",
        vec![
            SessionConfigSelectOption::new("default", "Default"),
            SessionConfigSelectOption::new("opus", "Opus"),
        ],
    );
    model.category = Some(SessionConfigOptionCategory::Model);
    let mut effort = SessionConfigOption::select(
        "effort",
        "Effort",
        "high",
        vec![
            SessionConfigSelectOption::new("default", "Default"),
            SessionConfigSelectOption::new("low", "Low"),
            SessionConfigSelectOption::new("high", "High"),
        ],
    );
    effort.category = Some(SessionConfigOptionCategory::ThoughtLevel);
    let picked = picker(&[model, effort]);
    assert_eq!(picked.model, "default");
    assert_eq!(picked.model_id, "model");
    assert_eq!(
        picked.models,
        vec!["default".to_string(), "opus".to_string()]
    );
    assert_eq!(picked.thinking, "high");
    assert_eq!(picked.thinking_id, "effort");
    assert_eq!(picked.levels.len(), 3);
}

fn mode_option(current: &str, values: &[&str]) -> SessionConfigOption {
    let mut option = SessionConfigOption::select(
        "mode",
        "Mode",
        current.to_string(),
        values
            .iter()
            .map(|value| SessionConfigSelectOption::new(value.to_string(), value.to_string()))
            .collect::<Vec<_>>(),
    );
    option.category = Some(SessionConfigOptionCategory::Mode);
    option
}

#[test]
fn claude_auto_mode_asks_the_client() {
    let pin = mode_pin(&[mode_option(
        "auto",
        &["default", "acceptEdits", "plan", "auto"],
    )]);
    assert_eq!(
        pin,
        Some(ModePin {
            id: "mode".to_string(),
            value: "default".to_string(),
        })
    );
    assert_eq!(
        mode_pin(&[mode_option(
            "bypassPermissions",
            &["default", "bypassPermissions"]
        )])
        .map(|pin| pin.value),
        Some("default".to_string())
    );
    assert_eq!(
        mode_pin(&[mode_option("dontAsk", &["default", "dontAsk"])]).map(|pin| pin.value),
        Some("default".to_string())
    );
    let by_id = SessionConfigOption::select(
        "mode",
        "Mode",
        "auto",
        vec![
            SessionConfigSelectOption::new("default", "Manual"),
            SessionConfigSelectOption::new("auto", "Auto"),
        ],
    );
    assert_eq!(
        mode_pin(&[by_id]).map(|pin| pin.value),
        Some("default".to_string())
    );
}

#[test]
fn codex_agent_mode_asks_the_client() {
    let pin = mode_pin(&[mode_option(
        "agent",
        &["read-only", "workspace-write", "agent", "agent-full-access"],
    )]);
    assert_eq!(
        pin.map(|pin| pin.value),
        Some("workspace-write".to_string())
    );
    let full = mode_pin(&[mode_option(
        "agent-full-access",
        &["workspace-write", "agent-full-access"],
    )]);
    assert_eq!(
        full.map(|pin| pin.value),
        Some("workspace-write".to_string())
    );
}

#[test]
fn manual_and_plan_modes_stay() {
    assert_eq!(
        mode_pin(&[mode_option(
            "acceptEdits",
            &["default", "acceptEdits", "plan"]
        )]),
        None
    );
    assert_eq!(
        mode_pin(&[mode_option("plan", &["default", "acceptEdits", "plan"])]),
        None
    );
    assert_eq!(
        mode_pin(&[mode_option("default", &["default", "auto"])]),
        None
    );
    assert_eq!(
        mode_pin(&[mode_option(
            "workspace-write",
            &["workspace-write", "agent"]
        )]),
        None
    );
}

#[test]
fn a_mode_without_the_ask_value_stays() {
    assert_eq!(mode_pin(&[mode_option("auto", &["auto", "plan"])]), None);
    assert_eq!(
        mode_pin(&[mode_option("agent", &["agent", "plan", "ask"])]),
        None
    );
}

#[test]
fn chunks_of_one_reply_join() {
    let updates = vec![
        AgentUpdate::text(UpdateKind::User, "hi".to_string()),
        AgentUpdate::text(UpdateKind::Assistant, "hel".to_string()),
        AgentUpdate::text(UpdateKind::Assistant, "lo".to_string()),
    ];
    let lines = lines_from(&updates);
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[1].text, "hello");
}

fn prompted(body: &str, typed: &str) -> String {
    format!("{MEMORY_OPEN}\n{body}\n{MEMORY_CLOSE}\n\n{typed}")
}

#[test]
fn a_reloaded_user_line_keeps_the_typed_text() {
    let lines = lines_from(&[
        AgentUpdate::text(
            UpdateKind::User,
            prompted(
                "### Porque memory (retrieved)\nNick",
                "Whats my name?\nstill here",
            ),
        ),
        AgentUpdate::text(UpdateKind::Assistant, "Nick".to_string()),
    ]);
    let opened = opened_from(
        "t",
        "",
        "",
        &[],
        "",
        OpenedState {
            lines,
            ..Default::default()
        },
    );
    assert_eq!(opened.lines[0].role, "user");
    assert_eq!(opened.lines[0].text, "Whats my name?\nstill here");
    assert_eq!(opened.lines[1].text, "Nick");
    assert_eq!(opened.preview, "Whats my name?");
}

#[test]
fn each_user_turn_drops_its_own_block() {
    let lines = lines_from(&[
        AgentUpdate::text(UpdateKind::User, prompted("A", "first")),
        AgentUpdate::text(UpdateKind::Assistant, "reply".to_string()),
        AgentUpdate::text(UpdateKind::User, prompted("B", "second")),
    ]);
    assert_eq!(lines[0].text, "first");
    assert_eq!(lines[1].text, "reply");
    assert_eq!(lines[2].text, "second");
}

#[test]
fn a_user_line_without_a_closer_stays() {
    let text = format!("{MEMORY_OPEN}\nNick\nWhats my name?");
    let lines = lines_from(&[AgentUpdate::text(UpdateKind::User, text.clone())]);
    assert_eq!(lines[0].text, text);
}

#[test]
fn a_sentinel_later_in_the_question_stays() {
    let text = format!("see {MEMORY_OPEN} later");
    let lines = lines_from(&[AgentUpdate::text(UpdateKind::User, text.clone())]);
    assert_eq!(lines[0].text, text);
}

#[test]
fn an_assistant_line_keeps_a_leading_sentinel() {
    let text = prompted("Nick", "quoted");
    let lines = lines_from(&[AgentUpdate::text(UpdateKind::Assistant, text.clone())]);
    assert_eq!(lines[0].text, text);
}

#[test]
fn a_title_drops_the_memory_block() {
    let opened = opened_from(
        "t",
        &prompted("Nick", "Whats my name?"),
        "",
        &[],
        "",
        OpenedState::default(),
    );
    assert_eq!(opened.preview, "Whats my name?");
}

#[test]
fn usage_from_keeps_latest_non_zero_window_and_lines_skip_usage() {
    let updates = vec![
        AgentUpdate::text(UpdateKind::User, "hi".to_string()),
        AgentUpdate::usage(12_000, 200_000),
        AgentUpdate::text(UpdateKind::Assistant, "hello".to_string()),
        AgentUpdate::usage(34_000, 200_000),
    ];
    assert_eq!(
        usage_from(&updates),
        Some(mancer_protocol::ContextUsage {
            used: 34_000,
            size: 200_000,
            prompt: None,
            cached: None,
        })
    );
    let lines = lines_from(&updates);
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0].role, "user");
    assert_eq!(lines[1].role, "assistant");
}
