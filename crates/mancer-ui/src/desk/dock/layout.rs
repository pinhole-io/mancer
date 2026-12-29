#[cfg(unix)]
use super::desk_toggle::write_private_file;
#[cfg(not(unix))]
use super::desk_toggle::write_private_file;
use super::panel::{apply_workspace_panels, panel_is_showing};
use super::types::MancerDockRenderer;
use super::workspace_prompt::open_or_focus_settings;
use super::*;

impl MancerWorkspace {
    pub(in super::super) fn new_with_layout(
        desk: Entity<Desk>,
        restore_saved: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut skin_slot: Option<Rc<DockSkin>> = None;
        let dock_area = cx.new(|cx| {
            let skin = DockSkin::new(cx);
            let renderer = Rc::new(MancerDockRenderer {
                inner: skin.clone(),
            });
            skin_slot = Some(skin);
            DockArea::new("mancer-desk", Some(LAYOUT_VERSION), window, cx).with_renderer(renderer)
        });
        if let Some(dock_skin) = skin_slot {
            dock_skin.set_panel_style(PanelStyle::Auto, cx);
            dock_skin.set_close_button_visible(true, cx);
            dock_skin.set_collapsed_tab_bar_visible(false, cx);
        }

        let restored = restore_saved
            && layout_path()
                .as_deref()
                .and_then(load_layout_state)
                .is_some_and(|state| {
                    dock_area
                        .update(cx, |area, cx| area.load(state, window, cx))
                        .is_ok()
                });
        if !restored {
            dock_area.update(cx, |area, cx| {
                build_default_layout(area, &desk, window, cx);
            });
        }

        // Enforce folder guards on startup and sync initial Desk flags.
        let (has_folder, has_terminal_folder, start_settings) = {
            let read = desk.read(cx);
            (
                read.active_folder().is_some(),
                read.terminal_folder().is_some(),
                read.pane == Pane::Settings,
            )
        };
        dock_area.update(cx, |area, cx| {
            if !has_folder {
                set_dock_open(area, DockPlacement::Right, false, window, cx);
            }
            if !has_terminal_folder {
                set_dock_open(area, DockPlacement::Bottom, false, window, cx);
            }
            if start_settings {
                open_or_focus_settings(area, &desk, window, cx);
            }
        });
        desk.update(cx, |desk, cx| {
            let area = dock_area.read(cx);
            desk.code_open = has_folder && panel_is_showing(area, FilesPanel::NAME, cx);
            desk.git_open = has_folder && panel_is_showing(area, GitPanel::NAME, cx);
            desk.terminal_open =
                has_terminal_folder && panel_is_showing(area, TerminalPanel::NAME, cx);
            if desk.code_open {
                desk.sync_code_folder();
            }
            if desk.git_open {
                desk.refresh_git();
            }
            if desk.terminal_open {
                desk.terminal.update(cx, |term, cx| term.open_if_needed(cx));
            }
        });
        dock_area.update(cx, |area, cx| {
            apply_workspace_panels(area, &desk, window, cx);
        });

        let mut subscriptions = Vec::new();
        subscriptions.push(cx.observe(&desk, |_, _, cx| {
            cx.notify();
        }));
        subscriptions.push(cx.subscribe_in(
            &desk,
            window,
            |this, _, event: &DeskEvent, window, cx| {
                this.on_desk_event(event, window, cx);
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &dock_area,
            window,
            |this, area, event: &DockEvent, _, cx| {
                if matches!(event, DockEvent::LayoutChanged) {
                    this.schedule_save(area.clone(), cx);
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &dock_area,
            window,
            |this, area, event: &DockToggleEvent, window, cx| {
                this.on_dock_toggle(area.clone(), event, window, cx);
            },
        ));
        let quit_area = dock_area.downgrade();
        subscriptions.push(cx.on_app_quit(move |_, cx| {
            let state = quit_area.read_with(cx, |area, cx| area.dump(cx)).ok();
            async move {
                if let Some(state) = state
                    && let Some(path) = layout_path()
                {
                    let _ = save_layout_state(&path, &state);
                }
            }
        }));

        let workspace = cx.entity().downgrade();
        let surface = cx.new({
            let desk = desk.clone();
            let dock_area = dock_area.clone();
            move |cx| {
                let _observe = cx.observe(&desk, |_, _, cx| cx.notify());
                SurfaceList {
                    desk,
                    dock_area,
                    workspace,
                    hovered: None,
                    _observe,
                }
            }
        });

        Self {
            desk,
            dock_area,
            surface,
            save_task: None,
            _subscriptions: subscriptions,
        }
    }

    pub(super) fn on_reset_layout(
        &mut self,
        _: &ResetLayout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reset_layout(window, cx);
    }

    pub(super) fn reset_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = layout_path() {
            let _ = fs::remove_file(path);
        }
        self.desk.update(cx, |desk, cx| {
            desk.code_open = false;
            desk.terminal_open = false;
            desk.git_open = false;
            desk.pane = Pane::Chat;
            cx.notify();
        });
        let desk = self.desk.clone();
        self.dock_area.update(cx, |area, cx| {
            build_default_layout(area, &desk, window, cx);
        });
        cx.notify();
    }
}

pub(super) fn build_default_layout(
    area: &mut DockArea,
    desk: &Entity<Desk>,
    window: &mut Window,
    cx: &mut Context<DockArea>,
) {
    let threads_panel = cx.new(|cx| ThreadsPanel::new(desk.clone(), cx));
    let reviews_panel = cx.new(|cx| ReviewsPanel::new(desk.clone(), cx));
    let jobs_panel = cx.new(|cx| JobsPanel::new(desk.clone(), cx));
    let services_panel = cx.new(|cx| ServicesPanel::new(desk.clone(), cx));
    let chat_panel = cx.new(|cx| ChatPanel::new(desk.clone(), cx));
    let files_panel = cx.new(|cx| FilesPanel::new(desk.clone(), cx));
    let terminal_panel = cx.new(|cx| TerminalPanel::new(desk.clone(), cx));

    let center_layout = DockLayout::tabs().panel_view(panel_handle(chat_panel), cx);
    let left_layout = DockLayout::v_split()
        .child(
            DockLayout::tabs().panel_view(panel_handle(threads_panel), cx),
            Some(px(THREADS_SPLIT_HEIGHT)),
        )
        .child(
            DockLayout::tabs()
                .panel_view(panel_handle(reviews_panel), cx)
                .panel_view(panel_handle(jobs_panel), cx)
                .panel_view(panel_handle(services_panel), cx),
            Some(px(OPS_SPLIT_HEIGHT)),
        );
    let right_layout = DockLayout::tabs().panel_view(panel_handle(files_panel), cx);
    let bottom_layout = DockLayout::tabs().panel_view(panel_handle(terminal_panel), cx);

    area.set_center(center_layout, window, cx);
    area.set_dock(DockPlacement::Left, left_layout, window, cx);
    area.set_dock_size(DockPlacement::Left, px(LEFT_DOCK_WIDTH), window, cx);
    area.set_dock_collapsible(DockPlacement::Left, true, window, cx);

    area.set_dock(DockPlacement::Right, right_layout, window, cx);
    area.set_dock_size(DockPlacement::Right, px(RIGHT_DOCK_WIDTH), window, cx);
    area.set_dock_collapsible(DockPlacement::Right, true, window, cx);
    set_dock_open(area, DockPlacement::Right, false, window, cx);

    area.set_dock(DockPlacement::Bottom, bottom_layout, window, cx);
    area.set_dock_size(DockPlacement::Bottom, px(BOTTOM_DOCK_HEIGHT), window, cx);
    area.set_dock_collapsible(DockPlacement::Bottom, true, window, cx);
    set_dock_open(area, DockPlacement::Bottom, false, window, cx);
}

pub(super) fn layout_path() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("MANCER_HOME") {
        return Some(PathBuf::from(dir).join("layout.json"));
    }
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".mancer").join("layout.json"))
}

pub(super) fn load_layout_state(path: &Path) -> Option<DockAreaState> {
    let raw = fs::read_to_string(path).ok()?;
    let state: DockAreaState = serde_json::from_str(&raw).ok()?;
    if state.version != Some(LAYOUT_VERSION) {
        return None;
    }
    Some(state)
}

pub(super) fn save_layout_state(path: &Path, state: &DockAreaState) -> std::io::Result<()> {
    let Some(parent) = path.parent() else {
        return Ok(());
    };
    ensure_private_dir(parent)?;
    let bytes = serde_json::to_vec_pretty(state)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    let tmp = path.with_extension("json.tmp");
    write_private_file(&tmp, &bytes)?;
    fs::rename(&tmp, path)
}

#[cfg(unix)]
pub(super) fn ensure_private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
    if !dir.exists() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
    } else {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

#[cfg(not(unix))]
pub(super) fn ensure_private_dir(dir: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dir)
}
