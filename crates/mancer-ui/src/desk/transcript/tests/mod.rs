use mancer_protocol::{MemoryMarker, PermissionRequest, RequestId, ToolKind};

use super::{
    Block, Entry, ResearchSummary, ToolCard, ToolFace, active_action_label, agent_rows,
    append_reply, append_thinking, ask_user_heading, ask_user_view, clean_phase_note, clip_preview,
    describe, has_conversation, humanize_agent_name, lightbox_target, link_bare_markdown_images,
    link_code_span_urls, live_feed_lines, memory_mark, plain_message_html, plain_tool,
    reply_shows_actions, safe_text_view_link, step_list_scroll_limit, sub_agent_card,
    sub_agent_status_label, sub_agent_summary_card, tool_body_lines, tool_card_label,
    tool_text_lines, transcript_blocks, visible_tool_line,
};

mod emit_tests;
mod inside_tests;
mod row_tests;
mod tool_agent_tests;

#[test]
fn bare_markdown_images_wrap_in_lightbox_links_and_keep_code_and_linked_images() {
    let cat = "![Cat](https://images.unsplash.com/photo-1?w=900)";
    assert_eq!(
        link_bare_markdown_images(cat),
        "[![Cat](https://images.unsplash.com/photo-1?w=900)](<mancer-lightbox:https://images.unsplash.com/photo-1?w=900>)"
    );

    let with_parens = "![Fresno](https://en.wikipedia.org/wiki/File:Fresno_(CA).jpg \"City\")";
    assert_eq!(
        link_bare_markdown_images(with_parens),
        "[![Fresno](https://en.wikipedia.org/wiki/File:Fresno_(CA).jpg \"City\")](<mancer-lightbox:https://en.wikipedia.org/wiki/File:Fresno_(CA).jpg>)"
    );

    let linked = "[![Badge](https://img.example.com/a.svg)](https://example.com)";
    assert_eq!(link_bare_markdown_images(linked), linked);

    let fenced =
        "```md\n![Code](https://example.com/a.png)\n```\n`![Inline](https://example.com/b.png)`";
    assert_eq!(link_bare_markdown_images(fenced), fenced);

    let unsafe_img = "![Bad](file:///etc/passwd)";
    assert_eq!(link_bare_markdown_images(unsafe_img), unsafe_img);

    assert_eq!(
        lightbox_target("mancer-lightbox:https://images.unsplash.com/photo-1"),
        Some("https://images.unsplash.com/photo-1".to_string())
    );
    assert!(lightbox_target("mancer-lightbox:file:///etc/passwd").is_none());
    assert!(lightbox_target("mancer-lightbox:javascript:alert(1)").is_none());
    assert!(
        safe_text_view_link(&gpui_kit::base::text::Link::new(
            "mancer-lightbox:https://images.unsplash.com/photo-1"
        ))
        .is_some()
    );
    assert!(
        safe_text_view_link(&gpui_kit::base::text::Link::new(
            "mancer-lightbox:file:///etc/passwd"
        ))
        .is_none()
    );
}

#[test]
fn url_code_spans_become_links_and_fenced_or_plain_code_stays() {
    assert_eq!(
        link_code_span_urls("URL: `http://127.0.0.1:41000/`"),
        "URL: [http://127.0.0.1:41000/](<http://127.0.0.1:41000/>)"
    );
    assert_eq!(
        link_code_span_urls("`https://example.com/a` and `admin`"),
        "[https://example.com/a](<https://example.com/a>) and `admin`"
    );
    let fenced = "```\n`https://example.com`\n```\n";
    assert_eq!(link_code_span_urls(fenced), fenced);
    assert_eq!(
        link_code_span_urls("`file:///etc/passwd`"),
        "`file:///etc/passwd`"
    );
    assert_eq!(link_code_span_urls("`not a url`"), "`not a url`");
}

#[test]
fn a_user_message_stays_literal_html() {
    assert_eq!(
        plain_message_html("a <b> & \"c\"\n"),
        "<div>a &lt;b&gt; &amp; &quot;c&quot;<br> </div>"
    );
}

