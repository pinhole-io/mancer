//! `DockArea` workspace shell, dockable panels, and persisted layout state.

use std::cell::Cell;
use std::fs::{self, OpenOptions};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::base::{LogicalStyledExt as _, ResizeHandleContext};
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::diff::{Diff, DiffFile, DiffParseOptions};
use gpui_kit::component::dock::{
    AnyDrag, BasePanel, BasePanelView, DockArea, DockAreaRenderer, DockAreaState, DockContext,
    DockEvent, DockLayout, DockPlacement, DockSkin, DockToggleEvent, DragPanel, DropIndicator,
    NodeId, Panel, PanelControl, PanelEvent, PanelHandle, PanelId, PanelState, PanelStyle,
    TabGroupContext, TabGroupRenderer, panel_handle, register_panel,
};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Selectable as _, Sizable as _, StyledExt as _,
    h_flex,
};
use gpui_kit::{
    AnyElement, AnyView, App, AppContext as _, Axis, Context, Div, Empty, Entity, EventEmitter,
    FocusHandle, Focusable, Global, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Pixels, Render, ScrollHandle, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div,
    prelude::FluentBuilder as _, px, rems, size,
};

use super::pane::{PaneToggles, thread_head};
use super::rail::{
    JobView, RailList, ReviewView, ServiceView, job_pane_body, review_diff_body, review_pane_body,
    target_short_label, threads_panel_body,
};
use super::services::service_pane_body;
use super::settings::{self, Pane};
use super::{Desk, DeskEvent, DiffSource, ResetLayout, ToggleCode, ToggleGit, ToggleTerminal};

const LAYOUT_VERSION: usize = 1;
const LEFT_DOCK_WIDTH: f32 = 260.;
const RIGHT_DOCK_WIDTH: f32 = 620.;
const BOTTOM_DOCK_HEIGHT: f32 = 220.;
const THREADS_SPLIT_HEIGHT: f32 = 420.;
const OPS_SPLIT_HEIGHT: f32 = 240.;
const FILES_SPLIT_WIDTH: f32 = 220.;
const EDITOR_SPLIT_WIDTH: f32 = 400.;
const GIT_SPLIT_WIDTH: f32 = 280.;

pub(super) struct DeskGlobal(pub(super) Entity<Desk>);

impl Global for DeskGlobal {}

pub(super) fn register_all_panels(cx: &mut App) {
    register_panel(cx, ThreadsPanel::NAME, |_, _, cx| {
        let desk = cx.global::<DeskGlobal>().0.clone();
        panel_handle(cx.new(|cx| ThreadsPanel::new(desk, cx)))
    });
    register_panel(cx, ReviewsPanel::NAME, |_, _, cx| {
        let desk = cx.global::<DeskGlobal>().0.clone();
        panel_handle(cx.new(|cx| ReviewsPanel::new(desk, cx)))
    });
    register_panel(cx, JobsPanel::NAME, |_, _, cx| {
        let desk = cx.global::<DeskGlobal>().0.clone();
        panel_handle(cx.new(|cx| JobsPanel::new(desk, cx)))
    });
    register_panel(cx, ServicesPanel::NAME, |_, _, cx| {
        let desk = cx.global::<DeskGlobal>().0.clone();
        panel_handle(cx.new(|cx| ServicesPanel::new(desk, cx)))
    });
    register_panel(cx, ChatPanel::NAME, |_, _, cx| {
        let desk = cx.global::<DeskGlobal>().0.clone();
        panel_handle(cx.new(|cx| ChatPanel::new(desk, cx)))
    });
    register_panel(cx, SettingsPanel::NAME, |_, _, cx| {
        let desk = cx.global::<DeskGlobal>().0.clone();
        panel_handle(cx.new(|cx| SettingsPanel::new(desk, cx)))
    });
    register_panel(cx, DiffPanel::NAME, |_, _, cx| {
        let desk = cx.global::<DeskGlobal>().0.clone();
        panel_handle(cx.new(|cx| DiffPanel::new(desk, cx)))
    });
    register_panel(cx, FilesPanel::NAME, |_, _, cx| {
        let desk = cx.global::<DeskGlobal>().0.clone();
        panel_handle(cx.new(|cx| FilesPanel::new(desk, cx)))
    });
    register_panel(cx, EditorPanel::NAME, |_, _, cx| {
        let desk = cx.global::<DeskGlobal>().0.clone();
        panel_handle(cx.new(|cx| EditorPanel::new(desk, cx)))
    });
    register_panel(cx, TerminalPanel::NAME, |_, _, cx| {
        let desk = cx.global::<DeskGlobal>().0.clone();
        panel_handle(cx.new(|cx| TerminalPanel::new(desk, cx)))
    });
    register_panel(cx, GitPanel::NAME, |_, _, cx| {
        let desk = cx.global::<DeskGlobal>().0.clone();
        panel_handle(cx.new(|cx| GitPanel::new(desk, cx)))
    });
}

pub(super) struct MancerWorkspace {
    desk: Entity<Desk>,
    dock_area: Entity<DockArea>,
    save_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl MancerWorkspace {
    pub(super) fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::new_with_layout(desk, true, window, cx)
    }

