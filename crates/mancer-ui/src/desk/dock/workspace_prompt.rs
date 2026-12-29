use super::diff_view::open_or_focus_diff;
use super::panel::find_panel_by_name;
use super::plan::open_or_focus_browser;
use super::*;

impl MancerWorkspace {
    pub(in super::super) fn new(
        desk: Entity<Desk>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_with_layout(desk, true, window, cx)
    }
}

impl MancerWorkspace {
    pub(super) fn open_code_surface(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.desk.update(cx, |desk, cx| {
            desk.code_open = true;
            if desk.active_folder().is_some() {
                desk.sync_code_folder();
            }
            cx.notify();
        });
        self.sync_docks_from_desk(window, cx);
        self.show_surface(FilesPanel::NAME, window, cx);
    }

    pub(super) fn open_terminal_surface(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.desk.update(cx, |desk, cx| {
            desk.terminal_open = true;
            if desk.terminal_folder().is_some() {
                desk.terminal.update(cx, |term, cx| term.open_if_needed(cx));
            }
            cx.notify();
        });
        self.sync_docks_from_desk(window, cx);
        self.show_surface(TerminalPanel::NAME, window, cx);
    }

    pub(super) fn open_git_surface(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.desk.update(cx, |desk, cx| {
            desk.git_open = true;
            if desk.active_folder().is_some() {
                desk.refresh_git();
            }
            cx.notify();
        });
        self.sync_docks_from_desk(window, cx);
        self.show_surface(GitPanel::NAME, window, cx);
    }

    pub(super) fn open_browser_surface(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let desk = self.desk.clone();
        self.dock_area.update(cx, |area, cx| {
            open_or_focus_browser(area, &desk, window, cx);
        });
        self.close_surface_menu(cx);
    }

    pub(super) fn open_diff_surface(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let desk = self.desk.clone();
        self.dock_area.update(cx, |area, cx| {
            open_or_focus_diff(area, &desk, window, cx);
        });
        self.close_surface_menu(cx);
    }

    pub(super) fn show_surface(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let id = {
            let area = self.dock_area.read(cx);
            find_panel_by_name(area, name, cx)
        };
        if let Some(id) = id {
            self.dock_area.update(cx, |area, cx| {
                area.select_panel(id, window, cx);
            });
        }
        self.close_surface_menu(cx);
    }

    pub(super) fn close_surface_menu(&mut self, cx: &mut Context<Self>) {
        self.desk.update(cx, |desk, cx| {
            desk.surface_open = false;
            cx.notify();
        });
    }
}

pub(super) fn feature_off(sentence: &'static str) -> AnyElement {
    div().p_3().text_sm().child(sentence).into_any_element()
}

pub(super) fn set_dock_open(
    area: &mut DockArea,
    placement: DockPlacement,
    open: bool,
    window: &mut Window,
    cx: &mut Context<DockArea>,
) {
    if area.is_dock_open(placement) != open {
        area.toggle_dock(placement, window, cx);
    }
}

pub(super) fn open_or_focus_settings(
    area: &mut DockArea,
    desk: &Entity<Desk>,
    window: &mut Window,
    cx: &mut Context<DockArea>,
) {
    desk.update(cx, |desk, cx| {
        if desk.section == super::super::settings::Section::Voice {
            desk.refresh_voice_devices(cx);
        }
    });
    if let Some(id) = find_panel_by_name(area, SettingsPanel::NAME, cx) {
        area.select_panel(id, window, cx);
        return;
    }
    let panel = cx.new(|cx| SettingsPanel::new(desk.clone(), cx));
    area.add_panel_view(panel_handle(panel), DockPlacement::Center, None, window, cx);
}

pub(in super::super) fn build_prompt(plan: &ThreadPlan) -> String {
    let mut text = if plan.title.trim().is_empty() {
        "Implement the plan.".to_string()
    } else {
        format!("Implement the plan \"{}\".", plan.title.trim())
    };
    for step in &plan.steps {
        let content = step.content.trim();
        if content.is_empty() {
            continue;
        }
        text.push('\n');
        text.push_str("- ");
        text.push_str(content);
    }
    text
}