#[test]
fn an_ask_user_card_keeps_the_options_and_the_selected_answer() {
    let card = ToolCard {
        id: "call-3".to_string(),
        title: "ask_user".to_string(),
        input: r#"{
  "kind": "select",
  "options": [
    {"value": "red", "label": "Red"},
    {"value": "green", "label": "Green"},
    {"value": "blue", "label": "Blue"}
  ],
  "prompt": "Pick a color"
}"#
        .to_string(),
        output: r#"{"ok":true,"kind":"select","value":"green"}"#.to_string(),
        changes: Vec::new(),
    };
    let Some(view) = ask_user_view(&card) else {
        panic!("the ask_user card had no question view");
    };
    assert_eq!(view.prompt, "Pick a color");
    assert_eq!(ask_user_heading(&card, &view), "Pick a color");
    assert_eq!(
        view.choices
            .iter()
            .map(|choice| choice.label.as_str())
            .collect::<Vec<_>>(),
        ["Red", "Green", "Blue"]
    );
    assert_eq!(view.selected_value.as_deref(), Some("green"));
    assert_eq!(view.answer.as_deref(), Some("Green"));
    assert!(view.choice_selected(&view.choices[1]));
    assert!(!view.choice_selected(&view.choices[0]));
    assert_eq!(tool_card_label(&card, false), "Pick a color  Green");
    assert_eq!(visible_tool_line(&card.input), "");
    assert_eq!(visible_tool_line(&card.output), "");
    let redacted = ToolCard {
        input: r#"{"kind":"select","prompt":"[REDACTED]","options":[{"value":"green","label":"Green"}]}"#
            .to_string(),
        ..card
    };
    let Some(redacted_view) = ask_user_view(&redacted) else {
        panic!("the redacted card had no question view");
    };
    assert!(redacted_view.prompt.is_empty());
    assert_eq!(ask_user_heading(&redacted, &redacted_view), "ask_user");
}

#[test]
fn a_finished_tool_card_shows_the_result() {
    let card = ToolCard {
        id: "call-1".to_string(),
        title: "sessions_delegate".to_string(),
        input: r#"{"prompt":"tell me a fact"}"#.to_string(),
        output: r#"{"text":"Octopuses have three hearts."}"#.to_string(),
        changes: Vec::new(),
    };
    assert_eq!(tool_card_label(&card, false), "sessions_delegate");
    assert_eq!(tool_card_label(&card, true), "sessions_delegate");
    let prose = ToolCard {
        output: "Octopuses have three hearts.".to_string(),
        input: String::new(),
        ..card
    };
    let closed = tool_card_label(&prose, false);
    assert!(closed.contains("three hearts"), "{closed}");
}

#[test]
fn a_research_summary_groups_queries_domains_and_skips_gate_tokens() {
    let lines = vec![
        "Planning  Find facts about Fresno.".to_string(),
        "Gathering  Approve the spec.".to_string(),
        "Context  Need: out_of_scope.".to_string(),
        format!(
            "Searching  ## Planning{b}Search city.{b}{b}## Context{b}- Official site.",
            b = '\u{2028}'
        ),
        "search  Fresno California official city".to_string(),
        "search  Fresno California official city".to_string(),
        "www.visitfresnocounty.org/things-to-do  Visit Fresno County".to_string(),
        "www.visitfresnocounty.org/about  About Fresno County".to_string(),
        "en.wikipedia.org/wiki/Fresno,_California  Fresno".to_string(),
        "read  www.fresno.gov/community".to_string(),
    ];
    let summary = ResearchSummary::from_lines(&lines);
    assert_eq!(summary.phase, Some("Searching"));
    assert_eq!(
        summary.latest_note,
        Some(("Searching", "- Official site.".to_string()))
    );
    assert_eq!(summary.notes.len(), 2);
    assert_eq!(summary.queries, vec!["Fresno California official city"]);
    assert_eq!(summary.reads, vec!["fresno.gov/community"]);
    assert_eq!(
        summary.domains,
        vec!["visitfresnocounty.org", "en.wikipedia.org"]
    );
    assert_eq!(summary.sources.len(), 3);
    assert_eq!(summary.counts_label(), "1 search · 1 page read · 3 sources");
    assert_eq!(clean_phase_note("Approve the plan."), "");
    assert_eq!(
        clean_phase_note("## Overview\nFresno is in California."),
        "## Overview\nFresno is in California."
    );
}

#[test]
fn a_research_card_keeps_the_summary_when_the_report_is_json() {
    let card = ToolCard {
        id: "call-1".to_string(),
        title: "research".to_string(),
        input: "Searching\nsearch  harness engineering\narxiv.org/abs/1  Paper".to_string(),
        output: r#"{"report":"long"}"#.to_string(),
        changes: Vec::new(),
    };
    assert_eq!(
        tool_card_label(&card, false),
        "research  1 search · 1 source"
    );
    assert_eq!(tool_body_lines(&card.input).len(), 3);
}