    pub(super) fn new_with_layout(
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

        // Enforce active_folder guard on startup and sync initial Desk flags.
        let (has_folder, start_settings) = {
            let read = desk.read(cx);
            (read.active_folder().is_some(), read.pane == Pane::Settings)
        };
        dock_area.update(cx, |area, cx| {
            if !has_folder {
                set_dock_open(area, DockPlacement::Right, false, window, cx);
                set_dock_open(area, DockPlacement::Bottom, false, window, cx);
            }
            if start_settings {
                open_or_focus_settings(area, &desk, window, cx);
            }
        });
        let (right_open, bottom_open, has_files, has_git) = {
            let area = dock_area.read(cx);
            (
                area.is_dock_open(DockPlacement::Right),
                area.is_dock_open(DockPlacement::Bottom),
                find_panel_by_name(area, FilesPanel::NAME, cx).is_some(),
                find_panel_by_name(area, GitPanel::NAME, cx).is_some(),
            )
        };
        desk.update(cx, |desk, cx| {
            desk.code_open = has_folder && right_open && (has_files || !has_git);
            desk.git_open = has_folder && right_open && has_git;
            desk.terminal_open = has_folder && bottom_open;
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
            apply_right_layout(area, &desk, window, cx);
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

        Self {
            desk,
            dock_area,
            save_task: None,
            _subscriptions: subscriptions,
        }
    }

    fn on_desk_event(&mut self, event: &DeskEvent, window: &mut Window, cx: &mut Context<Self>) {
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
            DeskEvent::CloseDialog => {
                window.close_dialog(cx);
            }
            DeskEvent::NotifySuccess(message) => {
                window.push_notification(Notification::success(message.clone()), cx);
            }
            DeskEvent::NotifyError(message) => {
                window.push_notification(Notification::error(message.clone()), cx);
            }
        }
        cx.notify();
    }

    fn on_dock_toggle(
        &mut self,
        area: Entity<DockArea>,
        event: &DockToggleEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let placement = event.placement();
        let open = event.is_open();
        let has_folder = self.desk.read(cx).active_folder().is_some();
        match placement {
            DockPlacement::Right => {
                if open && !has_folder {
                    area.update(cx, |area, cx| {
                        set_dock_open(area, DockPlacement::Right, false, window, cx);
                    });
                    return;
                }
                self.desk.update(cx, |desk, cx| {
                    if !open {
                        desk.code_open = false;
                        desk.git_open = false;
                    } else if !desk.code_open && !desk.git_open {
                        desk.code_open = true;
                        desk.sync_code_folder();
                    } else if desk.code_open {
                        desk.sync_code_folder();
                    }
                    if open && desk.git_open {
                        desk.refresh_git();
                    }
                    cx.notify();
                });
                area.update(cx, |area, cx| {
                    apply_right_layout(area, &self.desk, window, cx);
                });
            }
            DockPlacement::Bottom => {
                if open && !has_folder {
                    area.update(cx, |area, cx| {
                        set_dock_open(area, DockPlacement::Bottom, false, window, cx);
                    });
                    return;
                }
                self.desk.update(cx, |desk, cx| {
                    desk.terminal_open = open;
                    if open {
                        desk.terminal.update(cx, |term, cx| term.open_if_needed(cx));
                    }
                    cx.notify();
                });
            }
            DockPlacement::Left | DockPlacement::Center => {}
        }
    }

    fn sync_docks_from_desk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (has_folder, code_open, git_open, terminal_open) = {
            let desk = self.desk.read(cx);
            (
                desk.active_folder().is_some(),
                desk.code_open,
                desk.git_open,
                desk.terminal_open,
            )
        };
        let want_right = has_folder && (code_open || git_open);
        let want_bottom = has_folder && terminal_open;
        self.dock_area.update(cx, |area, cx| {
            apply_right_layout(area, &self.desk, window, cx);
            set_dock_open(area, DockPlacement::Right, want_right, window, cx);
            set_dock_open(area, DockPlacement::Bottom, want_bottom, window, cx);
        });
    }

    fn schedule_save(&mut self, area: Entity<DockArea>, cx: &mut Context<Self>) {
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

    fn on_toggle_code(&mut self, action: &ToggleCode, window: &mut Window, cx: &mut Context<Self>) {
        self.desk.update(cx, |desk, cx| {
            desk.toggle_code(action, window, cx);
        });
        self.sync_docks_from_desk(window, cx);
    }

    fn on_toggle_terminal(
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

    fn on_toggle_git(&mut self, action: &ToggleGit, window: &mut Window, cx: &mut Context<Self>) {
        self.desk.update(cx, |desk, cx| {
            desk.toggle_git(action, window, cx);
        });
        self.sync_docks_from_desk(window, cx);
    }

    fn on_reset_layout(&mut self, _: &ResetLayout, window: &mut Window, cx: &mut Context<Self>) {
        self.reset_layout(window, cx);
    }

    fn reset_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    fn render_status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (target_label, folder_label, has_folder, code_on, git_on) = {
            let desk = self.desk.read(cx);
            let target = desk
                .thread
                .target
                .as_ref()
                .map(target_short_label)
                .unwrap_or_else(|| "new".to_string());
            let folder = desk.active_folder().map(str::to_owned);
            let has_folder = desk.active_folder().is_some();
            (
                target,
                folder,
                has_folder,
                has_folder && desk.code_open,
                has_folder && desk.git_open,
            )
        };
        let area = self.dock_area.read(cx);
        let left_open = area.is_dock_open(DockPlacement::Left);
        let right_open = has_folder && area.is_dock_open(DockPlacement::Right);
        let bottom_open = has_folder && area.is_dock_open(DockPlacement::Bottom);

        let dock_area = self.dock_area.clone();
        let desk_handle = self.desk.clone();
        let workspace = cx.entity();

        let mut bar = StatusBar::new()
            .bg(cx.theme().status_bar)
            .border_color(cx.theme().border)
            .text_xs()
            .left(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(target_label),
            );

        if let Some(folder) = folder_label {
            bar = bar.left(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .max_w(px(320.))
                    .truncate()
                    .child(folder),
            );
        }

        let area_for_left = dock_area.clone();
        let desk_for_code = desk_handle.clone();
        let desk_for_git = desk_handle.clone();
        let desk_for_term = desk_handle.clone();
        let workspace_for_reset = workspace.clone();

        bar.right(
            Button::new("status-toggle-left")
                .label("Sidebar")
                .xsmall()
                .ghost()
                .selected(left_open)
                .on_click(move |_, window, cx| {
                    area_for_left.update(cx, |area, cx| {
                        area.toggle_dock(DockPlacement::Left, window, cx);
                    });
                }),
        )
        .right(
            Button::new("status-toggle-code")
                .label("Code")
                .xsmall()
                .ghost()
                .selected(code_on && right_open)
                .disabled(!has_folder)
                .on_click(move |_, window, cx| {
                    desk_for_code.update(cx, |desk, cx| {
                        desk.toggle_code(&ToggleCode, window, cx);
                    });
                }),
        )
        .right(
            Button::new("status-toggle-git")
                .label("Git")
                .xsmall()
                .ghost()
                .selected(git_on && right_open)
                .disabled(!has_folder)
                .on_click(move |_, window, cx| {
                    desk_for_git.update(cx, |desk, cx| {
                        desk.toggle_git(&ToggleGit, window, cx);
                    });
                }),
        )
        .right(
            Button::new("status-toggle-term")
                .label("Terminal")
                .xsmall()
                .ghost()
                .selected(bottom_open)
                .disabled(!has_folder)
                .on_click(move |_, window, cx| {
                    desk_for_term.update(cx, |desk, cx| {
                        desk.toggle_terminal(&ToggleTerminal, window, cx);
                    });
                }),
        )
        .right(
            Button::new("status-reset-layout")
                .label("Reset Layout")
                .icon(IconName::LayoutDashboard)
                .xsmall()
                .ghost()
                .on_click(move |_, window, cx| {
                    workspace_for_reset.update(cx, |workspace, cx| {
                        workspace.reset_layout(window, cx);
                    });
                }),
        )
    }
}

impl Render for MancerWorkspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (want_right, want_bottom) = {
            let desk = self.desk.read(cx);
            let has_folder = desk.active_folder().is_some();
            (
                has_folder && (desk.code_open || desk.git_open),
                has_folder && desk.terminal_open,
            )
        };
        let (is_right, is_bottom) = {
            let area = self.dock_area.read(cx);
            (
                area.is_dock_open(DockPlacement::Right),
                area.is_dock_open(DockPlacement::Bottom),
            )
        };
        if want_right != is_right || want_bottom != is_bottom {
            let area = self.dock_area.clone();
            window.defer(cx, move |window, cx| {
                area.update(cx, |area, cx| {
                    set_dock_open(area, DockPlacement::Right, want_right, window, cx);
                    set_dock_open(area, DockPlacement::Bottom, want_bottom, window, cx);
                });
            });
        }

        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(cx.theme().background)
            .text_sm()
            .text_color(cx.theme().foreground)
            .on_action(cx.listener(Self::on_toggle_code))
            .on_action(cx.listener(Self::on_toggle_terminal))
            .on_action(cx.listener(Self::on_toggle_git))
            .on_action(cx.listener(Self::on_reset_layout))
            .on_mouse_down(MouseButton::Middle, |_, window, cx| {
                if crate::clipboard::paste_primary_to_focused_input(window, cx) {
                    cx.stop_propagation();
                }
            })
            .on_mouse_up(MouseButton::Left, |_, window, cx| {
                if let Some(state) = window.focused_input(cx) {
                    crate::clipboard::copy_primary_from(&state, cx);
                }
            })
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .w_full()
                    .child(self.dock_area.clone()),
            )
            .child(self.render_status_bar(cx))
    }
}

