//! Desktop notification policy and text formatting.

use mancer_protocol::{
    BotSummary, PermissionRequest, QuestionRequest, RequestSource, ThreadRow, TurnSource,
};

pub(crate) const MAX_TITLE_CHARS: usize = 80;
pub(crate) const MAX_BODY_CHARS: usize = 160;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum NoticeKind {
    Approval,
    Question,
    Takeover,
    Finished,
    Failed,
}

impl NoticeKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Approval => "approval",
            Self::Question => "question",
            Self::Takeover => "takeover",
            Self::Finished => "finished",
            Self::Failed => "failed",
        }
    }

    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Approval => "Approval needed",
            Self::Question => "Question waiting",
            Self::Takeover => "Takeover needed",
            Self::Finished => "Turn finished",
            Self::Failed => "Turn failed",
        }
    }

    pub(crate) fn reason(self) -> &'static str {
        match self {
            Self::Approval => "needs approval",
            Self::Question => "needs an answer",
            Self::Takeover => "needs takeover",
            Self::Finished => "finished",
            Self::Failed => "failed",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SystemNotice {
    pub id: String,
    pub title: String,
    pub body: String,
    pub target: Option<TurnSource>,
}

/// Returns whether `source` is currently focused by the user.
///
/// A thread is focused only when the Mancer window is active and `open` matches `source`.
/// An MCP request has no thread (`None`) and is focused whenever the window is active.
pub(crate) fn thread_is_focused(
    window_active: bool,
    open: Option<&TurnSource>,
    source: Option<&TurnSource>,
) -> bool {
    if !window_active {
        return false;
    }
    match source {
        Some(target) => open == Some(target),
        None => true,
    }
}

pub(crate) fn thread_title_from_rows<'a>(
    rows: &'a [ThreadRow],
    source: &TurnSource,
) -> Option<&'a str> {
    rows.iter()
        .find(|row| &row.target == source)
        .map(|row| row.title.as_str())
}

pub(crate) fn build_thread_notice(
    kind: NoticeKind,
    source: &TurnSource,
    thread_title: Option<&str>,
    bots: &[BotSummary],
) -> SystemNotice {
    let who = source_label(source, bots);
    SystemNotice {
        id: notice_id(kind, Some(source), None),
        title: clip_chars(kind.title(), MAX_TITLE_CHARS),
        body: format_body(&who, thread_title, kind.reason()),
        target: Some(source.clone()),
    }
}

pub(crate) fn build_permission_notice(
    request: &PermissionRequest,
    thread_title: Option<&str>,
    bots: &[BotSummary],
) -> SystemNotice {
    let kind = NoticeKind::Approval;
    if let Some(source) = request.source.as_turn_source() {
        return build_thread_notice(kind, &source, thread_title, bots);
    }
    let caller = match &request.source {
        RequestSource::Mcp { caller } => caller.as_str(),
        _ => "",
    };
    let who = mcp_label(caller);
    SystemNotice {
        id: notice_id(kind, None, Some(caller)),
        title: clip_chars(kind.title(), MAX_TITLE_CHARS),
        body: format_body(&who, None, kind.reason()),
        target: None,
    }
}

pub(crate) fn build_question_notice(
    request: &QuestionRequest,
    thread_title: Option<&str>,
    bots: &[BotSummary],
) -> SystemNotice {
    let kind = NoticeKind::Question;
    if let Some(source) = request.source.as_turn_source() {
        return build_thread_notice(kind, &source, thread_title, bots);
    }
    SystemNotice {
        id: notice_id(kind, None, None),
        title: clip_chars(kind.title(), MAX_TITLE_CHARS),
        body: format_body("Agent", thread_title, kind.reason()),
        target: None,
    }
}

pub(crate) fn notice_id(
    kind: NoticeKind,
    source: Option<&TurnSource>,
    mcp_caller: Option<&str>,
) -> String {
    match source {
        Some(TurnSource::Agent { agent, thread_id }) => {
            format!("{}:agent:{agent}:{thread_id}", kind.as_str())
        }
        Some(TurnSource::Bot { bot_id, thread_id }) => {
            format!("{}:bot:{bot_id}:{thread_id}", kind.as_str())
        }
        Some(TurnSource::Chief { thread_id }) => {
            format!("{}:chief:{thread_id}", kind.as_str())
        }
        None => {
            let caller = mcp_caller
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .unwrap_or("tool");
            format!("{}:mcp:{caller}", kind.as_str())
        }
    }
}

fn source_label(source: &TurnSource, bots: &[BotSummary]) -> String {
    match source {
        TurnSource::Agent { agent, .. } => {
            let trimmed = agent.trim();
            if trimmed.is_empty() {
                "Agent".to_string()
            } else {
                trimmed.to_string()
            }
        }
        TurnSource::Bot { bot_id, .. } => bots
            .iter()
            .find(|bot| &bot.config.id == bot_id)
            .map(|bot| {
                let name = bot.config.name.trim();
                if name.is_empty() {
                    format!("bot:{bot_id}")
                } else {
                    name.to_string()
                }
            })
            .unwrap_or_else(|| format!("bot:{bot_id}")),
        TurnSource::Chief { .. } => "Chief".to_string(),
    }
}

fn mcp_label(caller: &str) -> String {
    let trimmed = caller.trim();
    if trimmed.is_empty() {
        "MCP".to_string()
    } else {
        format!("mcp:{trimmed}")
    }
}