#[test]
fn a_live_feed_shows_the_latest_lines_and_hides_json() {
    let mut input = String::new();
    for index in 0..20 {
        if index > 0 {
            input.push('\n');
        }
        input.push_str(&format!("search  term {index}"));
    }
    let lines = live_feed_lines(&input);
    assert_eq!(lines.len(), 12);
    assert_eq!(lines[0], "search  term 8");
    assert_eq!(lines[11], "search  term 19");
    assert!(live_feed_lines(r#"{"query":"harness engineering"}"#).is_empty());
}

#[test]
fn a_note_does_not_count_as_a_session() {
    let lines = vec![Entry::Note("Invalid params".into())];
    assert!(!has_conversation(&lines));
    assert!(has_conversation(&[Entry::User("hello".to_string())]));
    assert!(!has_conversation(&[Entry::Memory(MemoryMarker::Saved)]));
}

#[test]
fn a_memory_mark_stays_short() {
    assert_eq!(memory_mark(MemoryMarker::Saved), "saved");
    assert_eq!(memory_mark(MemoryMarker::Injected), "injected");
}

#[test]
fn safe_text_view_link_rejects_non_http_schemes() {
    let ok = gpui_kit::base::text::Link::new("https://example.com/docs");
    assert!(safe_text_view_link(&ok).is_some());

    let js = gpui_kit::base::text::Link::new("javascript:alert(1)");
    assert!(safe_text_view_link(&js).is_none());

    let file = gpui_kit::base::text::Link::new("file:///etc/passwd");
    assert!(safe_text_view_link(&file).is_none());
}

#[test]
fn chunks_join_one_reply() -> Result<(), String> {
    let mut lines = Vec::new();
    append_reply(&mut lines, true, "Hello ");
    append_reply(&mut lines, true, "**there**");
    let Entry::Reply(text) = lines.first().ok_or("missing reply")? else {
        return Err("the line was a note".to_string());
    };
    if lines.len() != 1 || text != "Hello **there**" {
        return Err(format!("reply was {text}"));
    }
    Ok(())
}

#[test]
fn reply_joins_across_child_agent_cards_but_splits_on_parent_tool() -> Result<(), String> {
    let mut lines = vec![named_card("agent-abc", "implementer")];
    append_reply(&mut lines, true, "The judges have not yet");
    lines.push(named_card("agent-abc-1", "implementer: List ."));
    append_reply(&mut lines, true, " run.");
    if lines.len() != 3 {
        return Err(format!("expected 3 lines, got {}", lines.len()));
    }
    let Entry::Reply(text) = &lines[1] else {
        return Err("second line was not a reply".to_string());
    };
    if text != "The judges have not yet run." {
        return Err(format!("reply was {text}"));
    }

    lines.push(named_card("call-9", "Run cargo test"));
    append_reply(&mut lines, true, "After tool.");
    if lines.len() != 5 {
        return Err(format!(
            "expected split after parent tool, got {}",
            lines.len()
        ));
    }
    let Entry::Reply(after) = &lines[4] else {
        return Err("last line was not a reply".to_string());
    };
    if after != "After tool." {
        return Err(format!("after was {after}"));
    }
    Ok(())
}

#[test]
fn reply_after_coordination_or_spawn_starts_below_the_tool_cards() -> Result<(), String> {
    let mut lines = Vec::new();
    append_reply(&mut lines, true, "Spawning the wave.");
    lines.push(named_card(
        "call-11",
        "Started swarm-fixtures, swarm-readme",
    ));
    lines.push(named_card("agent-88", "swarm-fixtures"));
    lines.push(named_card("agent-29", "swarm-readme"));
    append_reply(&mut lines, true, "Wave two is launched");

    if lines.len() != 5 {
        return Err(format!("expected 5 lines, got {}", lines.len()));
    }
    if !matches!(&lines[0], Entry::Reply(text) if text == "Spawning the wave.") {
        return Err("pre-spawn reply was mutated".to_string());
    }
    if !matches!(&lines[4], Entry::Reply(text) if text == "Wave two is launched") {
        return Err("post-spawn reply did not start below the tool cards".to_string());
    }

    // Background steps from an already-spawned agent fold into its existing card
    // above the reply, so the reply keeps streaming smoothly at the bottom.
    lines.push(named_card(
        "agent-29-call-12",
        "swarm-readme: Read README.md",
    ));
    append_reply(&mut lines, true, " — three chunks.");
    if !matches!(&lines[4], Entry::Reply(text) if text == "Wave two is launched — three chunks.")
    {
        return Err("streamed continuation did not join the active reply".to_string());
    }

    let blocks = transcript_blocks(&lines);
    let labels: Vec<String> = blocks.iter().map(block_label).collect();
    let expected = ["line 0", "agent 88 @2 []", "agent 29 @3 [5]", "line 4"];
    if labels != expected {
        return Err(format!("blocks were {labels:?}"));
    }

    // A parent coordination call with no spawned agent still ends the reply.
    lines.push(named_card("call-12", "Checking agents"));
    append_reply(&mut lines, true, "Still running.");
    if !matches!(lines.last(), Some(Entry::Reply(text)) if text == "Still running.") {
        return Err("reply after coordination call did not split".to_string());
    }
    Ok(())
}

#[test]
fn reply_after_finished_wave_does_not_join_previous_reply() -> Result<(), String> {
    let mut lines = vec![named_card("agent-9b3", "swarm-recon")];
    append_reply(&mut lines, true, "Recon is active.");
    lines.push(named_card("agent-9b3-call-5", "swarm-recon: List ."));
    if let Entry::Tool(card) = &mut lines[0] {
        card.output = "Done".to_string();
    }
    append_reply(&mut lines, true, "Wave one came back.");
    if lines.len() != 4 {
        return Err(format!("expected 4 lines, got {}", lines.len()));
    }
    if !matches!(&lines[1], Entry::Reply(text) if text == "Recon is active.") {
        return Err("earlier reply was mutated".to_string());
    }
    if !matches!(&lines[3], Entry::Reply(text) if text == "Wave one came back.") {
        return Err("wave-return reply did not split".to_string());
    }
    Ok(())
}

#[test]
fn new_sentence_after_child_card_starts_a_new_reply() {
    let mut lines = vec![named_card("agent-abc", "workspace-survey")];
    append_reply(
        &mut lines,
        true,
        "Stopping here until its result comes back.",
    );
    lines.push(named_card("agent-abc-1", "workspace-survey: List ."));
    append_reply(&mut lines, true, "The workspace is empty");
    assert!(
        matches!(&lines[1], Entry::Reply(text) if text == "Stopping here until its result comes back."),
        "{lines:?}"
    );
    assert!(
        matches!(lines.last(), Some(Entry::Reply(text)) if text == "The workspace is empty"),
        "{lines:?}"
    );
}

#[test]
fn new_sentence_after_in_place_child_update_starts_a_new_reply() {
    let mut lines = vec![named_card("agent-abc", "workspace-survey")];
    append_reply(
        &mut lines,
        true,
        "Stopping here until its result comes back.",
    );
    if let Entry::Tool(card) = &mut lines[0] {
        card.output = "Done".to_string();
    }
    append_reply(&mut lines, true, "The workspace is empty");
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert!(
        matches!(&lines[2], Entry::Reply(text) if text == "The workspace is empty"),
        "{lines:?}"
    );
}

#[test]
fn spaced_sentence_continuation_joins_across_child_card() {
    let mut lines = vec![named_card("agent-abc", "workspace-survey")];
    append_reply(&mut lines, true, "The wave returned.");
    lines.push(named_card("agent-abc-1", "workspace-survey: List ."));
    append_reply(&mut lines, true, " Reading the results now.");
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert!(
        matches!(&lines[1], Entry::Reply(text) if text == "The wave returned. Reading the results now."),
        "{lines:?}"
    );
}

fn named_card(id: &str, title: &str) -> Entry {
    Entry::Tool(ToolCard {
        id: id.to_string(),
        title: title.to_string(),
        input: String::new(),
        output: String::new(),
        changes: Vec::new(),
    })
}

fn block_label(block: &Block) -> String {
    match block {
        Block::Line(index) => format!("line {index}"),
        Block::Tools { start, items } => format!("tools {start} {}", items.len()),
        Block::Card(index) => format!("card {index}"),
        Block::SubAgent {
            start,
            agent_id,
            cards,
            ..
        } => format!("agent {agent_id} @{start} {cards:?}"),
    }
}