fn build_default_layout(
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
    let editor_panel = cx.new(|cx| EditorPanel::new(desk.clone(), cx));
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
    let right_layout = DockLayout::h_split()
        .child(
            DockLayout::tabs().panel_view(panel_handle(files_panel), cx),
            Some(px(FILES_SPLIT_WIDTH)),
        )
        .child(
            DockLayout::tabs().panel_view(panel_handle(editor_panel), cx),
            Some(px(EDITOR_SPLIT_WIDTH)),
        );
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

fn sync_feature_panels(
    area: &mut DockArea,
    desk: &Entity<Desk>,
    window: &mut Window,
    cx: &mut Context<DockArea>,
) {
    let flags = desk.read(cx).features;
    let present = |name: &str| find_panel_by_name(area, name, cx).is_some();
    let reviews_match = present(ReviewsPanel::NAME) == flags.reviews;
    let jobs_match = present(JobsPanel::NAME) == flags.jobs;
    let services_match = present(ServicesPanel::NAME) == flags.services;
    if reviews_match && jobs_match && services_match {
        return;
    }
    let open = area.is_dock_open(DockPlacement::Left);
    let size = area.dock_size(DockPlacement::Left);
    let threads_panel = cx.new(|cx| ThreadsPanel::new(desk.clone(), cx));
    let mut ops = DockLayout::tabs();
    if flags.reviews {
        let panel = cx.new(|cx| ReviewsPanel::new(desk.clone(), cx));
        ops = ops.panel_view(panel_handle(panel), cx);
    }
    if flags.jobs {
        let panel = cx.new(|cx| JobsPanel::new(desk.clone(), cx));
        ops = ops.panel_view(panel_handle(panel), cx);
    }
    if flags.services {
        let panel = cx.new(|cx| ServicesPanel::new(desk.clone(), cx));
        ops = ops.panel_view(panel_handle(panel), cx);
    }
    let left = if flags.reviews || flags.jobs || flags.services {
        DockLayout::v_split()
            .child(
                DockLayout::tabs().panel_view(panel_handle(threads_panel), cx),
                Some(px(THREADS_SPLIT_HEIGHT)),
            )
            .child(ops, Some(px(OPS_SPLIT_HEIGHT)))
    } else {
        DockLayout::tabs().panel_view(panel_handle(threads_panel), cx)
    };
    area.set_dock(DockPlacement::Left, left, window, cx);
    if let Some(size) = size {
        area.set_dock_size(DockPlacement::Left, size, window, cx);
    }
    set_dock_open(area, DockPlacement::Left, open, window, cx);
}

fn feature_off(sentence: &'static str) -> AnyElement {
    div().p_3().text_sm().child(sentence).into_any_element()
}

fn set_dock_open(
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

fn apply_right_layout(
    area: &mut DockArea,
    desk: &Entity<Desk>,
    window: &mut Window,
    cx: &mut Context<DockArea>,
) {
    let (code, git) = {
        let desk = desk.read(cx);
        (desk.code_open, desk.git_open)
    };
    let has_files = find_panel_by_name(area, FilesPanel::NAME, cx).is_some();
    let has_editor = find_panel_by_name(area, EditorPanel::NAME, cx).is_some();
    let has_git = find_panel_by_name(area, GitPanel::NAME, cx).is_some();
    let ready = match (code, git) {
        (true, true) => has_files && has_editor && has_git,
        (false, true) => has_git && !has_files && !has_editor,
        (true, false) | (false, false) => has_files && has_editor && !has_git,
    };
    if ready {
        return;
    }
    let open = area.is_dock_open(DockPlacement::Right);
    let size = area.dock_size(DockPlacement::Right);
    let layout = if git && !code {
        let panel = cx.new(|cx| GitPanel::new(desk.clone(), cx));
        DockLayout::tabs().panel_view(panel_handle(panel), cx)
    } else if code && git {
        let files = cx.new(|cx| FilesPanel::new(desk.clone(), cx));
        let editor = cx.new(|cx| EditorPanel::new(desk.clone(), cx));
        let git_panel = cx.new(|cx| GitPanel::new(desk.clone(), cx));
        DockLayout::h_split()
            .child(
                DockLayout::tabs().panel_view(panel_handle(files), cx),
                Some(px(FILES_SPLIT_WIDTH)),
            )
            .child(
                DockLayout::tabs().panel_view(panel_handle(editor), cx),
                Some(px(EDITOR_SPLIT_WIDTH)),
            )
            .child(
                DockLayout::tabs().panel_view(panel_handle(git_panel), cx),
                Some(px(GIT_SPLIT_WIDTH)),
            )
    } else {
        let files = cx.new(|cx| FilesPanel::new(desk.clone(), cx));
        let editor = cx.new(|cx| EditorPanel::new(desk.clone(), cx));
        DockLayout::h_split()
            .child(
                DockLayout::tabs().panel_view(panel_handle(files), cx),
                Some(px(FILES_SPLIT_WIDTH)),
            )
            .child(
                DockLayout::tabs().panel_view(panel_handle(editor), cx),
                Some(px(EDITOR_SPLIT_WIDTH)),
            )
    };
    area.set_dock(DockPlacement::Right, layout, window, cx);
    if let Some(size) = size {
        area.set_dock_size(DockPlacement::Right, size, window, cx);
    }
    area.set_dock_collapsible(DockPlacement::Right, true, window, cx);
    set_dock_open(area, DockPlacement::Right, open, window, cx);
}

fn find_panel_by_name(area: &DockArea, name: &str, cx: &App) -> Option<PanelId> {
    for placement in [
        DockPlacement::Center,
        DockPlacement::Left,
        DockPlacement::Right,
        DockPlacement::Bottom,
    ] {
        if let Some(tree) = area.layout(placement) {
            for id in tree.panels() {
                if area
                    .panel(id)
                    .is_some_and(|panel| panel.panel_name(cx) == name)
                {
                    return Some(id);
                }
            }
        }
    }
    None
}

fn open_or_focus_settings(
    area: &mut DockArea,
    desk: &Entity<Desk>,
    window: &mut Window,
    cx: &mut Context<DockArea>,
) {
    if let Some(id) = find_panel_by_name(area, SettingsPanel::NAME, cx) {
        area.select_panel(id, window, cx);
        return;
    }
    let panel = cx.new(|cx| SettingsPanel::new(desk.clone(), cx));
    area.add_panel_view(panel_handle(panel), DockPlacement::Center, None, window, cx);
}

fn open_or_focus_diff(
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

fn layout_path() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("MANCER_HOME") {
        return Some(PathBuf::from(dir).join("layout.json"));
    }
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".mancer").join("layout.json"))
}

