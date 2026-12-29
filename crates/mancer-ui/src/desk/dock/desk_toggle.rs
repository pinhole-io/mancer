use super::diff_view::open_or_focus_diff;
use super::layout::{layout_path, save_layout_state};
use super::panel::{
    apply_workspace_panels, find_file_panel, find_panel_by_name, sync_feature_panels,
};
use super::plan::{open_browser_at, open_or_focus_plan};
use super::workspace_prompt::open_or_focus_settings;
use super::*;

impl MancerWorkspace {
    pub(super) fn on_desk_event(
        &mut self,
        event: &DeskEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            DeskEvent::SyncDocks => {
                self.sync_docks_from_desk(window, cx);
            }
            DeskEvent::SyncFeatures => {
                let desk = self.desk.clone();
                self.dock_area.update(cx, |area, cx| {
                    sync_feature_panels(area, &desk, window, cx);
                });
            }
            DeskEvent::OpenSettings => {
                let desk = self.desk.clone();
                self.dock_area.update(cx, |area, cx| {
                    open_or_focus_settings(area, &desk, window, cx);
                });
            }
            DeskEvent::CloseSettings => {
                self.dock_area.update(cx, |area, cx| {
                    if let Some(id) = find_panel_by_name(area, ChatPanel::NAME, cx) {
                        area.select_panel(id, window, cx);
                    }
                });
            }
            DeskEvent::OpenDiff => {
                let desk = self.desk.clone();
                self.dock_area.update(cx, |area, cx| {
                    open_or_focus_diff(area, &desk, window, cx);
                });
            }
            DeskEvent::OpenPlan => {
                let desk = self.desk.clone();
                self.dock_area.update(cx, |area, cx| {
                    open_or_focus_plan(area, &desk, window, cx);
                });
            }
            DeskEvent::ShowChat => {
                self.dock_area.update(cx, |area, cx| {
                    if let Some(id) = find_panel_by_name(area, ChatPanel::NAME, cx) {
                        area.select_panel(id, window, cx);
                    }
                });
            }
            DeskEvent::OpenFile(path) => {
                let desk = self.desk.clone();
                let path = path.clone();
                self.dock_area.update(cx, |area, cx| {
                    open_or_focus_file(area, &desk, &path, window, cx);
                });
            }
            DeskEvent::OpenPreview(url) => {
                let desk = self.desk.clone();
                let url = url.clone();
                self.dock_area.update(cx, |area, cx| {
                    open_browser_at(area, &desk, &url, window, cx);
                });
            }
            DeskEvent::CloseDialog => {
                window.close_dialog(cx);
            }
            DeskEvent::NotifySuccess(message) => {
                window.push_notification(Notification::success(message.clone()), cx);
            }
            DeskEvent::NotifyError(message) => {
                window.push_notification(Notification::error(message.clone()), cx);
            }
            DeskEvent::SystemNotice(notice) => {
                let desk = self.desk.clone();
                let target = notice.target.clone();
                let item = Notification::new()
                    .id1::<SystemNoticeTag>(SharedString::from(notice.id.clone()))
                    .title(notice.title.clone())
                    .message(notice.body.clone())
                    .system()
                    .on_click(move |_, window, cx| {
                        window.activate_window();
                        let _ = crate::instance::raise_via_compositor();
                        if let Some(target) = target.clone() {
                            desk.update(cx, |desk, cx| {
                                desk.open_target(mancer_protocol::OpenTarget::from(target), None);
                                cx.emit(DeskEvent::ShowChat);
                                cx.notify();
                            });
                        }
                    });
                window.push_notification(item, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn on_dock_toggle(
        &mut self,
        area: Entity<DockArea>,
        event: &DockToggleEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let placement = event.placement();
        let open = event.is_open();
        let (has_folder, has_terminal_folder, code_open, git_open, terminal_open) = {
            let desk = self.desk.read(cx);
            (
                desk.active_folder().is_some(),
                desk.terminal_folder().is_some(),
                desk.code_open,
                desk.git_open,
                desk.terminal_open,
            )
        };
        match placement {
            DockPlacement::Right => {
                if open && !has_folder && !code_open && !git_open {
                    area.update(cx, |area, cx| {
                        set_dock_open(area, DockPlacement::Right, false, window, cx);
                    });
                    return;
                }
                self.desk.update(cx, |desk, cx| {
                    if !open {
                        desk.code_open = false;
                        desk.git_open = false;
                    } else if desk.active_folder().is_some() {
                        if !desk.code_open && !desk.git_open {
                            desk.code_open = true;
                            desk.sync_code_folder();
                        } else if desk.code_open {
                            desk.sync_code_folder();
                        }
                        if desk.git_open {
                            desk.refresh_git();
                        }
                    }
                    cx.notify();
                });
                area.update(cx, |area, cx| {
                    apply_workspace_panels(area, &self.desk, window, cx);
                });
            }
            DockPlacement::Bottom => {
                if open && !has_terminal_folder && !terminal_open {
                    area.update(cx, |area, cx| {
                        set_dock_open(area, DockPlacement::Bottom, false, window, cx);
                    });
                    return;
                }
                self.desk.update(cx, |desk, cx| {
                    if desk.terminal_folder().is_some() {
                        desk.terminal_open = open;
                        if open {
                            desk.terminal.update(cx, |term, cx| term.open_if_needed(cx));
                        }
                    } else if !open {
                        desk.terminal_open = false;
                    }
                    cx.notify();
                });
            }
            DockPlacement::Left | DockPlacement::Center => {}
        }
    }

    pub(super) fn sync_docks_from_desk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dock_area.update(cx, |area, cx| {
            apply_workspace_panels(area, &self.desk, window, cx);
            // A dock stays open only while it still holds a panel. Dragging the
            // last panel out closes the empty dock instead of snapping it back.
            let want_right = !area.is_empty(DockPlacement::Right, cx);
            let want_bottom = !area.is_empty(DockPlacement::Bottom, cx);
            set_dock_open(area, DockPlacement::Right, want_right, window, cx);
            set_dock_open(area, DockPlacement::Bottom, want_bottom, window, cx);
        });
    }

    pub(super) fn schedule_save(&mut self, area: Entity<DockArea>, cx: &mut Context<Self>) {
        self.save_task = Some(cx.spawn(async move |_, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(250))
                .await;
            let state = cx.update(|cx| area.read(cx).dump(cx));
            if let Some(path) = layout_path() {
                let _ = save_layout_state(&path, &state);
            }
        }));
    }

