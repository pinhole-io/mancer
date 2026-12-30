use charlotte::ResearchNode;
use serde_json::json;

use super::{
    BRIEF_FACETS, BRIEF_ROUNDS, DEEP_FACETS, DEEP_ROUNDS, FEED_CAP, MAX_FACETS, MAX_ROUNDS,
    REPORT_CAP, ResearchEvent, ResearchLog, ResearchPage, STANDARD_FACETS, STANDARD_ROUNDS,
    feed_lines, finish_report, research_depth,
};

#[test]
fn an_omitted_level_is_standard() {
    let omitted = research_depth(&json!({})).unwrap_or_else(|error| panic!("{error:?}"));
    let null =
        research_depth(&json!({ "level": null })).unwrap_or_else(|error| panic!("{error:?}"));
    assert_eq!(omitted.rounds, STANDARD_ROUNDS);
    assert_eq!(omitted.max_facets, STANDARD_FACETS);
    assert!(!omitted.full_report);
    assert_eq!(null.rounds, STANDARD_ROUNDS);
    assert_eq!(null.max_facets, STANDARD_FACETS);
    assert!(!null.full_report);
}

#[test]
fn the_chief_selects_brief_or_deep() {
    let brief =
        research_depth(&json!({ "level": "brief" })).unwrap_or_else(|error| panic!("{error:?}"));
    assert_eq!(brief.rounds, BRIEF_ROUNDS);
    assert_eq!(brief.max_facets, BRIEF_FACETS);
    let deep =
        research_depth(&json!({ "level": "deep" })).unwrap_or_else(|error| panic!("{error:?}"));
    assert_eq!(deep.rounds, DEEP_ROUNDS);
    assert_eq!(deep.max_facets, DEEP_FACETS);
}

#[test]
fn max_does_not_cap_rounds_or_the_report() {
    let depth =
        research_depth(&json!({ "level": "max" })).unwrap_or_else(|error| panic!("{error:?}"));
    assert_eq!(depth.rounds, MAX_ROUNDS);
    assert_eq!(depth.max_facets, MAX_FACETS);
    assert!(depth.full_report);
    let report = "x".repeat(REPORT_CAP + 8);
    let value = finish_report(&report, true);
    assert_eq!(value["report"].as_str(), Some(report.as_str()));
    assert!(value.get("truncated").is_none());
    let clipped = finish_report(&report, false);
    assert_eq!(
        clipped["report"]
            .as_str()
            .unwrap_or_else(|| panic!("missing value"))
            .chars()
            .count(),
        REPORT_CAP
    );
    assert_eq!(clipped["truncated"], true);
}

#[test]
fn an_unknown_level_is_rejected() {
    let err = research_depth(&json!({ "level": "ultra" }))
        .map_or_else(|error| error, |_| panic!("expected error"));
    assert!(err.contains("invalid `level`"));
    assert!(err.contains("max"));
}

#[test]
fn a_source_line_drops_the_query_and_braces() {
    let lines = feed_lines(&ResearchEvent::Sources {
        query: "q".to_string(),
        pages: vec![ResearchPage {
            title: "Paper {one}".to_string(),
            url: "https://arxiv.org/abs/1?token=secret".to_string(),
        }],
    });
    assert_eq!(lines, vec!["arxiv.org/abs/1  Paper one".to_string()]);
    assert_eq!(
        feed_lines(&ResearchEvent::Query(" harness \n engineering ".into())),
        vec!["search  harness engineering".to_string()]
    );
    assert_eq!(
        feed_lines(&ResearchEvent::Phase {
            node: ResearchNode::Search,
            preview: String::new(),
        }),
        vec!["Searching".to_string()]
    );
    assert_eq!(
        feed_lines(&ResearchEvent::Phase {
            node: ResearchNode::Plan,
            preview: "  fresno   ca weather ".into(),
        }),
        vec!["Planning  fresno ca weather".to_string()]
    );
    assert_eq!(
        feed_lines(&ResearchEvent::Sources {
            query: "q".into(),
            pages: Vec::new(),
        }),
        vec!["no sources".to_string()]
    );
    assert_eq!(
        feed_lines(&ResearchEvent::Reading("https://arxiv.org/abs/1".into())),
        vec!["read  arxiv.org/abs/1".to_string()]
    );
    assert_eq!(
        feed_lines(&ResearchEvent::Phase {
            node: ResearchNode::ContextSearch,
            preview:
                "## Planning\nFind [Fresno](https://www.fresno.gov/).\n\n## Gathering\nApprove."
                    .into(),
        }),
        vec![format!(
            "Gathering  ## Planning{b}Find [Fresno](https://www.fresno.gov/).{b}{b}## Gathering{b}Approve.",
            b = '\u{2028}'
        )]
    );
}

#[test]
fn notes_before_the_call_id_publish_on_bind() {
    let log = ResearchLog::new();
    assert!(
        log.note(&ResearchEvent::Phase {
            node: ResearchNode::Search,
            preview: String::new(),
        })
        .is_none()
    );
    let text = log
        .bind("call-1")
        .unwrap_or_else(|| panic!("buffered notes"));
    assert_eq!(text, "Searching");
    let next = log
        .note(&ResearchEvent::Query("harness engineering".into()))
        .unwrap_or_else(|| panic!("live note"));
    assert_eq!(next, "Searching\nsearch  harness engineering");
    assert!(log.bind("call-1").is_none());
    assert!(log.bind("call-2").is_none());
    assert!(log.text().is_none());
}

#[test]
fn the_feed_keeps_the_latest_lines() {
    let log = ResearchLog::new();
    assert!(log.bind("call-1").is_none());
    for index in 0..(FEED_CAP + 5) {
        log.note(&ResearchEvent::Query(format!("term {index}")))
            .unwrap_or_else(|| panic!("note"));
    }
    let text = log.text().unwrap_or_else(|| panic!("log"));
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines.len(), FEED_CAP);
    assert_eq!(lines[0], "search  term 5");
    assert_eq!(
        lines[FEED_CAP - 1],
        format!("search  term {}", FEED_CAP + 4)
    );
}
