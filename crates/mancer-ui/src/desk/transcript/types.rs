use super::agent_label::compact_url_label;
use super::phase::{clean_phase_note, page_parts, phase_parts, plural, source_host};
use super::*;

#[derive(Clone, Debug)]
pub(in super::super) struct AgentRow {
    pub(in super::super) name: String,
    pub(in super::super) summary: String,
    pub(in super::super) tools: Vec<String>,
}

/// One offered answer on an `ask_user` card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in super::super) struct AskUserChoice {
    pub(in super::super) value: String,
    pub(in super::super) label: String,
}

/// Prompt, choices, and the answer stored on an `ask_user` tool card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in super::super) struct AskUserView {
    pub(in super::super) prompt: String,
    pub(in super::super) choices: Vec<AskUserChoice>,
    pub(in super::super) selected_value: Option<String>,
    pub(in super::super) answer: Option<String>,
    pub(in super::super) cancelled: bool,
}

impl AskUserView {
    pub(super) fn answer_label(&self) -> Option<String> {
        if self.cancelled {
            return Some("Cancelled".to_string());
        }
        self.answer.clone()
    }

    pub(super) fn choice_selected(&self, choice: &AskUserChoice) -> bool {
        self.selected_value.as_deref() == Some(choice.value.as_str())
    }
}

#[derive(Clone)]
pub(in super::super) enum TranscriptRow {
    User {
        index: usize,
        text: String,
        can_retry: bool,
    },
    Note {
        index: usize,
        text: SharedString,
    },
    Reply {
        index: usize,
        text: String,
        state: Entity<TextViewState>,
        show_actions: bool,
        can_retry: bool,
    },
    Thinking {
        index: usize,
        text: String,
        open: bool,
    },
    Memory {
        index: usize,
        marker: MemoryMarker,
    },
    Tools {
        start: usize,
        items: Vec<String>,
        shown: usize,
        open: bool,
    },
    Agents {
        start: usize,
        agents: Vec<AgentRow>,
        open_name: Option<String>,
    },
    Card {
        card: ToolCard,
        open: bool,
        active: bool,
    },
    SubAgent {
        start: usize,
        agent_id: String,
        name: String,
        status: String,
        cards: Vec<ToolCard>,
        open: bool,
        open_card: Option<String>,
        active: bool,
        finished: bool,
    },
    Error(String),
    Waiting,
}

#[derive(Clone, Copy)]
pub(super) struct SubAgentDropdown<'a> {
    pub(super) start: usize,
    pub(super) agent_id: &'a str,
    pub(super) name: &'a str,
    pub(super) status: &'a str,
    pub(super) cards: &'a [ToolCard],
    pub(super) open: bool,
    pub(super) open_card: Option<&'a str>,
    pub(super) active: bool,
    pub(super) finished: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct ResearchSource {
    pub(super) host: String,
    pub(super) url: String,
    pub(super) title: String,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct ResearchSummary {
    pub(super) phase: Option<&'static str>,
    pub(super) latest_note: Option<(&'static str, String)>,
    pub(super) notes: Vec<(&'static str, String)>,
    pub(super) queries: Vec<String>,
    pub(super) reads: Vec<String>,
    pub(super) sources: Vec<ResearchSource>,
    pub(super) domains: Vec<String>,
    pub(super) empty_searches: usize,
}

impl ResearchSummary {
    pub(super) fn from_lines(lines: &[String]) -> Self {
        let mut summary = Self::default();
        for line in lines {
            if let Some((label, body)) = phase_parts(line) {
                summary.phase = Some(label);
                let note = clean_phase_note(body);
                if !note.is_empty() {
                    let same_as_last = summary.notes.last().is_some_and(|(_, prev)| prev == &note);
                    if !same_as_last {
                        summary.notes.push((label, note.clone()));
                    }
                    summary.latest_note = Some((label, note));
                }
                continue;
            }
            if let Some(body) = line.strip_prefix("search  ") {
                let query = body.trim();
                if !query.is_empty() && !summary.queries.iter().any(|item| item == query) {
                    summary.queries.push(query.to_string());
                }
                continue;
            }
            if let Some(body) = line.strip_prefix("read  ") {
                let page = compact_url_label(body.trim());
                if !page.is_empty() && !summary.reads.iter().any(|item| item == &page) {
                    summary.reads.push(page);
                }
                continue;
            }
            if line == "no sources" {
                summary.empty_searches += 1;
                continue;
            }
            if let Some((url, title)) = page_parts(line) {
                let host = source_host(&url);
                if !host.is_empty() && !summary.domains.iter().any(|item| item == &host) {
                    summary.domains.push(host.clone());
                }
                if !summary.sources.iter().any(|item| item.url == url) {
                    summary.sources.push(ResearchSource { host, url, title });
                }
            }
        }
        summary
    }

    pub(super) fn counts_label(&self) -> String {
        let mut parts = Vec::new();
        if !self.queries.is_empty() {
            parts.push(plural(self.queries.len(), "search", "searches"));
        }
        if !self.reads.is_empty() {
            parts.push(plural(self.reads.len(), "page read", "pages read"));
        }
        if !self.sources.is_empty() {
            parts.push(plural(self.sources.len(), "source", "sources"));
        }
        parts.join(" · ")
    }
}
