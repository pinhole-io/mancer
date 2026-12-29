use super::*;

#[test]
fn model_choices_keep_default_and_filter() {
    let models = vec![
        "openai:gpt-6-luna".to_string(),
        "anthropic:opus".to_string(),
    ];
    let all = filtered_model_choices(&models, "", "");
    assert_eq!(all[0], (String::new(), "Default".to_string()));
    assert_eq!(all.len(), 3);

    let saved = filtered_model_choices(&models, "claude-sonnet-4-6", "");
    assert_eq!(saved[1].0, "claude-sonnet-4-6");

    let filtered = filtered_model_choices(&models, "", "opus");
    assert_eq!(
        filtered,
        vec![("anthropic:opus".to_string(), "anthropic:opus".to_string())]
    );
}

#[test]
fn thinking_choices_use_published_levels_only() {
    let rows = thinking_choices(&["low".to_string(), "high".to_string()], "max");
    assert_eq!(rows[0].1, "Default");
    assert!(rows.iter().all(|(value, _)| value != "max"));
    assert!(rows.iter().any(|(value, _)| value == "high"));
}

#[test]
fn credential_aliases_split_trim_and_deduplicate() {
    let parsed = parse_credential_aliases(" github, linear , , github, slack ");
    assert_eq!(
        parsed,
        vec![
            "github".to_string(),
            "linear".to_string(),
            "slack".to_string()
        ]
    );
    assert_eq!(format_credential_aliases(&parsed), "github, linear, slack");
    assert!(parse_credential_aliases(" ,  ").is_empty());
}

#[test]
fn bot_draft_validates_id_and_optional_fields() -> Result<(), String> {
    let valid = validate_bot_draft(RawBotDraft {
        id: " qa-runner ",
        name: " QA Runner ",
        role_prompt: " Verify login flow ",
        vm_mode: BotVmMode::Hybrid,
        model: " gpt-5 ",
        thinking: " medium ",
        profile_id: " chrome-dev ",
        credential_aliases: "github, staging",
        project: " /tmp/workspace ",
    })?;
    assert_eq!(valid.id.as_str(), "qa-runner");
    assert_eq!(valid.name, "QA Runner");
    assert_eq!(valid.vm_mode, BotVmMode::Hybrid);
    assert_eq!(valid.profile_id.as_deref(), Some("chrome-dev"));
    assert_eq!(valid.credential_aliases, vec!["github", "staging"]);
    assert_eq!(valid.project.as_deref(), Some("/tmp/workspace"));

    let minimal = validate_bot_draft(RawBotDraft {
        id: "browser-1",
        name: "",
        role_prompt: "",
        vm_mode: BotVmMode::Browser,
        model: "",
        thinking: "",
        profile_id: "   ",
        credential_aliases: "",
        project: "",
    })?;
    assert_eq!(minimal.name, "browser-1");
    assert!(minimal.profile_id.is_none());
    assert!(minimal.project.is_none());
    assert!(minimal.credential_aliases.is_empty());

    assert!(
        validate_bot_draft(RawBotDraft {
            id: "chief",
            name: "Chief",
            role_prompt: "",
            vm_mode: BotVmMode::Coding,
            model: "",
            thinking: "",
            profile_id: "",
            credential_aliases: "",
            project: "",
        })
        .is_err()
    );
    assert!(
        validate_bot_draft(RawBotDraft {
            id: "qa-1",
            name: "QA",
            role_prompt: "",
            vm_mode: BotVmMode::Coding,
            model: "",
            thinking: "",
            profile_id: "",
            credential_aliases: "",
            project: "relative/path",
        })
        .is_err()
    );
    Ok(())
}