fn load_layout_state(path: &Path) -> Option<DockAreaState> {
    let raw = fs::read_to_string(path).ok()?;
    let state: DockAreaState = serde_json::from_str(&raw).ok()?;
    if state.version != Some(LAYOUT_VERSION) {
        return None;
    }
    Some(state)
}

fn save_layout_state(path: &Path, state: &DockAreaState) -> std::io::Result<()> {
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
fn ensure_private_dir(dir: &Path) -> std::io::Result<()> {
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
fn ensure_private_dir(dir: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dir)
}

#[cfg(unix)]
fn write_private_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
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
fn write_private_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

macro_rules! define_desk_panel {
    (
        $name:ident,
        panel_name = $id:literal,
        closable = $closable:expr,
        title_bar = $title_bar:expr,
        inner_padding = $inner_padding:expr
    ) => {
        pub(super) struct $name {
            desk: Entity<Desk>,
            focus_handle: FocusHandle,
            _subscription: Subscription,
        }

        impl $name {
            pub(super) const NAME: &'static str = $id;

            pub(super) fn new(desk: Entity<Desk>, cx: &mut Context<Self>) -> Self {
                let subscription = cx.observe(&desk, |_, _, cx| cx.notify());
                Self {
                    desk,
                    focus_handle: cx.focus_handle(),
                    _subscription: subscription,
                }
            }
        }

        impl Focusable for $name {
            fn focus_handle(&self, _: &App) -> FocusHandle {
                self.focus_handle.clone()
            }
        }

        impl EventEmitter<PanelEvent> for $name {}

        impl BasePanel for $name {
            fn panel_name(&self) -> &'static str {
                Self::NAME
            }

            fn closable(&self, _: &App) -> bool {
                $closable
            }

            fn zoomable(&self, _: &App) -> bool {
                false
            }
        }
    };
}

struct MancerDockRenderer {
    inner: Rc<DockSkin>,
}

impl DockAreaRenderer for MancerDockRenderer {
    fn closed_dock_extent(&self, placement: DockPlacement) -> Pixels {
        self.inner.closed_dock_extent(placement)
    }

    fn frame(&self, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        self.inner.frame(window, cx)
    }

    fn center_frame(&self, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        self.inner.center_frame(window, cx)
    }

    fn render_split_handle(
        &self,
        handle: &ResizeHandleContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        self.inner.render_split_handle(handle, window, cx)
    }

    fn split_frame(
        &self,
        node: NodeId,
        axis: Axis,
        window: &mut Window,
        cx: &mut App,
    ) -> Stateful<Div> {
        self.inner.split_frame(node, axis, window, cx)
    }

    fn render_dock(
        &self,
        dock: &DockContext,
        content: AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        self.inner.render_dock(dock, content, window, cx)
    }

    fn build_placeholder(
        &self,
        state: &PanelState,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Arc<dyn BasePanelView>> {
        self.inner.build_placeholder(state, window, cx)
    }

    fn tab_group_renderer(&self) -> Rc<dyn TabGroupRenderer> {
        Rc::new(MancerTabGroupRenderer {
            inner: self.inner.tab_group_renderer(),
            dock_skin: self.inner.clone(),
            scroll_handle: ScrollHandle::default(),
            last_active_ix: Rc::new(Cell::new(None)),
        })
    }
}

struct MancerDragPreview {
    panel: Arc<dyn BasePanelView>,
}

impl Render for MancerDragPreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title: AnyElement = match PanelHandle::of(&self.panel) {
            Some(handle) => handle.title(window, cx),
            None => self.panel.panel_name(cx).into_any_element(),
        };
        div()
            .id("mancer-drag-panel")
            .cursor_grab()
            .py_1()
            .px_3()
            .w_24()
            .overflow_hidden()
            .whitespace_nowrap()
            .border_1()
            .border_color(cx.theme().border)
            .rounded(cx.theme().radius)
            .text_color(cx.theme().tab_foreground)
            .bg(cx.theme().tab_active)
            .opacity(0.75)
            .child(title)
    }
}

struct MancerTabGroupRenderer {
    inner: Rc<dyn TabGroupRenderer>,
    dock_skin: Rc<DockSkin>,
    scroll_handle: ScrollHandle,
    last_active_ix: Rc<Cell<Option<usize>>>,
}

impl MancerTabGroupRenderer {
    fn panel_title(
        panel: &Arc<dyn BasePanelView>,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        match PanelHandle::of(panel) {
            Some(handle) => handle.title(window, cx),
            None => panel.panel_name(cx).into_any_element(),
        }
    }

    fn render_title(
        &self,
        group: &TabGroupContext,
        ix: usize,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let panel = &group.panels()[ix];
        let handle = PanelHandle::of(panel);
        let title_style = handle.and_then(|handle| handle.title_style(cx));
        let drag = group
            .is_draggable()
            .then(|| group.drag_panel(ix, cx))
            .flatten();

        h_flex()
            .flex_row_dir(cx)
            .justify_between()
            .items_center()
            .h(px(36.))
            .min_h(px(36.))
            .max_h(px(36.))
            .px_3()
            .border_b_1()
            .border_color(cx.theme().border)
            .when_some(title_style, |this, style| {
                this.bg(style.background).text_color(style.foreground)
            })
            .child(
                div()
                    .id("tab")
                    .flex_1()
                    .min_w_16()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .child(Self::panel_title(panel, window, cx))
                    .when_some(drag, |this, drag| {
                        this.on_drag(drag, {
                            let panel = panel.clone();
                            move |drag, offset, _, cx| {
                                cx.stop_propagation();
                                drag.set_drag_offset(offset);
                                drag.set_preview_size(size(px(96.), px(30.)));
                                cx.new(|_| MancerDragPreview {
                                    panel: panel.clone(),
                                })
                            }
                        })
                    }),
            )
            .children(handle.and_then(|handle| handle.title_suffix(window, cx)))
            .into_any_element()
    }