fn clean_thread_title(title: &str) -> Option<String> {
    let collapsed = title.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty()
        || collapsed == "New thread"
        || mancer_protocol::is_memory_marker(&collapsed)
    {
        return None;
    }
    Some(collapsed)
}

fn format_body(who: &str, thread_title: Option<&str>, reason: &str) -> String {
    let raw = match thread_title.and_then(clean_thread_title) {
        Some(title) => format!("{who}: {title}"),
        None => format!("{who} {reason}"),
    };
    clip_chars(&raw, MAX_BODY_CHARS)
}

fn clip_chars(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_string();
    }
    if max_chars <= 1 {
        return text.chars().take(max_chars).collect();
    }
    let mut clipped: String = text.chars().take(max_chars - 1).collect();
    clipped.push('…');
    clipped
}

#[cfg(test)]
mod tests {
    use mancer_protocol::{BotConfig, BotId, BotPresence, BotVmMode, RequestId, ToolKind};

    use super::*;

    fn agent(name: &str, thread_id: &str) -> TurnSource {
        TurnSource::Agent {
            agent: name.to_string(),
            thread_id: thread_id.to_string(),
        }
    }

    fn bot_summary(id: &str, name: &str) -> BotSummary {
        BotSummary {
            config: BotConfig {
                id: BotId::new(id).unwrap_or_else(|error| panic!("{error:?}")),
                name: name.to_string(),
                role_prompt: String::new(),
                vm_mode: BotVmMode::Coding,
                model: String::new(),
                thinking: String::new(),
                profile_id: None,
                credential_aliases: Vec::new(),
                project: None,
            },
            presence: BotPresence::Idle,
        }
    }

    #[test]
    fn focused_thread_plus_active_window_does_not_notify() {
        let current = agent("harn", "t1");
        assert!(thread_is_focused(true, Some(&current), Some(&current)));
    }

    #[test]
    fn other_thread_or_inactive_window_notifies() {
        let open = agent("harn", "t1");
        let other = agent("harn", "t2");
        assert!(!thread_is_focused(true, Some(&open), Some(&other)));
        assert!(!thread_is_focused(false, Some(&open), Some(&open)));
        assert!(!thread_is_focused(true, None, Some(&open)));
    }

    #[test]
    fn mcp_approval_notifies_only_when_window_is_inactive() {
        let open = agent("harn", "t1");
        assert!(thread_is_focused(true, Some(&open), None));
        assert!(thread_is_focused(true, None, None));
        assert!(!thread_is_focused(false, Some(&open), None));
        assert!(!thread_is_focused(false, None, None));
    }

    #[test]
    fn body_clips_long_title_and_falls_back_when_title_is_empty() {
        let source = agent("claude-code", "t1");
        let long_title = "a".repeat(MAX_BODY_CHARS + 50);
        let clipped = build_thread_notice(NoticeKind::Finished, &source, Some(&long_title), &[]);
        assert_eq!(clipped.title, "Turn finished");
        assert_eq!(clipped.body.chars().count(), MAX_BODY_CHARS);
        assert!(clipped.body.starts_with("claude-code: "));
        assert!(clipped.body.ends_with('…'));

        let empty_title = build_thread_notice(NoticeKind::Finished, &source, Some("   "), &[]);
        assert_eq!(empty_title.body, "claude-code finished");

        let placeholder = build_thread_notice(NoticeKind::Failed, &source, Some("New thread"), &[]);
        assert_eq!(placeholder.body, "claude-code failed");
    }

    #[test]
    fn permission_notice_omits_command_text_and_uses_bot_name() {
        let bots = vec![bot_summary("qa-bot", "QA Bot")];
        let bot_id = bots[0].config.id.clone();
        let request = PermissionRequest {
            id: RequestId::new("req-1").unwrap_or_else(|error| panic!("{error:?}")),
            source: RequestSource::Bot {
                bot_id,
                thread_id: "t-bot".to_string(),
            },
            kind: ToolKind::Execute,
            title: "Run secret-token command".to_string(),
            command: Some("curl -H 'Authorization: secret'".to_string()),
            path: None,
            project: None,
            resource: None,
            input: "secret-input".to_string(),
            expires_unix: None,
            requires_human: false,
        };
        let notice = build_permission_notice(&request, Some("Checkout test"), &bots);
        assert_eq!(notice.title, "Approval needed");
        assert_eq!(notice.body, "QA Bot: Checkout test");
        assert!(!notice.body.contains("secret"));
        assert!(!notice.body.contains("curl"));
        assert_eq!(notice.id, "approval:bot:qa-bot:t-bot");
    }

    #[test]
    fn question_notice_omits_the_prompt_text() {
        let request = QuestionRequest {
            id: RequestId::new("q-1").unwrap_or_else(|error| panic!("{error:?}")),
            source: RequestSource::Agent {
                agent: "harn".to_string(),
                thread_id: "t1".to_string(),
            },
            prompt: "What is the vault password?".to_string(),
            choices: Vec::new(),
        };
        let notice = build_question_notice(&request, Some("Fun questions"), &[]);
        assert_eq!(notice.title, "Question waiting");
        assert_eq!(notice.body, "harn: Fun questions");
        assert!(!notice.body.contains("password"));
        assert_eq!(notice.id, "question:agent:harn:t1");
    }
}
