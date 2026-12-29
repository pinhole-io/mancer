use super::*;

impl BrowserPanel {
    pub(super) fn toggle_history(&mut self, cx: &mut Context<Self>) {
        self.history_open = !self.history_open;
        cx.notify();
    }

    pub(super) fn clear_history(&mut self, cx: &mut Context<Self>) {
        self.history.clear();
        if let Some(path) = history_file_path() {
            save_history(&path, &self.history);
        }
        cx.notify();
    }
}

pub(super) fn render_history_drawer(
    history: &[HistoryEntry],
    current_url: &str,
    cx: &mut Context<BrowserPanel>,
) -> impl IntoElement + use<> {
    let rows = history.iter().enumerate().map(|(ix, entry)| {
        let label = if entry.title.trim().is_empty() {
            entry.url.clone()
        } else {
            entry.title.clone()
        };
        let url = entry.url.clone();
        let active = entry.url == current_url;
        h_flex()
            .id(("browser-history-row", ix))
            .w_full()
            .px_2()
            .py_1()
            .gap_2()
            .items_center()
            .justify_between()
            .cursor_pointer()
            .rounded(cx.theme().radius)
            .when(active, |row| row.bg(cx.theme().list_active))
            .hover(|row| row.bg(cx.theme().list_hover))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_url(&url, window, cx);
            }))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .overflow_hidden()
                    .text_sm()
                    .text_color(cx.theme().foreground)
                    .child(label),
            )
            .child(
                div()
                    .max_w(px(260.))
                    .overflow_hidden()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(entry.url.clone()),
            )
    });

    div()
        .w_full()
        .max_h(px(220.))
        .flex()
        .flex_col()
        .border_b_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().popover)
        .child(
            h_flex()
                .w_full()
                .px_2()
                .py_1()
                .items_center()
                .justify_between()
                .border_b_1()
                .border_color(cx.theme().border)
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child("History"),
                )
                .child(
                    h_flex()
                        .gap_1()
                        .items_center()
                        .when(!history.is_empty(), |bar| {
                            bar.child(
                                button("browser-history-clear")
                                    .label("Clear")
                                    .xsmall()
                                    .ghost()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.clear_history(cx);
                                    })),
                            )
                        })
                        .child(
                            icon_button("browser-history-close")
                                .icon(IconName::Close)
                                .xsmall()
                                .ghost()
                                .tooltip("Close History")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.history_open = false;
                                    cx.notify();
                                })),
                        ),
                ),
        )
        .child(
            div()
                .id("browser-history-list")
                .flex_1()
                .min_h(px(0.))
                .p_1()
                .overflow_y_scroll()
                .when(history.is_empty(), |list| {
                    list.child(
                        div()
                            .px_2()
                            .py_2()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child("No pages visited yet."),
                    )
                })
                .children(rows),
        )
}

pub(super) fn record_history(
    history: &mut Vec<HistoryEntry>,
    url: &str,
    title: &str,
    record_visit: bool,
) -> bool {
    let Some(clean) = safe_browser_url(url) else {
        return false;
    };
    let clean_title = title.trim();
    if let Some(first) = history.first_mut()
        && first.url == clean
    {
        if !clean_title.is_empty() && first.title != clean_title {
            first.title = clean_title.to_string();
            return true;
        }
        return false;
    }
    if !record_visit {
        return false;
    }
    history.retain(|entry| entry.url != clean);
    history.insert(
        0,
        HistoryEntry {
            url: clean,
            title: clean_title.to_string(),
        },
    );
    history.truncate(MAX_HISTORY);
    true
}

pub(super) fn load_history(path: &Path) -> Vec<HistoryEntry> {
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(entries) = serde_json::from_str::<Vec<HistoryEntry>>(&raw) else {
        return Vec::new();
    };
    let mut cleaned = Vec::new();
    for entry in entries {
        if let Some(url) = safe_browser_url(&entry.url)
            && !cleaned.iter().any(|item: &HistoryEntry| item.url == url)
        {
            cleaned.push(HistoryEntry {
                url,
                title: entry.title.trim().to_string(),
            });
            if cleaned.len() >= MAX_HISTORY {
                break;
            }
        }
    }
    cleaned
}

pub(super) fn save_history(path: &Path, history: &[HistoryEntry]) {
    let Ok(bytes) = serde_json::to_vec_pretty(history) else {
        return;
    };
    let tmp = path.with_extension("json.tmp");
    #[cfg(unix)]
    let written = {
        use std::io::Write as _;
        use std::os::unix::fs::OpenOptionsExt as _;
        fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .open(&tmp)
            .and_then(|mut file| file.write_all(&bytes))
    };
    #[cfg(not(unix))]
    let written = fs::write(&tmp, &bytes);
    if written.is_ok() {
        let _ = fs::rename(&tmp, path);
    }
}