    fn render_tabs(
        &self,
        group: &TabGroupContext,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let collapsed = group.is_collapsed();
        let droppable = group.is_droppable();
        let tabs_count = group.panels().len();
        let active_ix = group.active_ix();
        let displayed = group.active_panel().map(|panel| panel.panel_id(cx));
        let visible: Vec<usize> = group
            .panels()
            .iter()
            .enumerate()
            .filter(|(_, panel)| panel.visible(cx))
            .map(|(ix, _)| ix)
            .collect();
        let displayed_ix = displayed.and_then(|displayed| {
            group
                .panels()
                .iter()
                .position(|panel| panel.panel_id(cx) == displayed)
        });

        if self.last_active_ix.replace(Some(active_ix)) != Some(active_ix)
            && let Some(visible_ix) = visible.iter().position(|ix| *ix == active_ix)
        {
            self.scroll_handle.scroll_to_item(visible_ix);
        }

        let suffix = (!collapsed)
            .then(|| {
                group
                    .active_panel()
                    .and_then(PanelHandle::of)
                    .and_then(|handle| handle.title_suffix(window, cx))
            })
            .flatten();

        TabBar::new("tab-bar")
            .h(px(36.))
            .track_scroll(&self.scroll_handle)
            .children(visible.into_iter().map(|ix| {
                let panel = &group.panels()[ix];
                let handle = PanelHandle::of(panel);
                let drag = group
                    .is_draggable()
                    .then(|| group.drag_panel(ix, cx))
                    .flatten();

                Tab::new()
                    .map(|this| match handle.and_then(|handle| handle.tab_name(cx)) {
                        Some(tab_name) => this.child(tab_name),
                        None => this.child(Self::panel_title(panel, window, cx)),
                    })
                    .when(
                        !collapsed && group.is_panel_closable(panel.panel_id(cx), cx),
                        |this| {
                            this.suffix(
                                Button::new(("close-tab", ix))
                                    .icon(IconName::Close)
                                    .xsmall()
                                    .ghost()
                                    .ms(-px(8.), cx)
                                    .me(rems(0.5), cx)
                                    .tab_stop(false)
                                    .on_click({
                                        let group = group.clone();
                                        let panel_id = panel.panel_id(cx);
                                        move |_, window, cx| {
                                            cx.stop_propagation();
                                            group.close(panel_id, window, cx);
                                        }
                                    }),
                            )
                        },
                    )
                    .selected(!collapsed && Some(ix) == displayed_ix)
                    .on_click({
                        let group = group.clone();
                        let last_active_ix = self.last_active_ix.clone();
                        move |_, window, cx| {
                            last_active_ix.set(Some(ix));
                            group.select_tab(ix, window, cx);
                        }
                    })
                    .when(!collapsed, |this| {
                        this.when_some(drag, |this, drag| {
                            this.on_drag(drag, {
                                let panel = panel.clone();
                                move |drag, offset, _, cx| {
                                    cx.stop_propagation();
                                    drag.set_drag_offset(offset);
                                    drag.set_preview_size(size(px(96.), px(30.)));
                                    cx.new(|_| MancerDragPreview {
                                        panel: panel.clone(),
                                    })
                                }
                            })
                        })
                        .when(droppable, |this| {
                            this.drag_over::<DragPanel>(|this, _, _, cx| {
                                this.rounded_s(px(0.), cx)
                                    .border_s(px(2.), cx)
                                    .border_e(px(0.), cx)
                                    .border_color(cx.theme().drag_border)
                            })
                            .on_drop({
                                let group = group.clone();
                                move |drag: &DragPanel, window, cx| {
                                    group.drop_panel(drag.clone(), Some(ix), true, window, cx);
                                }
                            })
                            .drag_over::<AnyDrag>(|this, _, _, cx| {
                                this.rounded_s(px(0.), cx)
                                    .border_s(px(2.), cx)
                                    .border_e(px(0.), cx)
                                    .border_color(cx.theme().drag_border)
                            })
                            .on_drop({
                                let group = group.clone();
                                move |item: &AnyDrag, window, cx| {
                                    group.drop_item(item.clone(), None, window, cx);
                                }
                            })
                        })
                    })
            }))
            .last_empty_space(
                div()
                    .id("tab-bar-empty-space")
                    .h_full()
                    .flex_grow_1()
                    .min_w_16()
                    .when(droppable, |this| {
                        this.drag_over::<DragPanel>(|this, _, _, cx| {
                            this.bg(cx.theme().drop_target)
                        })
                        .on_drop({
                            let group = group.clone();
                            move |drag: &DragPanel, window, cx| {
                                let ix = (drag.source() == group.node()).then(|| tabs_count - 1);
                                group.drop_panel(drag.clone(), ix, false, window, cx);
                            }
                        })
                        .drag_over::<AnyDrag>(|this, _, _, cx| this.bg(cx.theme().drop_target))
                        .on_drop({
                            let group = group.clone();
                            move |item: &AnyDrag, window, cx| {
                                group.drop_item(item.clone(), None, window, cx);
                            }
                        })
                    }),
            )
            .when_some(suffix, |this, suffix| {
                this.suffix(
                    h_flex()
                        .items_center()
                        .top_0()
                        .inset_e(px(0.), cx)
                        .border_s(px(1.), cx)
                        .border_b_1()
                        .h_full()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().tab_bar)
                        .px_2()
                        .gap_1()
                        .child(suffix),
                )
            })
            .into_any_element()
    }
}

impl TabGroupRenderer for MancerTabGroupRenderer {
    fn frame(
        &self,
        group: &TabGroupContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Stateful<gpui_kit::Div> {
        self.inner.frame(group, window, cx)
    }

    fn content_frame(
        &self,
        group: &TabGroupContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Stateful<gpui_kit::Div> {
        self.inner.content_frame(group, window, cx)
    }

    fn render_tab_bar(
        &self,
        group: &TabGroupContext,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let visible: Vec<usize> = group
            .panels()
            .iter()
            .enumerate()
            .filter(|(_, panel)| panel.visible(cx))
            .map(|(ix, _)| ix)
            .collect();

        match visible.as_slice() {
            [] => Empty.into_any_element(),
            [ix] if self.dock_skin.panel_style() == PanelStyle::Auto => {
                let panel = &group.panels()[*ix];
                if PanelHandle::of(panel).is_some_and(|handle| !handle.title_bar(cx)) {
                    return Empty.into_any_element();
                }
                self.render_title(group, *ix, window, cx)
            }
            _ => self.render_tabs(group, window, cx),
        }
    }

    fn render_active_panel(
        &self,
        panel: AnyView,
        group: &TabGroupContext,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        self.inner.render_active_panel(panel, group, window, cx)
    }

    fn render_drop_indicator(
        &self,
        indicator: DropIndicator,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        self.inner.render_drop_indicator(indicator, window, cx)
    }

    fn render_empty(
        &self,
        group: &TabGroupContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        self.inner.render_empty(group, window, cx)
    }
}

define_desk_panel!(
    ThreadsPanel,
    panel_name = "mancer-threads",
    closable = false,
    title_bar = false,
    inner_padding = false
);

impl Panel for ThreadsPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        "Threads"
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

impl Render for ThreadsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.desk.update(cx, |desk, cx| {
            let needle = desk.filter.to_lowercase();
            let listed: Vec<_> = desk
                .thread
                .threads
                .iter()
                .filter(|row| {
                    matches!(row.target, mancer_protocol::TurnSource::Agent { .. })
                        && (needle.is_empty()
                            || row.title.to_lowercase().contains(&needle)
                            || target_short_label(&row.target)
                                .to_lowercase()
                                .contains(&needle))
                })
                .cloned()
                .collect();
            let active_bot = desk.active_bot_id();
            let chief_selected = desk.is_viewing_chief();
            let chief_working = desk.chief_running_phase();
            let chat_active_target = (desk.pane == Pane::Chat)
                .then_some(desk.thread.target.as_ref())
                .flatten();
            let chat_active_bot = (desk.pane == Pane::Chat)
                .then_some(active_bot.as_ref())
                .flatten();
            let choices = desk.new_chat_choices();
            threads_panel_body(
                cx,
                RailList {
                    rows: &listed,
                    active_target: chat_active_target,
                    active_bot: chat_active_bot,
                    chief_selected,
                    chief_working,
                    bots: &desk.bots,
                    runs: &desk.runs,
                    approvals: &desk.approvals,
                    takeovers: &desk.takeovers,
                    phase: desk.phase,
                },
                desk.search.clone(),
                &choices,
            )
            .into_any_element()
        })
    }
}