    pub(super) fn on_toggle_code(
        &mut self,
        action: &ToggleCode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.desk.update(cx, |desk, cx| {
            desk.toggle_code(action, window, cx);
        });
        self.sync_docks_from_desk(window, cx);
    }

    pub(super) fn on_toggle_terminal(
        &mut self,
        action: &ToggleTerminal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.desk.update(cx, |desk, cx| {
            desk.toggle_terminal(action, window, cx);
        });
        self.sync_docks_from_desk(window, cx);
    }

    pub(super) fn on_toggle_git(
        &mut self,
        action: &ToggleGit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.desk.update(cx, |desk, cx| {
            desk.toggle_git(action, window, cx);
        });
        self.sync_docks_from_desk(window, cx);
    }
}

pub(super) fn surface_row(
    id: &'static str,
    icon: AssetIcon,
    label: &'static str,
    shortcut: Option<Kbd>,
    open: bool,
    hovered: bool,
    cx: &App,
) -> Stateful<Div> {
    let color = cx.theme().foreground;
    div()
        .id(id)
        .h(px(32.))
        .px_2()
        .rounded(cx.theme().radius)
        .flex()
        .items_center()
        .gap_2()
        .text_sm()
        .text_color(color)
        .cursor_pointer()
        .when(hovered, |row| row.bg(cx.theme().list_hover))
        .child(Icon::from(icon).xsmall().text_color(color))
        .child(div().flex_1().min_w(px(0.)).truncate().child(label))
        .when(open, |row| {
            row.child(Icon::new(IconName::Check).xsmall().text_color(color))
        })
        .when_some(shortcut, |row, kbd| row.child(kbd))
}

pub(super) fn open_listed_surface(
    workspace: gpui_kit::WeakEntity<MancerWorkspace>,
    open: fn(&mut MancerWorkspace, &mut Window, &mut Context<MancerWorkspace>),
) -> impl Fn(&mut Window, &mut App) + 'static {
    move |window, cx| {
        let Some(workspace) = workspace.upgrade() else {
            return;
        };
        workspace.update(cx, |workspace, cx| open(workspace, window, cx));
    }
}

pub(super) fn bind_surface_row(
    row: Stateful<Div>,
    on_pick: impl Fn(&mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    // Capture runs before the side surface can take the click.
    row.capture_any_mouse_down(move |event, window, cx| {
        if event.button != MouseButton::Left {
            return;
        }
        on_pick(window, cx);
        cx.stop_propagation();
    })
}

pub(super) fn open_or_focus_file(
    area: &mut DockArea,
    desk: &Entity<Desk>,
    path: &str,
    window: &mut Window,
    cx: &mut Context<DockArea>,
) {
    if path.is_empty() {
        return;
    }
    if let Some(id) = find_file_panel(area, path, cx) {
        area.select_panel(id, window, cx);
        return;
    }
    let folder = desk.read(cx).active_folder().unwrap_or("").to_string();
    let panel = cx.new(|cx| FilePanel::new(desk.clone(), path.to_string(), folder, cx));
    area.add_panel_view(panel_handle(panel), DockPlacement::Center, None, window, cx);
}

pub(super) fn file_tab_state(info: &PanelInfo) -> (String, String) {
    let PanelInfo::Panel(value) = info else {
        return (String::new(), String::new());
    };
    let path = value
        .get("path")
        .and_then(|item| item.as_str())
        .unwrap_or("");
    let folder = value
        .get("folder")
        .and_then(|item| item.as_str())
        .unwrap_or("");
    (path.to_string(), folder.to_string())
}

#[cfg(unix)]
pub(super) fn write_private_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(bytes)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    file.sync_all()
}

#[cfg(not(unix))]
pub(super) fn write_private_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}
