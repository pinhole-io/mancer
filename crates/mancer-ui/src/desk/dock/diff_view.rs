use super::panel::find_panel_by_name;
use super::*;

pub(super) fn open_or_focus_diff(
    area: &mut DockArea,
    desk: &Entity<Desk>,
    window: &mut Window,
    cx: &mut Context<DockArea>,
) {
    if let Some(id) = find_panel_by_name(area, DiffPanel::NAME, cx) {
        area.select_panel(id, window, cx);
        return;
    }
    let panel = cx.new(|cx| DiffPanel::new(desk.clone(), cx));
    area.add_panel_view(panel_handle(panel), DockPlacement::Center, None, window, cx);
}

pub(super) fn git_diff_view(desk: &mut Desk, cx: &mut Context<Desk>) -> AnyElement {
    let title = if desk.git.diff_title.is_empty() {
        "Diff".to_string()
    } else {
        desk.git.diff_title.clone()
    };
    let mut body = div()
        .size_full()
        .flex()
        .flex_col()
        .gap_3()
        .p_4()
        .child(div().text_sm().font_semibold().child(title));
    if !desk.git.diff_error.is_empty() {
        body = body.child(Alert::error("git-diff-error", desk.git.diff_error.clone()).small());
    }
    let mut hasher = DefaultHasher::new();
    desk.git.diff_text.hash(&mut hasher);
    desk.git.diff_title.hash(&mut hasher);
    let sig = hasher.finish();
    if sig != desk.git.diff_synced_sig {
        desk.git.diff_synced_sig = sig;
        if desk.git.diff_text.trim().is_empty() {
            desk.git
                .diff_state
                .update(cx, |state, cx| state.set_files(Vec::new(), cx));
            desk.git.diff_parse_error = None;
        } else {
            match DiffFile::parse_with(
                &desk.git.diff_text,
                DiffParseOptions::new().truncated_hunks(true),
            ) {
                Ok(files) if !files.is_empty() => {
                    desk.git
                        .diff_state
                        .update(cx, |state, cx| state.set_files(files, cx));
                    desk.git.diff_parse_error = None;
                }
                Ok(_) => {
                    desk.git
                        .diff_state
                        .update(cx, |state, cx| state.set_files(Vec::new(), cx));
                    desk.git.diff_parse_error = Some("No diff hunks found.".to_string());
                }
                Err(err) => {
                    desk.git
                        .diff_state
                        .update(cx, |state, cx| state.set_files(Vec::new(), cx));
                    desk.git.diff_parse_error = Some(err.to_string());
                }
            }
        }
    }
    let viewer: AnyElement = if desk.git.diff_text.trim().is_empty() {
        div()
            .p_3()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child("Select a changed file or a commit.")
            .into_any_element()
    } else if let Some(error) = desk.git.diff_parse_error.clone() {
        div()
            .p_3()
            .text_xs()
            .child(error)
            .child(desk.git.diff_text.clone())
            .into_any_element()
    } else {
        Diff::new(&desk.git.diff_state)
            .line_number(true)
            .syntax_highlight(true)
            .size_full()
            .into_any_element()
    };
    body.child(div().flex_1().min_h(px(0.)).w_full().child(viewer))
        .into_any_element()
}
