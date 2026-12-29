use super::desk_toggle::{bind_surface_row, open_listed_surface, surface_row};
use super::panel::find_panel_by_name;
use super::types::SurfaceRow;
use super::*;

pub(super) struct SurfaceList {
    pub(super) desk: Entity<Desk>,
    pub(super) dock_area: Entity<DockArea>,
    pub(super) workspace: gpui_kit::WeakEntity<MancerWorkspace>,
    pub(super) hovered: Option<SurfaceRow>,
    pub(super) _observe: Subscription,
}

impl Render for SurfaceList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let desk = self.desk.clone();
        let dock = self.dock_area.clone();
        let workspace = self.workspace.clone();
        let (code_on, term_on, git_on) = {
            let state = desk.read(cx);
            (state.code_open, state.terminal_open, state.git_open)
        };
        let diff_on = {
            let area = dock.read(cx);
            find_panel_by_name(area, DiffPanel::NAME, cx).is_some()
        };
        let browser_on = {
            let area = dock.read(cx);
            find_panel_by_name(area, BrowserPanel::NAME, cx).is_some()
        };

        let hovered = self.hovered;
        let code = bind_surface_row(
            surface_row(
                "surface-code",
                AssetIcon::Code,
                "Code",
                Kbd::global_binding_for_action(&ToggleCode, window),
                code_on,
                hovered == Some(SurfaceRow::Code),
                cx,
            ),
            open_listed_surface(workspace.clone(), MancerWorkspace::open_code_surface),
        )
        .on_hover(cx.listener(|this, on, _, cx| {
            this.hover_row(SurfaceRow::Code, *on, cx);
        }));
        let terminal = bind_surface_row(
            surface_row(
                "surface-terminal",
                AssetIcon::SquareTerminal,
                "Terminal",
                Kbd::global_binding_for_action(&ToggleTerminal, window),
                term_on,
                hovered == Some(SurfaceRow::Terminal),
                cx,
            ),
            open_listed_surface(workspace.clone(), MancerWorkspace::open_terminal_surface),
        )
        .on_hover(cx.listener(|this, on, _, cx| {
            this.hover_row(SurfaceRow::Terminal, *on, cx);
        }));
        let git = bind_surface_row(
            surface_row(
                "surface-git",
                AssetIcon::GitBranch,
                "Git",
                Kbd::global_binding_for_action(&ToggleGit, window),
                git_on,
                hovered == Some(SurfaceRow::Git),
                cx,
            ),
            open_listed_surface(workspace.clone(), MancerWorkspace::open_git_surface),
        )
        .on_hover(cx.listener(|this, on, _, cx| {
            this.hover_row(SurfaceRow::Git, *on, cx);
        }));
        let diff = bind_surface_row(
            surface_row(
                "surface-diff",
                AssetIcon::FileDiff,
                "Diff",
                None,
                diff_on,
                hovered == Some(SurfaceRow::Diff),
                cx,
            ),
            open_listed_surface(workspace.clone(), MancerWorkspace::open_diff_surface),
        )
        .on_hover(cx.listener(|this, on, _, cx| {
            this.hover_row(SurfaceRow::Diff, *on, cx);
        }));
        let browser = bind_surface_row(
            surface_row(
                "surface-browser",
                AssetIcon::Globe,
                "Browser",
                None,
                browser_on,
                hovered == Some(SurfaceRow::Browser),
                cx,
            ),
            open_listed_surface(workspace.clone(), MancerWorkspace::open_browser_surface),
        )
        .on_hover(cx.listener(|this, on, _, cx| {
            this.hover_row(SurfaceRow::Browser, *on, cx);
        }));

        let heading = desk
            .read(cx)
            .active_folder()
            .and_then(|folder| {
                Path::new(folder)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(|name| format!("On {name}"))
            })
            .unwrap_or_else(|| "Panels".to_string());
        div()
            .w(px(240.))
            .flex_shrink_0()
            .h_full()
            .bg(cx.theme().sidebar)
            .border_l_1()
            .border_color(cx.theme().border)
            .flex()
            .flex_col()
            .pt_3()
            .px_2()
            .gap_1()
            .child(
                div()
                    .px_2()
                    .pb_1()
                    .truncate()
                    .text_xs()
                    .font_medium()
                    .text_color(cx.theme().muted_foreground)
                    .child(heading),
            )
            .child(code)
            .child(terminal)
            .child(git)
            .child(diff)
            .child(browser)
    }
}

impl SurfaceList {
    /// Paint the row background from state. A style-only hover waits until a
    /// later frame, which is the delay on these rows.
    pub(super) fn hover_row(&mut self, row: SurfaceRow, on: bool, cx: &mut Context<Self>) {
        let next = if on {
            Some(row)
        } else if self.hovered == Some(row) {
            None
        } else {
            return;
        };
        if self.hovered == next {
            return;
        }
        self.hovered = next;
        cx.notify();
        // The list's own notify can miss the window. The workspace is the
        // view the other hovers already invalidate.
        let _ = self.workspace.update(cx, |_, cx| cx.notify());
    }
}
