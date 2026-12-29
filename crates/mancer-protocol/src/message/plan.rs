use super::*;

/// Returns whether `prompt` is a question the desk may show.
#[must_use]
pub fn valid_question_prompt(prompt: &str) -> bool {
    !prompt.is_empty() && prompt.len() <= MAX_QUESTION_PROMPT && !prompt.as_bytes().contains(&0)
}

/// Returns whether `answer` is a text reply Harn will accept.
#[must_use]
pub fn valid_question_answer(answer: &str) -> bool {
    !answer.is_empty()
        && answer.len() <= MAX_QUESTION_ANSWER
        && !answer.as_bytes().contains(&0)
        && !answer.chars().any(char::is_control)
}

/// Returns whether `label` is a choice label the desk may show.
#[must_use]
pub fn valid_question_choice_label(label: &str) -> bool {
    !label.is_empty() && label.len() <= MAX_QUESTION_CHOICE_LABEL && !label.as_bytes().contains(&0)
}

/// Returns whether `choices` is a boolean or select list the desk may show.
#[must_use]
pub fn valid_question_choices(choices: &[QuestionChoice]) -> bool {
    if choices.len() < 2 || choices.len() > MAX_QUESTION_CHOICES {
        return false;
    }
    let mut seen = std::collections::BTreeSet::new();
    choices.iter().all(|choice| {
        valid_question_answer(&choice.value)
            && choice.value.len() <= MAX_QUESTION_CHOICE_VALUE
            && valid_question_choice_label(&choice.label)
            && seen.insert(choice.value.as_str())
    })
}

/// Returns whether `answer` is valid for this waiting question.
#[must_use]
pub fn valid_question_reply(choices: &[QuestionChoice], answer: &str) -> bool {
    if choices.is_empty() {
        return valid_question_answer(answer);
    }
    valid_question_choices(choices) && choices.iter().any(|choice| choice.value == answer)
}

pub(super) fn u64_is_zero(value: &u64) -> bool {
    *value == 0
}

pub(super) fn default_feature_on() -> bool {
    true
}

pub(super) fn default_worktree_prefix() -> String {
    "mancer".to_string()
}

pub(super) fn default_worktree_submodules() -> String {
    "init".to_string()
}

pub(super) fn default_keep_dirty() -> bool {
    true
}

pub(super) fn default_worktree_mode() -> String {
    "folder".to_string()
}

pub(super) fn run_done() -> bool {
    true
}

/// The socket accepts at most this many plan steps.
pub const MAX_PLAN_ENTRIES: usize = 200;

/// Each plan step keeps at most this many characters.
pub const MAX_PLAN_CONTENT: usize = 500;

/// A plan title keeps at most this many characters.
pub const MAX_PLAN_TITLE: usize = 200;

/// A plan document keeps at most this many characters.
pub const MAX_PLAN_BODY: usize = 24_000;

/// Trim `text` and keep at most `max` characters.
#[must_use]
pub fn clip_plan_text(text: &str, max: usize) -> String {
    text.trim().chars().take(max).collect()
}

pub(super) fn is_false(value: &bool) -> bool {
    !*value
}

pub(super) fn clip_plan(text: &str) -> String {
    text.chars().take(MAX_PLAN_CONTENT).collect()
}

pub(super) fn plan_priority(value: &str) -> String {
    match value {
        "high" => "high".to_string(),
        "low" => "low".to_string(),
        _ => "medium".to_string(),
    }
}

pub(super) fn plan_status(value: &str) -> String {
    match value {
        "in_progress" => "in_progress".to_string(),
        "completed" => "completed".to_string(),
        _ => "pending".to_string(),
    }
}

/// Check a setup key. The error does not include the submitted key.
pub fn parse_setup_key(
    provider: &str,
    api_key: &str,
    base_url: Option<&str>,
) -> Result<SetupKey, &'static str> {
    let api_key = api_key.trim();
    if api_key.is_empty() {
        return Err("the key is empty");
    }
    if api_key.len() > MAX_API_KEY_BYTES {
        return Err("the key is too long");
    }
    if api_key
        .chars()
        .any(|ch| ch.is_control() || ch == '=' || ch.is_whitespace())
    {
        return Err("the key is not valid");
    }
    match provider {
        "openai" => Ok(SetupKey {
            provider: SetupProvider::OpenAi,
            api_key: api_key.to_string(),
            base_url: None,
        }),
        "gateway" => {
            let url = base_url.unwrap_or("").trim();
            if url.is_empty() {
                return Err("the gateway URL is empty");
            }
            if url.len() > MAX_API_KEY_BYTES
                || url
                    .chars()
                    .any(|ch| ch.is_control() || ch.is_whitespace() || ch == '@')
            {
                return Err("the gateway URL is not allowed");
            }
            Ok(SetupKey {
                provider: SetupProvider::Gateway,
                api_key: api_key.to_string(),
                base_url: Some(url.to_string()),
            })
        }
        _ => Err("the provider is not allowed"),
    }
}