define_desk_panel!(
    ReviewsPanel,
    panel_name = "mancer-reviews",
    closable = false,
    title_bar = true,
    inner_padding = false
);

impl Panel for ReviewsPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        "Reviews"
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }

    fn zoom_control(&self, _: &App) -> Option<PanelControl> {
        None
    }
}

impl Render for ReviewsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.desk.update(cx, |desk, cx| {
            if !desk.features.reviews {
                return feature_off("Reviews are off.");
            }
            review_pane_body(
                cx,
                ReviewView {
                    rows: &desk.review.reviews,
                    open: desk.review.review_id.as_deref(),
                    diff: &desk.review.review_diff,
                    error: &desk.review.review_error,
                },
            )
            .into_any_element()
        })
    }
}

define_desk_panel!(
    JobsPanel,
    panel_name = "mancer-jobs",
    closable = false,
    title_bar = true,
    inner_padding = false
);

impl Panel for JobsPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        "Jobs"
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }

    fn zoom_control(&self, _: &App) -> Option<PanelControl> {
        None
    }
}

impl Render for JobsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.desk.update(cx, |desk, cx| {
            if !desk.features.jobs {
                return feature_off("Jobs are off.");
            }
            job_pane_body(
                cx,
                JobView {
                    rows: &desk.schedule.jobs,
                },
            )
            .into_any_element()
        })
    }
}

define_desk_panel!(
    ServicesPanel,
    panel_name = "mancer-services",
    closable = false,
    title_bar = true,
    inner_padding = false
);

impl Panel for ServicesPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        "Services"
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }

    fn zoom_control(&self, _: &App) -> Option<PanelControl> {
        None
    }
}

impl Render for ServicesPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.desk.update(cx, |desk, cx| {
            if !desk.features.services {
                return feature_off("Services are off.");
            }
            service_pane_body(
                cx,
                ServiceView {
                    rows: &desk.service.services,
                    open: desk.service.service_id.as_deref(),
                    logs: &desk.service.service_logs,
                    trace: desk.trace_open,
                },
            )
            .into_any_element()
        })
    }
}

define_desk_panel!(
    ChatPanel,
    panel_name = "mancer-chat",
    closable = false,
    title_bar = false,
    inner_padding = false
);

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

pub(super) struct SettingsPanel {
    desk: Entity<Desk>,
    focus_handle: FocusHandle,
    _subscription: Subscription,
}

impl SettingsPanel {
    pub(super) const NAME: &'static str = "mancer-settings";

    pub(super) fn new(desk: Entity<Desk>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&desk, |_, _, cx| cx.notify());
        Self {
            desk,
            focus_handle: cx.focus_handle(),
            _subscription: subscription,
        }
    }
}

impl Focusable for SettingsPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EventEmitter<PanelEvent> for SettingsPanel {}

impl BasePanel for SettingsPanel {
    fn panel_name(&self) -> &'static str {
        Self::NAME
    }

    fn closable(&self, _: &App) -> bool {
        true
    }

    fn zoomable(&self, _: &App) -> bool {
        false
    }

    fn on_removed(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.desk.update(cx, |desk, cx| {
            if desk.pane == Pane::Settings {
                desk.pane = Pane::Chat;
                cx.notify();
            }
        });
    }
}

impl Panel for SettingsPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        "Settings"
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }

    fn zoom_control(&self, _: &App) -> Option<PanelControl> {
        None
    }
}

impl Render for SettingsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.desk.update(cx, |desk, cx| {
            desk.sync_ui_states(window, cx);
            if desk.guide.is_none() {
                desk.guide = Some(crate::guide::GuideShowcase::new(window, cx));
            }
            let has_folder = desk.active_folder().is_some();
            let menu_choices = desk.new_chat_choices();
            let title: SharedString = "Settings".into();
            div()
                .size_full()
                .flex()
                .flex_col()
                .bg(cx.theme().background)
                .child(thread_head(
                    cx,
                    title,
                    Pane::Settings,
                    menu_choices,
                    has_folder,
                    PaneToggles {
                        code: desk.code_open && has_folder,
                        term: desk.terminal_open && has_folder,
                        git: desk.git_open && has_folder,
                    },
                ))
                .child(settings::view(
                    cx,
                    settings::SettingsState {
                        section: desk.section,
                        epoch: desk.settings_epoch,
                    },
                ))
                .into_any_element()
        })
    }
}

define_desk_panel!(
    DiffPanel,
    panel_name = "mancer-diff",
    closable = true,
    title_bar = true,
    inner_padding = false
);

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
                                    Button::new("diff-accept")
                                        .label("Accept")
                                        .small()
                                        .success()
                                        .on_click(cx.listener(move |desk, _, _, cx| {
                                            desk.accept_review(accept_id.clone());
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("diff-toss")
                                        .label("Toss")
                                        .small()
                                        .danger()
                                        .on_click(cx.listener(move |desk, _, _, cx| {
                                            desk.toss_review(toss_id.clone());
                                            cx.notify();
                                        })),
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

define_desk_panel!(
    FilesPanel,
    panel_name = "mancer-files",
    closable = false,
    title_bar = true,
    inner_padding = false
);

impl Panel for FilesPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        "Files"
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

define_desk_panel!(
    EditorPanel,
    panel_name = "mancer-editor",
    closable = false,
    title_bar = true,
    inner_padding = false
);

impl Panel for EditorPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        "Editor"
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }

    fn zoom_control(&self, _: &App) -> Option<PanelControl> {
        None
    }
}

impl Render for EditorPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let editor = self.desk.read(cx).editor.clone();
        div().size_full().child(editor)
    }
}

define_desk_panel!(
    TerminalPanel,
    panel_name = "mancer-terminal",
    closable = false,
    title_bar = true,
    inner_padding = false
);

impl Panel for TerminalPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        "Terminal"
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }

    fn zoom_control(&self, _: &App) -> Option<PanelControl> {
        None
    }
}

