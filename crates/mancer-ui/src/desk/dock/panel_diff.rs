use super::diff_view::git_diff_view;
use super::plan::{plan_pane, plan_text_view};
use super::*;

impl Render for PlanPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.desk.update(cx, |desk, cx| {
            let target = desk.thread.target.clone();
            let plan = target
                .as_ref()
                .and_then(|source| desk.plans.get(source))
                .cloned()
                .unwrap_or_default();
            let view = plan_text_view(desk, target.as_ref(), &plan.body, cx);
            let busy = desk.is_current_busy();
            let combo = desk.build_combo.clone();
            let model_label = if desk.build_model.is_empty() {
                desk.model.clone()
            } else {
                desk.build_model.clone()
            };
            plan_pane(cx, &plan, view, combo, model_label, busy, target.is_some())
        })
    }
}

impl Panel for ChatPanel {
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some("Chat".into())
    }

    fn title(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = &self.desk.read(cx).preview;
        if title.is_empty() {
            "New thread".to_string()
        } else {
            title.clone()
        }
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }

    fn title_bar(&self, _: &App) -> bool {
        false
    }

    fn zoom_control(&self, _: &App) -> Option<PanelControl> {
        None
    }
}

impl Render for ChatPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.desk
            .update(cx, |desk, cx| desk.render_chat_panel(window, cx))
    }
}

impl Panel for DiffPanel {
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some("Diff".into())
    }

    fn title(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let desk = self.desk.read(cx);
        if desk.diff_source == DiffSource::Git {
            if desk.git.diff_title.is_empty() {
                return "Git Diff".to_string();
            }
            return format!("Diff: {}", desk.git.diff_title);
        }
        if let Some(id) = desk.review.review_id.as_deref()
            && let Some(row) = desk.review.reviews.iter().find(|r| r.id == id)
        {
            return format!("Diff: {}", row.branch);
        }
        "Review Diff".to_string()
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }

    fn zoom_control(&self, _: &App) -> Option<PanelControl> {
        None
    }
}

impl Render for DiffPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.desk.update(cx, |desk, cx| {
            if desk.diff_source == DiffSource::Git {
                return git_diff_view(desk, cx);
            }
            let Some(id) = desk.review.review_id.clone() else {
                return div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child("Select a review branch from Reviews to inspect its diff.")
                    .into_any_element();
            };
            let branch = desk
                .review
                .reviews
                .iter()
                .find(|r| r.id == id)
                .map(|r| r.branch.clone())
                .unwrap_or_else(|| id.clone());
            let accept_id = id.clone();
            let toss_id = id.clone();
            let mut body = div()
                .size_full()
                .flex()
                .flex_col()
                .gap_3()
                .p_4()
                .bg(cx.theme().background)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_sm()
                                .font_semibold()
                                .text_color(cx.theme().foreground)
                                .child(branch),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    button("diff-accept")
                                        .label("Accept")
                                        .small()
                                        .success()
                                        .on_click(cx.listener(move |desk, _, _, cx| {
                                            desk.accept_review(accept_id.clone());
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    button("diff-toss").label("Toss").small().danger().on_click(
                                        cx.listener(move |desk, _, _, cx| {
                                            desk.toss_review(toss_id.clone());
                                            cx.notify();
                                        }),
                                    ),
                                ),
                        ),
                );
            if !desk.review.review_error.is_empty() {
                body = body.child(
                    Alert::error("diff-review-error", desk.review.review_error.clone()).small(),
                );
            }

            let mut hasher = DefaultHasher::new();
            id.hash(&mut hasher);
            desk.review.review_diff.hash(&mut hasher);
            let sig = hasher.finish();
            if sig != desk.review.diff_synced_sig {
                desk.review.diff_synced_sig = sig;
                if desk.review.review_diff.trim().is_empty() {
                    desk.review
                        .diff_state
                        .update(cx, |state, cx| state.set_files(Vec::new(), cx));
                    desk.review.diff_parse_error = None;
                } else {
                    match DiffFile::parse_with(
                        &desk.review.review_diff,
                        DiffParseOptions::new().truncated_hunks(true),
                    ) {
                        Ok(files) if !files.is_empty() => {
                            desk.review
                                .diff_state
                                .update(cx, |state, cx| state.set_files(files, cx));
                            desk.review.diff_parse_error = None;
                        }
                        Ok(_) => {
                            desk.review
                                .diff_state
                                .update(cx, |state, cx| state.set_files(Vec::new(), cx));
                            desk.review.diff_parse_error = Some("No diff hunks found.".to_string());
                        }
                        Err(err) => {
                            desk.review
                                .diff_state
                                .update(cx, |state, cx| state.set_files(Vec::new(), cx));
                            desk.review.diff_parse_error = Some(err.to_string());
                        }
                    }
                }
            }

            let viewer: gpui::AnyElement = if desk.review.review_diff.trim().is_empty()
                || desk.review.diff_parse_error.is_some()
            {
                review_diff_body(&id, &desk.review.review_diff, cx)
            } else {
                Diff::new(&desk.review.diff_state)
                    .line_number(true)
                    .syntax_highlight(true)
                    .size_full()
                    .into_any_element()
            };

            body.child(div().flex_1().min_h(px(0.)).w_full().child(viewer))
                .into_any_element()
        })
    }
}

impl FilesPanel {
    pub(super) fn heading(&self, cx: &App) -> String {
        let root = self.desk.read(cx).tree.root.trim();
        if root.is_empty() {
            return "Files".to_string();
        }
        std::path::Path::new(root)
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| !name.is_empty())
            .unwrap_or(root)
            .to_string()
    }
}

impl Panel for FilesPanel {
    fn tab_name(&self, cx: &App) -> Option<SharedString> {
        Some(self.heading(cx).into())
    }

    fn title(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.heading(cx)
    }

    fn title_suffix(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        Some(
            h_flex()
                .items_center()
                .gap_1()
                .child(
                    icon_button("tree-refresh")
                        .icon(IconName::RotateCw)
                        .xsmall()
                        .ghost()
                        .tooltip("Refresh")
                        .on_click(cx.listener(|panel, _, _, cx| {
                            panel.desk.update(cx, |desk, cx| {
                                desk.refresh_tree(cx);
                                cx.notify();
                            });
                        })),
                )
                .child(
                    icon_button("code-pane-close")
                        .icon(IconName::Close)
                        .xsmall()
                        .ghost()
                        .tooltip("Close")
                        .on_click(cx.listener(|panel, _, _, cx| {
                            panel.desk.update(cx, |desk, cx| desk.close_code(cx));
                        })),
                ),
        )
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }

    fn zoom_control(&self, _: &App) -> Option<PanelControl> {
        None
    }
}

impl Render for FilesPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.desk.update(cx, |desk, cx| {
            if desk.active_folder().is_none() {
                return div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("No host folder attached.")
                    .into_any_element();
            }
            crate::workspace::file_tree(cx, &desk.tree).into_any_element()
        })
    }
}

impl TerminalPanel {
    /// Shell label and live flag for the single panel header. `None` without a folder.
    pub(super) fn header_status(&self, cx: &App) -> Option<(SharedString, bool)> {
        let desk = self.desk.read(cx);
        desk.active_folder()?;
        let terminal = desk.terminal.read(cx);
        Some((terminal.chrome_label(), terminal.is_live()))
    }
}
