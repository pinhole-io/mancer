use super::*;

/// A row at the bottom of a model menu. It opens the Models settings page.
pub(in super::super) fn manage_models_link(
    id: &'static str,
    desk: Entity<Desk>,
    cx: &gpui::App,
) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.to_string())
        .w_full()
        .px_2()
        .py_1p5()
        .flex()
        .items_center()
        .rounded(cx.theme().radius)
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .cursor_pointer()
        .hover(|row| {
            row.bg(cx.theme().list_hover)
                .text_color(cx.theme().foreground)
        })
        .child("Manage models")
        .on_click(move |_, window, cx| {
            desk.update(cx, |desk, cx| desk.open_model_settings(window, cx));
        })
}

/// Label for a selected model chip.
///
/// The catalog id stays the stored value. The chip hides the `openrouter:` prefix.
pub(in super::super) fn selected_model_chip_label(id: &str) -> SharedString {
    match id.strip_prefix("openrouter:") {
        Some(rest) if !rest.is_empty() => rest.into(),
        _ => id.into(),
    }
}

/// Models for the open picker.
///
/// An ACP agent keeps `models`. Mancer uses [`listed_models`].
pub(in super::super) fn models_for_picker(
    models: &[String],
    allow: &[String],
    agent: bool,
) -> Vec<String> {
    if agent {
        models.to_vec()
    } else {
        listed_models(models, allow)
    }
}

/// Models the Mancer picker may offer.
///
/// An empty allowlist keeps every model.
/// A non-empty allowlist keeps catalog ids that are allowed, in catalog order.
pub(in super::super) fn listed_models(models: &[String], allow: &[String]) -> Vec<String> {
    if allow.is_empty() {
        return models.to_vec();
    }
    models
        .iter()
        .filter(|model| allow.iter().any(|id| id == *model))
        .cloned()
        .collect()
}

/// Rows for the Models settings page.
///
/// The Mancer catalog comes first. Extra ids in `bots` follow.
/// A checked id that is not in either list stays at the top.
pub(in super::super) fn model_settings_rows(
    thread: &[String],
    bots: &[String],
    allow: &[String],
) -> Vec<String> {
    let mut catalog = thread.to_vec();
    for id in bots {
        if !catalog.iter().any(|seen| seen == id) {
            catalog.push(id.clone());
        }
    }
    let mut rows = Vec::new();
    for id in allow {
        if !catalog.iter().any(|seen| seen == id) {
            rows.push(id.clone());
        }
    }
    rows.extend(catalog);
    rows
}

/// Keep `current` in the list when the catalog has not reported it yet.
pub(in super::super) fn picker_names(current: &str, listed: &[String]) -> Vec<String> {
    let mut names = listed.to_vec();
    if !current.is_empty() && !names.iter().any(|name| name == current) {
        names.insert(0, current.to_string());
    }
    names
}

pub(in super::super) fn menu_hits(names: &[String], query: &str) -> Vec<String> {
    let needle = query.trim().to_lowercase();
    names
        .iter()
        .filter(|name| needle.is_empty() || name.to_lowercase().contains(&needle))
        .cloned()
        .collect()
}

/// Models that accept `thinking`.
///
/// An empty catalog or an empty thinking value keeps every model.
/// A model with no published levels stays, because its table is unknown.
/// An empty compatible set keeps the original list so the menu is not blank.
pub(in super::super) fn compatible_models(
    models: &[String],
    catalog_levels: &BTreeMap<String, Vec<String>>,
    thinking: &str,
) -> Vec<String> {
    let thinking = thinking.trim();
    if thinking.is_empty() || catalog_levels.is_empty() {
        return models.to_vec();
    }
    let compatible: Vec<String> = models
        .iter()
        .filter(|model| match catalog_levels.get(model.as_str()) {
            Some(levels) if !levels.is_empty() => levels.iter().any(|level| level == thinking),
            _ => true,
        })
        .cloned()
        .collect();
    if compatible.is_empty() {
        models.to_vec()
    } else {
        compatible
    }
}

/// Model menu for the current thinking level.
///
/// A current model that the catalog rejects is left out.
/// A current model the catalog has not listed yet stays when the list is empty.
pub(in super::super) fn menu_models(
    current: &str,
    models: &[String],
    catalog_levels: &BTreeMap<String, Vec<String>>,
    thinking: &str,
) -> Vec<String> {
    let listed = compatible_models(models, catalog_levels, thinking);
    if listed.is_empty() {
        return picker_names(current, models);
    }
    if current.is_empty() || listed.iter().any(|model| model == current) {
        return listed;
    }
    let rejected = catalog_levels.get(current).is_some_and(|levels| {
        !levels.is_empty() && !levels.iter().any(|level| level == thinking.trim())
    });
    if rejected {
        return listed;
    }
    picker_names(current, &listed)
}

pub(in super::super) fn shown_levels(levels: &[String]) -> Vec<String> {
    if !levels.is_empty() {
        return levels.to_vec();
    }
    ["none", "minimal", "low", "medium", "high", "xhigh", "max"]
        .into_iter()
        .map(str::to_string)
        .collect()
}

pub(in super::super) fn folder_label(path: &str) -> String {
    let path = path.trim();
    if path.is_empty() {
        return "folder".to_string();
    }
    std::path::Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or(path)
        .to_string()
}

pub(super) const CONTEXT_BAR_WIDTH: f32 = 28.;

pub(super) const CONTEXT_WARNING_PERCENT: u8 = 75;

pub(super) const CONTEXT_DANGER_PERCENT: u8 = 90;