impl Render for TerminalPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (has_folder, terminal) = {
            let desk = self.desk.read(cx);
            (desk.active_folder().is_some(), desk.terminal.clone())
        };
        if !has_folder {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("Terminal requires a host folder.")
                .into_any_element();
        }
        div().size_full().child(terminal).into_any_element()
    }
}

fn git_diff_view(desk: &mut Desk, cx: &mut Context<Desk>) -> AnyElement {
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

define_desk_panel!(
    GitPanel,
    panel_name = "mancer-git",
    closable = false,
    title_bar = true,
    inner_padding = false
);

impl Panel for GitPanel {
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some("Git".into())
    }

    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        "Source Control"
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }

    fn zoom_control(&self, _: &App) -> Option<PanelControl> {
        None
    }
}

impl Render for GitPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.desk
            .update(cx, |desk, cx| desk.render_git_panel(window, cx))
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use gpui_kit::base::Root;
    use gpui_kit::component::dock::{
        DockAreaState, DockPlacement, DockSkin, PanelInfo, PanelState,
    };
    use gpui_kit::{AppContext as _, Entity, px, size};
    use mancer_protocol::{GitRepoInfo, GitRepoKind, ReviewRow};

    use super::{
        DeskGlobal, LAYOUT_VERSION, MancerWorkspace, load_layout_state, register_all_panels,
        save_layout_state,
    };
    use crate::desk::{Desk, DiffSource, ToggleCode, ToggleGit, ToggleTerminal};
    use crate::session::Link;

    fn init_test_workspace(
        cx: &mut TestAppContext,
    ) -> (
        Entity<Desk>,
        Entity<MancerWorkspace>,
        &mut gpui_kit::VisualTestContext,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::theme::apply_mancer_theme(cx);
            register_all_panels(cx);
        });
        let desk_holder: std::rc::Rc<std::cell::RefCell<Option<Entity<Desk>>>> =
            std::rc::Rc::new(std::cell::RefCell::new(None));
        let ws_holder: std::rc::Rc<std::cell::RefCell<Option<Entity<MancerWorkspace>>>> =
            std::rc::Rc::new(std::cell::RefCell::new(None));
        let desk_slot = desk_holder.clone();
        let ws_slot = ws_holder.clone();
        let (_, cx) = cx.add_window_view(move |window, cx| {
            let (link, _rx) = Link::pair();
            let desk = cx.new(|cx| Desk::build_for_window(link, window, cx));
            cx.set_global(DeskGlobal(desk.clone()));
            let workspace =
                cx.new(|cx| MancerWorkspace::new_with_layout(desk.clone(), false, window, cx));
            *desk_slot.borrow_mut() = Some(desk);
            *ws_slot.borrow_mut() = Some(workspace.clone());
            Root::new(workspace, window, cx)
        });
        cx.simulate_resize(size(px(1200.), px(800.)));
        cx.run_until_parked();
        let Some(desk) = desk_holder.borrow_mut().take() else {
            panic!("desk was not initialized");
        };
        let Some(workspace) = ws_holder.borrow_mut().take() else {
            panic!("workspace was not initialized");
        };
        (desk, workspace, cx)
    }

    #[gpui_kit::test]
    fn dock_layout_toggle_and_dump_load_round_trip(cx: &mut TestAppContext) {
        let (desk, workspace, cx) = init_test_workspace(cx);
        let area = workspace.read_with(cx, |ws, _| ws.dock_area.clone());

        cx.update(|_, cx| {
            assert!(!area.read(cx).is_dock_open(DockPlacement::Right));
            assert!(!area.read(cx).is_dock_open(DockPlacement::Bottom));
        });

        // Without a folder, ToggleCode / ToggleTerminal do not open the docks.
        cx.update(|window, cx| {
            desk.update(cx, |desk, cx| {
                desk.toggle_code(&ToggleCode, window, cx);
                desk.toggle_terminal(&ToggleTerminal, window, cx);
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert!(!area.read(cx).is_dock_open(DockPlacement::Right));
            assert!(!area.read(cx).is_dock_open(DockPlacement::Bottom));
        });

        // With an active folder, ToggleCode and ToggleTerminal open Right and Bottom docks.
        cx.update(|window, cx| {
            desk.update(cx, |desk, cx| {
                desk.thread.folder = Some("/tmp/mancer-test".to_string());
                desk.toggle_code(&ToggleCode, window, cx);
                desk.toggle_terminal(&ToggleTerminal, window, cx);
            });
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            assert!(area.read(cx).is_dock_open(DockPlacement::Right));
            assert!(area.read(cx).is_dock_open(DockPlacement::Bottom));
        });

        let dumped = cx.update(|_, cx| area.read(cx).dump(cx));
        assert_eq!(dumped.version, Some(LAYOUT_VERSION));

        // Load dumped DockAreaState into a fresh DockArea and verify layout round-trip.
        cx.update(|window, cx| {
            let (fresh_area, _skin) =
                DockSkin::dock_area("mancer-desk-roundtrip", Some(LAYOUT_VERSION), window, cx);
            let loaded = fresh_area.update(cx, |fresh, cx| fresh.load(dumped.clone(), window, cx));
            assert!(loaded.is_ok(), "failed to load dumped DockAreaState");
            assert!(fresh_area.read(cx).is_dock_open(DockPlacement::Right));
            assert!(fresh_area.read(cx).is_dock_open(DockPlacement::Bottom));
        });
    }

    #[gpui_kit::test]
    fn diff_panel_parses_unified_diff_and_falls_back_on_malformed(cx: &mut TestAppContext) {
        let (desk, workspace, cx) = init_test_workspace(cx);
        let area = workspace.read_with(cx, |ws, _| ws.dock_area.clone());

        let sample_diff = "\
diff --git a/src/lib.rs b/src/lib.rs
index 1111111..2222222 100644
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,3 +1,3 @@
 pub fn greet() -> &'static str {
-    \"old\"
+    \"new\"
 }
";
        cx.update(|window, cx| {
            desk.update(cx, |desk, cx| {
                desk.review.reviews = vec![ReviewRow {
                    id: "rev-1".to_string(),
                    branch: "feat/gpui-kit".to_string(),
                    path: ".".to_string(),
                    base_ref: "main".to_string(),
                }];
                desk.review.review_id = Some("rev-1".to_string());
                desk.review.review_diff = sample_diff.to_string();
                cx.emit(super::DeskEvent::OpenDiff);
            });
            let _ = window;
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            let desk_ref = desk.read(cx);
            assert!(desk_ref.review.diff_parse_error.is_none());
            assert_eq!(desk_ref.review.diff_state.read(cx).files().len(), 1);
            let _ = area;
        });

        // Malformed diff falls back cleanly without panicking.
        cx.update(|window, cx| {
            desk.update(cx, |desk, cx| {
                desk.review.review_diff = "unparseable plain diff output".to_string();
                cx.notify();
            });
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let desk_ref = desk.read(cx);
            assert_eq!(desk_ref.review.diff_state.read(cx).files().len(), 0);
        });
    }

    #[gpui_kit::test]
    fn threads_header_and_zoom_are_disabled_everywhere(cx: &mut TestAppContext) {
        use gpui_kit::component::dock::{BasePanel, Panel, ToggleZoom};

        let (desk, workspace, cx) = init_test_workspace(cx);
        let area = workspace.read_with(cx, |ws, _| ws.dock_area.clone());

        cx.update(|window, cx| {
            let threads = cx.new(|cx| super::ThreadsPanel::new(desk.clone(), cx));
            let reviews = cx.new(|cx| super::ReviewsPanel::new(desk.clone(), cx));
            let jobs = cx.new(|cx| super::JobsPanel::new(desk.clone(), cx));
            let services = cx.new(|cx| super::ServicesPanel::new(desk.clone(), cx));
            let chat = cx.new(|cx| super::ChatPanel::new(desk.clone(), cx));
            let settings = cx.new(|cx| super::SettingsPanel::new(desk.clone(), cx));
            let diff = cx.new(|cx| super::DiffPanel::new(desk.clone(), cx));
            let files = cx.new(|cx| super::FilesPanel::new(desk.clone(), cx));
            let editor = cx.new(|cx| super::EditorPanel::new(desk.clone(), cx));
            let terminal = cx.new(|cx| super::TerminalPanel::new(desk.clone(), cx));
            let git = cx.new(|cx| super::GitPanel::new(desk.clone(), cx));

            assert!(!threads.read(cx).title_bar(cx));
            assert!(!chat.read(cx).title_bar(cx));

            assert!(!threads.read(cx).zoomable(cx));
            assert!(!reviews.read(cx).zoomable(cx));
            assert!(!jobs.read(cx).zoomable(cx));
            assert!(!services.read(cx).zoomable(cx));
            assert!(!chat.read(cx).zoomable(cx));
            assert!(!settings.read(cx).zoomable(cx));
            assert!(!diff.read(cx).zoomable(cx));
            assert!(!files.read(cx).zoomable(cx));
            assert!(!editor.read(cx).zoomable(cx));
            assert!(!terminal.read(cx).zoomable(cx));
            assert!(!git.read(cx).zoomable(cx));

            assert!(threads.read(cx).zoom_control(cx).is_none());
            assert!(reviews.read(cx).zoom_control(cx).is_none());
            assert!(jobs.read(cx).zoom_control(cx).is_none());
            assert!(services.read(cx).zoom_control(cx).is_none());
            assert!(chat.read(cx).zoom_control(cx).is_none());
            assert!(settings.read(cx).zoom_control(cx).is_none());
            assert!(diff.read(cx).zoom_control(cx).is_none());
            assert!(files.read(cx).zoom_control(cx).is_none());
            assert!(editor.read(cx).zoom_control(cx).is_none());
            assert!(terminal.read(cx).zoom_control(cx).is_none());
            assert!(git.read(cx).zoom_control(cx).is_none());

            window.draw(cx).clear(cx);
        });

        cx.dispatch_action(ToggleZoom);
        cx.run_until_parked();
        cx.read(|cx| {
            assert!(!area.read(cx).is_zoomed());
        });
        assert!(cx.debug_bounds("dock-tab-bar-zoom-control").is_none());
    }

    #[gpui_kit::test]
    fn toggle_git_opens_the_right_dock_only_with_a_folder(cx: &mut TestAppContext) {
        let (desk, workspace, cx) = init_test_workspace(cx);
        let area = workspace.read_with(cx, |ws, _| ws.dock_area.clone());

        cx.update(|window, cx| {
            desk.update(cx, |desk, cx| {
                desk.toggle_git(&ToggleGit, window, cx);
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert!(!area.read(cx).is_dock_open(DockPlacement::Right));
        });

        cx.update(|window, cx| {
            desk.update(cx, |desk, cx| {
                desk.thread.folder = Some("/tmp/mancer-test".to_string());
                desk.git.repos = vec![
                    GitRepoInfo {
                        repo: String::new(),
                        path: "/tmp/mancer-test".to_string(),
                        name: "mancer-test".to_string(),
                        kind: GitRepoKind::Root,
                    },
                    GitRepoInfo {
                        repo: "harn/one".to_string(),
                        path: "/tmp/mancer-test/harn/one".to_string(),
                        name: "one".to_string(),
                        kind: GitRepoKind::Nested,
                    },
                ];
                desk.git.folder = "/tmp/mancer-test".to_string();
                desk.toggle_git(&ToggleGit, window, cx);
            });
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            assert!(area.read(cx).is_dock_open(DockPlacement::Right));
        });
        assert!(cx.debug_bounds("git-repo-root").is_some());
        assert!(cx.debug_bounds("git-workspaces").is_some());
        assert!(cx.debug_bounds("git-repo-harn/one").is_none());
    }

    #[gpui_kit::test]
    fn diff_panel_keeps_review_state_when_showing_a_git_diff(cx: &mut TestAppContext) {
        let (desk, _workspace, cx) = init_test_workspace(cx);
        let sample_diff = "\
diff --git a/src/lib.rs b/src/lib.rs
index 1111111..2222222 100644
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,3 +1,3 @@
 pub fn greet() -> &'static str {
-    \"old\"
+    \"new\"
 }
";
        cx.update(|window, cx| {
            desk.update(cx, |desk, cx| {
                desk.review.review_diff = "unparseable plain diff output".to_string();
                desk.git.diff_text = sample_diff.to_string();
                desk.git.diff_title = "src/lib.rs".to_string();
                desk.diff_source = DiffSource::Git;
                cx.emit(super::DeskEvent::OpenDiff);
            });
            let _ = window;
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            let desk_ref = desk.read(cx);
            assert_eq!(desk_ref.review.diff_state.read(cx).files().len(), 0);
            assert_eq!(desk_ref.review.diff_synced_sig, 0);
            assert!(desk_ref.git.diff_parse_error.is_none());
            assert_eq!(desk_ref.git.diff_state.read(cx).files().len(), 1);
        });
    }

    #[test]
    fn layout_state_round_trip_and_version_guard() {
        let dir = std::env::temp_dir().join(format!("mancer-layout-test-{}", std::process::id()));
        let path = dir.join("layout.json");
        let _ = std::fs::remove_dir_all(&dir);

        let state = DockAreaState {
            version: Some(LAYOUT_VERSION),
            center: PanelState {
                panel_name: "mancer-chat".to_string(),
                children: Vec::new(),
                info: PanelInfo::tabs(0),
            },
            left_dock: None,
            right_dock: None,
            bottom_dock: None,
        };
        assert!(save_layout_state(&path, &state).is_ok());

        let loaded = load_layout_state(&path);
        assert_eq!(loaded, Some(state.clone()));

        let stale = DockAreaState {
            version: Some(LAYOUT_VERSION + 99),
            ..state
        };
        assert!(save_layout_state(&path, &stale).is_ok());
        assert_eq!(load_layout_state(&path), None);

        let _ = std::fs::write(&path, "{not json");
        assert_eq!(load_layout_state(&path), None);

        let _ = DockPlacement::Left;
        let _ = std::fs::remove_dir_all(&dir);
    }
}
