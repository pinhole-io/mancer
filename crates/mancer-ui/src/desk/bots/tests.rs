use super::*;
use mancer_protocol::{BotConfig, ToolKind};

fn sample_bot(id: &str, mode: BotVmMode, presence: BotPresence) -> Result<BotSummary, String> {
    let bot_id = BotId::new(id).map_err(|err| err.to_string())?;
    Ok(BotSummary {
        config: BotConfig {
            id: bot_id,
            name: "QA".to_string(),
            role_prompt: "Test".to_string(),
            vm_mode: mode,
            model: String::new(),
            thinking: String::new(),
            profile_id: None,
            credential_aliases: Vec::new(),
            project: None,
        },
        presence,
    })
}

#[test]
fn vm_mode_badges_and_presence_labels_cover_every_variant() -> Result<(), String> {
    assert_eq!(vm_mode_badge(BotVmMode::Coding), "code");
    assert_eq!(vm_mode_badge(BotVmMode::Browser), "browser");
    assert_eq!(vm_mode_badge(BotVmMode::Hybrid), "hybrid");

    let states = [
        (BotPresence::Idle, "idle"),
        (BotPresence::BootingVm, "booting"),
        (BotPresence::Working, "working"),
        (BotPresence::WaitingApproval, "approval"),
        (
            BotPresence::HumanTakeover {
                view_url: "http://127.0.0.1:9000".to_string(),
                reason: "captcha".to_string(),
            },
            "takeover",
        ),
        (
            BotPresence::Sleeping {
                wake_unix: 100,
                note: "cooldown".to_string(),
            },
            "sleeping",
        ),
        (
            BotPresence::Failed {
                error: "boom".to_string(),
            },
            "failed",
        ),
    ];
    for (presence, expected) in states {
        assert_eq!(presence_short(&presence), expected);
        assert!(!presence_detail(&presence).is_empty());
    }
    Ok(())
}

#[test]
fn allow_always_is_hidden_when_requires_human_is_set() -> Result<(), String> {
    let id = RequestId::new("req-human").map_err(|err| err.to_string())?;
    let mut req = PermissionRequest {
        id,
        source: RequestSource::Chief {
            thread_id: "main".to_string(),
        },
        kind: ToolKind::Execute,
        title: "Publish release".to_string(),
        command: None,
        path: None,
        project: None,
        resource: None,
        input: String::new(),
        expires_unix: None,
        requires_human: true,
    };
    assert!(!approval_allows_always(&req));
    req.requires_human = false;
    assert!(approval_allows_always(&req));
    Ok(())
}

#[test]
fn bot_attention_tracks_approvals_and_takeovers() -> Result<(), String> {
    let bot = sample_bot("qa-bot", BotVmMode::Browser, BotPresence::Idle)?;
    let mut approvals = BTreeMap::new();
    let mut takeovers = BTreeMap::new();
    assert!(!bot_needs_attention(&bot, &approvals, &takeovers));

    let req_id = RequestId::new("r-1").map_err(|err| err.to_string())?;
    approvals.insert(
        ApprovalKey(req_id.clone()),
        PermissionRequest {
            id: req_id,
            source: RequestSource::Bot {
                bot_id: bot.config.id.clone(),
                thread_id: "t-1".to_string(),
            },
            kind: ToolKind::Fetch,
            title: "Fetch staging".to_string(),
            command: None,
            path: None,
            project: None,
            resource: None,
            input: String::new(),
            expires_unix: None,
            requires_human: false,
        },
    );
    assert!(bot_needs_attention(&bot, &approvals, &takeovers));
    approvals.clear();

    takeovers.insert(
        bot.config.id.clone(),
        TakeoverState {
            bot_id: bot.config.id.clone(),
            thread_id: Some("t-1".to_string()),
            reason: "2FA".to_string(),
            view_url: "http://127.0.0.1:42000/view".to_string(),
            ws_url: None,
        },
    );
    assert!(bot_needs_attention(&bot, &approvals, &takeovers));
    assert_eq!(
        active_bot_view_url(&bot.config.id, Some(&bot), &takeovers, &BTreeMap::new()).as_deref(),
        Some("http://127.0.0.1:42000/view")
    );
    Ok(())
}

#[test]
fn rail_open_target_resumes_running_or_main_chat() -> Result<(), String> {
    let bot_id = BotId::new("hello-world").map_err(|err| err.to_string())?;
    let mut runs = HashMap::new();
    assert_eq!(
        resolve_bot_open_target(&bot_id, &runs),
        OpenTarget::Bot {
            bot_id: bot_id.clone(),
            thread_id: Some("main".to_string())
        }
    );

    runs.insert(
        TurnSource::Bot {
            bot_id: bot_id.clone(),
            thread_id: "job-7".to_string(),
        },
        ActiveRun {
            title: "Running".to_string(),
            lines: Vec::new(),
            tools: super::super::transcript::ToolFace::new(),
            held: String::new(),
            tool_open: None,
            open_tool: None,
            agent_open: None,
            parked: false,
            seeded_from_history: true,
            received_chunk: false,
        },
    );
    assert_eq!(
        resolve_bot_open_target(&bot_id, &runs),
        OpenTarget::Bot {
            bot_id,
            thread_id: Some("job-7".to_string())
        }
    );
    Ok(())
}
