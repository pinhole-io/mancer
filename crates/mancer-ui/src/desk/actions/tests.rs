use super::*;
use mancer_protocol::{BotConfig, BotPresence, BotVmMode};

fn row(name: &str, state: &str) -> AgentConfig {
    AgentConfig {
        name: name.to_string(),
        argv: vec![name.to_string()],
        state: state.to_string(),
        error: String::new(),
    }
}

fn bot(id: &str, project: Option<&str>) -> Result<BotSummary, String> {
    Ok(BotSummary {
        config: BotConfig {
            id: BotId::new(id).map_err(|err| err.to_string())?,
            name: "QA".to_string(),
            role_prompt: String::new(),
            vm_mode: BotVmMode::Browser,
            model: String::new(),
            thinking: String::new(),
            profile_id: None,
            credential_aliases: Vec::new(),
            project: project.map(str::to_owned),
        },
        presence: BotPresence::Idle,
    })
}

#[test]
fn new_chat_picker_includes_chief_bots_and_agents() -> Result<(), String> {
    let agents = vec![row("harn", "running"), row("claude-code", "failed")];
    let bots = vec![bot("qa-1", None)?];
    let choices = build_new_chat_choices(&agents, &bots);
    assert_eq!(choices[0].menu_label(), "Chief");
    assert_eq!(choices[1].menu_label(), "QA (bot:qa-1)");
    assert_eq!(choices[2].menu_label(), "harn");
    assert_eq!(choices[3].menu_label(), "claude-code");
    Ok(())
}

#[test]
fn folder_resolution_respects_chief_bot_and_agent_defaults() -> Result<(), String> {
    let qa_vm = bot("qa-vm", None)?;
    let qa_host = bot("qa-host", Some("/tmp/bot-proj"))?;
    let bots = vec![qa_vm.clone(), qa_host.clone()];

    assert_eq!(
        resolve_folder_for_open(
            &OpenTarget::Chief { thread_id: None },
            None,
            Some("/tmp/current"),
            Some("/tmp/default"),
            &[],
            &HashMap::new(),
            &bots,
        ),
        None
    );
    assert_eq!(
        resolve_folder_for_open(
            &OpenTarget::Bot {
                bot_id: qa_vm.config.id,
                thread_id: None,
            },
            None,
            Some("/tmp/current"),
            Some("/tmp/default"),
            &[],
            &HashMap::new(),
            &bots,
        ),
        None
    );
    assert_eq!(
        resolve_folder_for_open(
            &OpenTarget::Bot {
                bot_id: qa_host.config.id,
                thread_id: None,
            },
            None,
            None,
            Some("/tmp/default"),
            &[],
            &HashMap::new(),
            &bots,
        )
        .as_deref(),
        Some("/tmp/bot-proj")
    );
    assert_eq!(
        resolve_folder_for_open(
            &OpenTarget::Agent {
                agent: Some("harn".to_string()),
                thread_id: None,
            },
            None,
            None,
            Some("/tmp/default"),
            &[],
            &HashMap::new(),
            &bots,
        )
        .as_deref(),
        Some("/tmp/default")
    );
    Ok(())
}

#[test]
fn target_choice_retargets_empty_threads_and_starts_fresh_on_messages() -> Result<(), String> {
    let current = TurnSource::Agent {
        agent: "claude-code".to_string(),
        thread_id: "c1".to_string(),
    };
    assert_eq!(
        target_choice(
            Some(&current),
            false,
            &OpenTarget::Agent {
                agent: Some("claude-code".to_string()),
                thread_id: None,
            },
        ),
        TargetChoice::Stay
    );
    assert_eq!(
        target_choice(
            Some(&current),
            false,
            &OpenTarget::Chief { thread_id: None },
        ),
        TargetChoice::Retarget {
            retire: Some(current.clone()),
        }
    );
    assert_eq!(
        target_choice(Some(&current), true, &OpenTarget::Chief { thread_id: None },),
        TargetChoice::Fresh
    );
    Ok(())
}

#[test]
fn retry_target_counts_user_rows_and_skips_notes() {
    let lines = vec![
        Entry::User("first ask".to_string()),
        Entry::Note("missing API key".into()),
        Entry::Note("the turn failed".into()),
        Entry::Reply("missing API key".to_string()),
        Entry::User("try again".to_string()),
        Entry::Reply("What would you like me to try again?".to_string()),
        Entry::User("second ask".to_string()),
    ];

    assert_eq!(
        retry_target(&lines, 0),
        Some((0, "first ask".to_string(), 0))
    );
    assert_eq!(retry_target(&lines, 1), None);
    assert_eq!(retry_target(&lines, 2), None);
    assert_eq!(
        retry_target(&lines, 3),
        Some((0, "first ask".to_string(), 0))
    );
    assert_eq!(
        retry_target(&lines, 4),
        Some((4, "try again".to_string(), 1))
    );
    assert_eq!(
        retry_target(&lines, 5),
        Some((4, "try again".to_string(), 1))
    );
    assert_eq!(
        retry_target(&lines, 6),
        Some((6, "second ask".to_string(), 2))
    );
}
