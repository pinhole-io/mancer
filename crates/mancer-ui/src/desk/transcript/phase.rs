pub(super) const FEED_PHASES: &[&str] = &[
    "Planning",
    "Gathering",
    "Context",
    "Searching",
    "Reading",
    "Writing",
];

pub(super) const LIVE_QUERY_CAP: usize = 4;

pub(super) const LIVE_READ_CAP: usize = 6;

pub(super) const LIVE_DOMAIN_CAP: usize = 8;

pub(super) fn plural(count: usize, one: &str, many: &str) -> String {
    if count == 1 {
        format!("1 {one}")
    } else {
        format!("{count} {many}")
    }
}

pub(super) fn phase_parts(line: &str) -> Option<(&'static str, &str)> {
    for name in FEED_PHASES {
        let Some(rest) = line.strip_prefix(name) else {
            continue;
        };
        if rest.is_empty() {
            return Some((*name, ""));
        }
        if let Some(body) = rest.strip_prefix("  ") {
            return Some((*name, body.trim()));
        }
    }
    None
}

pub(super) fn is_gate_token(text: &str) -> bool {
    let text = text.trim();
    matches!(
        text,
        "Approve the spec." | "Approve the plan." | "Approve the spec and the plan."
    ) || (text.starts_with("Need: ") && !text.contains('\n'))
}

/// Restore Markdown line breaks for a phase note.
///
/// Old transcripts bundled earlier phases under `## Phase` headings; keep only the newest
/// non-gate section so the card does not repeat earlier steps.
pub(super) fn clean_phase_note(text: &str) -> String {
    let mut source = text.replace('\u{2028}', "\n");
    if !source.contains('\n') && source.contains(" ## ") {
        source = source.replace(" ## ", "\n\n## ");
        source = source.replace(" - ", "\n- ");
    }
    let sections = phase_sections(&source);
    for (_, body) in sections.into_iter().rev() {
        let body = body.trim();
        if !body.is_empty() && !is_gate_token(body) {
            return body.to_string();
        }
    }
    let fallback = strip_phase_heading(&source);
    if is_gate_token(&fallback) {
        String::new()
    } else {
        fallback
    }
}

pub(super) fn strip_phase_heading(text: &str) -> String {
    let mut rest = text.trim();
    if rest.starts_with('#') {
        rest = rest.trim_start_matches('#').trim();
    }
    for name in FEED_PHASES {
        if let Some(after) = rest.strip_prefix(name) {
            let after = after.trim();
            if !after.is_empty() {
                return after.to_string();
            }
        }
    }
    rest.to_string()
}

pub(super) fn page_parts(line: &str) -> Option<(String, String)> {
    let (url, title) = line.split_once("  ")?;
    if url.contains(' ') || !url.contains('.') {
        return None;
    }
    let title = title.trim();
    if title.is_empty() {
        return None;
    }
    Some((url.to_string(), title.to_string()))
}

pub(super) fn source_host(url: &str) -> String {
    let raw = url.trim().split('/').next().unwrap_or("");
    raw.strip_prefix("www.").unwrap_or(raw).to_string()
}

/// Split bundled `## Phase` history into individual phase sections.
pub(super) fn phase_sections(text: &str) -> Vec<(&'static str, String)> {
    let mut sections = Vec::new();
    let mut label = "";
    let mut body = String::new();
    for line in text.split_inclusive('\n') {
        if let Some((name, rest)) = phase_heading_line(line) {
            if !label.is_empty() || !body.trim().is_empty() {
                sections.push((label, std::mem::take(&mut body)));
            }
            label = name;
            if !rest.is_empty() {
                body.push_str(&rest);
                body.push('\n');
            }
            continue;
        }
        body.push_str(line);
    }
    if !label.is_empty() || !body.trim().is_empty() {
        sections.push((label, body));
    }
    sections
}

pub(super) fn phase_heading_line(line: &str) -> Option<(&'static str, String)> {
    let rest = line.trim().strip_prefix("## ")?;
    for name in FEED_PHASES {
        if let Some(after) = rest.strip_prefix(name)
            && (after.is_empty() || after.starts_with(' '))
        {
            return Some((*name, after.trim().to_string()));
        }
    }
    None
}
