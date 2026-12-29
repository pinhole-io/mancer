use super::*;
use mancer_protocol::{BotConfig, BotId, BotPresence, BotVmMode};

#[test]
fn a_clock_schedule_keeps_the_picked_time() -> Result<(), String> {
    let clock = clock_from("weekdays 08:15");
    if clock.kind != JobKind::Weekdays || clock.hour != 8 || clock.minute != 15 {
        return Err("weekdays did not keep 08:15".to_string());
    }
    let form = JobForm {
        previous: String::new(),
        kind: clock.kind,
        hour: clock.hour,
        minute: clock.minute,
        every: clock.every,
        rate: "1m".to_string(),
        catch_up: "once".to_string(),
        overlap: "skip".to_string(),
        agent: "chief".to_string(),
        worktree: true,
    };
    let text = when_text(&form);
    if text != "weekdays 08:15" {
        return Err(format!("when was {text}"));
    }
    let every = clock_from("every 900s");
    if every.kind != JobKind::Every || every.every != "900s" {
        return Err("every did not keep 900s".to_string());
    }
    Ok(())
}

#[test]
fn job_target_choices_include_mine_chief_agents_and_bots() -> Result<(), String> {
    let agents = vec![AgentConfig {
        name: "harn".to_string(),
        argv: vec!["harn".to_string()],
        state: "running".to_string(),
        error: String::new(),
    }];
    let bots = vec![BotSummary {
        config: BotConfig {
            id: BotId::new("triage").map_err(|err| err.to_string())?,
            name: "Triage".to_string(),
            role_prompt: String::new(),
            vm_mode: BotVmMode::Coding,
            model: String::new(),
            thinking: String::new(),
            profile_id: None,
            credential_aliases: Vec::new(),
            project: None,
        },
        presence: BotPresence::Idle,
    }];
    let choices = job_target_choices(&agents, &bots);
    let values: Vec<&str> = choices.iter().map(|(value, _)| value.as_str()).collect();
    assert_eq!(values, vec!["mine", "chief", "harn", "bot:triage"]);
    for (value, _) in &choices {
        assert!(valid_job_target(value), "{value} failed valid_job_target");
    }
    Ok(())
}
