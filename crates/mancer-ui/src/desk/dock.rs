//! `DockArea` workspace shell, dockable panels, and persisted layout state.

use super::browser::BrowserPanel;
use crate::control::{button, icon_button};
use std::cell::Cell;
use std::fs::{self, OpenOptions};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::assets::IconName as AssetIcon;
use gpui_kit::base::{LogicalStyledExt as _, ResizeHandleContext};
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::combobox::Combobox;
use gpui_kit::component::diff::{Diff, DiffFile, DiffParseOptions};
use gpui_kit::component::dock::{
    AnyDrag, BasePanel, BasePanelView, DockArea, DockAreaRenderer, DockAreaState, DockContext,
    DockEvent, DockLayout, DockPlacement, DockSkin, DockToggleEvent, DragPanel, DropIndicator,
    NodeId, Panel, PanelControl, PanelEvent, PanelHandle, PanelId, PanelInfo, PanelState,
    PanelStyle, TabGroupContext, TabGroupRenderer, panel_handle, register_panel,
};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::searchable_list::SearchableVec;
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::component::text::{TextView, TextViewState};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Selectable as _, Sizable as _,
    StyledExt as _, ThemeStyled as _, h_flex,
};
use gpui_kit::{
    AnyElement, AnyView, App, AppContext as _, Axis, Context, Div, Empty, Entity, EventEmitter,
    FocusHandle, Focusable, Global, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Pixels, Render, ScrollHandle, SharedString, Stateful,
    StatefulInteractiveElement as _, StyleRefinement, Styled as _, StyledImage as _, Subscription,
    Task, Window, anchored, div, point, prelude::FluentBuilder as _, px, size,
};

use super::pane::{
    BAR_HEIGHT, MODEL_CHIP_LABEL_MAX, MODEL_MENU_WIDTH, center_row, chip_trigger,
    manage_models_link, thread_actions, thread_column,
};
use super::rail::{
    JobView, RailList, ReviewView, ServiceView, job_pane_body, review_diff_body, review_pane_body,
    target_short_label, threads_panel_body,
};
use super::services::service_pane_body;
use super::settings::{self, Pane};
use super::{
    ChoiceItem, Desk, DeskEvent, DiffSource, ResetLayout, ThreadPlan, ToggleCode, ToggleGit,
    ToggleTerminal,
};

/// 4: a plan opens as a center tab beside the chat.
const LAYOUT_VERSION: usize = 4;
const LEFT_DOCK_WIDTH: f32 = 260.;
const RIGHT_DOCK_WIDTH: f32 = 280.;
const BOTTOM_DOCK_HEIGHT: f32 = 220.;
const THREADS_SPLIT_HEIGHT: f32 = 420.;
const OPS_SPLIT_HEIGHT: f32 = 240.;

pub(super) struct DeskGlobal(pub(super) Entity<Desk>);

struct SystemNoticeTag;

impl Global for DeskGlobal {}

pub(super) fn register_all_panels(cx: &mut App) {
    register_panel(cx, ThreadsPanel::NAME, |_, _, cx| {
        let desk = cx.global::<DeskGlobal>().0.clone();
        panel_handle(cx.new(|cx| ThreadsPanel::new(desk, cx)))
    });
    register_panel(cx, PlanPanel::NAME, |_, _, cx| {
        let desk = cx.global::<DeskGlobal>().0.clone();
        panel_handle(cx.new(|cx| PlanPanel::new(desk, cx)))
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
    register_panel(cx, FilePanel::NAME, |context, _, cx| {
        let (path, folder) = file_tab_state(context.info());
        let desk = cx.global::<DeskGlobal>().0.clone();
        panel_handle(cx.new(|cx| FilePanel::new(desk, path, folder, cx)))
    });
    register_panel(cx, TerminalPanel::NAME, |_, _, cx| {
        let desk = cx.global::<DeskGlobal>().0.clone();
        panel_handle(cx.new(|cx| TerminalPanel::new(desk, cx)))
    });
    register_panel(cx, GitPanel::NAME, |_, _, cx| {
        let desk = cx.global::<DeskGlobal>().0.clone();
        panel_handle(cx.new(|cx| GitPanel::new(desk, cx)))
    });
    register_panel(cx, BrowserPanel::NAME, |_, window, cx| {
        let desk = cx.global::<DeskGlobal>().0.clone();
        panel_handle(cx.new(|cx| BrowserPanel::new(desk, window, cx)))
    });
}

pub(super) struct MancerWorkspace {
    desk: Entity<Desk>,
    dock_area: Entity<DockArea>,
    surface: Entity<SurfaceList>,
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

    fn on_dock_toggle(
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

    fn sync_docks_from_desk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    fn render_header_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (center_label, has_terminal_folder, surface_open, settings_on, choices, can_clear) = {
            let desk = self.desk.read(cx);
            let folder_name = desk.active_folder().and_then(|folder| {
                Path::new(folder)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(str::to_owned)
                    .or_else(|| Some(folder.to_string()))
            });
            let label = match folder_name {
                Some(name) if !desk.preview.is_empty() && desk.preview != "New thread" => {
                    format!("{name} — {}", desk.preview)
                }
                Some(name) => name,
                None if !desk.preview.is_empty() => desk.preview.clone(),
                None => "Mancer".to_string(),
            };
            (
                label,
                desk.terminal_folder().is_some(),
                desk.surface_open,
                desk.pane == Pane::Settings,
                desk.new_chat_choices(),
                desk.thread.target.is_some() && !desk.opening && !desk.is_current_busy(),
            )
        };
        let area = self.dock_area.read(cx);
        let left_open = area.is_dock_open(DockPlacement::Left);
        let bottom_open = has_terminal_folder && area.is_dock_open(DockPlacement::Bottom);

        let area_for_left = self.dock_area.clone();
        let desk_for_menu = self.desk.clone();
        let desk_for_term = self.desk.clone();
        let desk_for_surfaces = self.desk.clone();
        let desk_for_settings = self.desk.clone();

        h_flex()
            .id("mancer-header-bar")
            .w_full()
            .h(px(BAR_HEIGHT))
            .flex_shrink_0()
            .items_center()
            .gap_2()
            .px_2()
            .bg(cx.theme().title_bar)
            .border_b_1()
            .border_color(cx.theme().title_bar_border)
            .child(
                h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_1()
                    .child(
                        icon_button("header-toggle-left")
                            .icon(if left_open {
                                IconName::PanelLeft
                            } else {
                                IconName::PanelLeftOpen
                            })
                            .xsmall()
                            .ghost()
                            .selected(left_open)
                            .tooltip(if left_open {
                                "Hide Sidebar"
                            } else {
                                "Show Sidebar"
                            })
                            .on_click(move |_, window, cx| {
                                area_for_left.update(cx, |area, cx| {
                                    area.toggle_dock(DockPlacement::Left, window, cx);
                                });
                            }),
                    )
                    .child(
                        div()
                            .px_1()
                            .text_xs()
                            .font_medium()
                            .text_color(cx.theme().foreground)
                            .child("Mancer"),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .justify_center()
                    .px_2()
                    .child(
                        div()
                            .max_w(px(420.))
                            .truncate()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(center_label),
                    ),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_1()
                    .child(thread_actions(desk_for_menu, choices, can_clear))
                    .child(
                        icon_button("header-toggle-bottom")
                            .icon(if bottom_open {
                                IconName::PanelBottom
                            } else {
                                IconName::PanelBottomOpen
                            })
                            .xsmall()
                            .ghost()
                            .selected(bottom_open)
                            .disabled(!has_terminal_folder)
                            .tooltip("Toggle Terminal")
                            .on_click(move |_, window, cx| {
                                desk_for_term.update(cx, |desk, cx| {
                                    desk.toggle_terminal(&ToggleTerminal, window, cx);
                                });
                            }),
                    )
                    .child(
                        icon_button("open-surface")
                            .icon(if surface_open {
                                IconName::PanelRight
                            } else {
                                IconName::PanelRightOpen
                            })
                            .xsmall()
                            .ghost()
                            .selected(surface_open)
                            .tooltip("Panels")
                            .on_click(move |_, _, cx| {
                                desk_for_surfaces.update(cx, |desk, cx| {
                                    desk.surface_open = !desk.surface_open;
                                    cx.notify();
                                });
                            }),
                    )
                    .child(
                        icon_button("settings")
                            .icon(IconName::Settings)
                            .xsmall()
                            .ghost()
                            .selected(settings_on)
                            .tooltip(if settings_on {
                                "Close Settings"
                            } else {
                                "Settings"
                            })
                            .on_click(move |_, window, cx| {
                                desk_for_settings.update(cx, |desk, cx| {
                                    if settings_on {
                                        desk.pane = Pane::Chat;
                                        cx.emit(DeskEvent::CloseSettings);
                                    } else {
                                        desk.open_settings(window, cx);
                                    }
                                    cx.notify();
                                });
                            }),
                    ),
            )
    }

    fn render_status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (target_label, folder_label) = {
            let desk = self.desk.read(cx);
            let target = desk
                .thread
                .target
                .as_ref()
                .map(target_short_label)
                .unwrap_or_else(|| "new".to_string());
            let folder = desk.active_folder().map(str::to_owned);
            (target, folder)
        };
        let workspace_for_reset = cx.entity();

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

        bar.right(
            button("status-reset-layout")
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
            let area = self.dock_area.read(cx);
            (
                !area.is_empty(DockPlacement::Right, cx),
                !area.is_empty(DockPlacement::Bottom, cx),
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

        let surface_open = self.desk.read(cx).surface_open;
        let surface = surface_open.then(|| self.surface.clone());
        let setup = self.setup_layer(window, cx);
        let lightbox = self.lightbox_layer(window, cx);
        let link_choice = self.link_choice_layer(window, cx);

        div()
            .relative()
            .size_full()
            .child(
                div()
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
                    .child(self.render_header_bar(cx))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_h(px(0.))
                            .w_full()
                            // A row hover dirties this view. Reuse the dock frame so the
                            // chat does not rebuild before the highlight paints.
                            .child(
                                div().flex_1().min_w(px(0.)).h_full().child(
                                    AnyView::from(self.dock_area.clone())
                                        .cached(StyleRefinement::default().size_full()),
                                ),
                            )
                            .children(surface),
                    )
                    .child(self.render_status_bar(cx)),
            )
            .children(setup)
            .children(lightbox)
            .children(link_choice)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SurfaceRow {
    Code,
    Terminal,
    Git,
    Diff,
    Browser,
}

struct SurfaceList {
    desk: Entity<Desk>,
    dock_area: Entity<DockArea>,
    workspace: gpui_kit::WeakEntity<MancerWorkspace>,
    hovered: Option<SurfaceRow>,
    _observe: Subscription,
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

fn surface_row(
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

impl SurfaceList {
    /// Paint the row background from state. A style-only hover waits until a
    /// later frame, which is the delay on these rows.
    fn hover_row(&mut self, row: SurfaceRow, on: bool, cx: &mut Context<Self>) {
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

fn open_listed_surface(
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

fn bind_surface_row(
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

impl MancerWorkspace {
    /// The setup modal sits beside the desk, so desk actions do not see its focus.
    fn setup_layer(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let show = {
            let desk = self.desk.read(cx);
            desk.setup_open || (!crate::prefs::current().setup_done && !desk.setup_checked)
        };
        if !show {
            return None;
        }
        let focus = self.desk.read(cx).setup_focus.clone();
        window.defer(cx, move |window, cx| {
            if !focus.contains_focused(window, cx) {
                focus.focus(window, cx);
            }
        });
        Some(self.desk.update(cx, |desk, cx| {
            super::setup::layer(desk, cx).into_any_element()
        }))
    }

    /// Full-window image preview over the workspace. Click backdrop or press Escape to close.
    fn lightbox_layer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (url, focus) = {
            let desk = self.desk.read(cx);
            let url = desk.lightbox_image.clone()?;
            (url, desk.lightbox_focus.clone())
        };
        window.defer(cx, move |window, cx| {
            if !focus.contains_focused(window, cx) {
                focus.focus(window, cx);
            }
        });
        let source = lightbox_image_source(&url);
        let browser_url = crate::session::safe_browser_url(&url);
        let desk_close_bg = self.desk.clone();
        let desk_close_key = self.desk.clone();
        let desk_close_btn = self.desk.clone();

        let mut toolbar = h_flex()
            .absolute()
            .top_4()
            .right_4()
            .items_center()
            .gap_2()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

        if let Some(open_url) = browser_url {
            toolbar = toolbar.child(
                button("lightbox-open")
                    .label("Open")
                    .small()
                    .secondary()
                    .on_click(move |_, _, cx| {
                        cx.open_url(&open_url);
                    }),
            );
        }

        toolbar = toolbar.child(
            icon_button("lightbox-close")
                .icon(IconName::Close)
                .secondary()
                .tooltip("Close (Esc)")
                .on_click(move |_, _, cx| {
                    desk_close_btn.update(cx, |desk, cx| {
                        desk.close_image_lightbox(cx);
                    });
                }),
        );

        Some(
            div()
                .id("image-lightbox")
                .track_focus(&self.desk.read(cx).lightbox_focus)
                .absolute()
                .inset_0()
                .size_full()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .p_8()
                .bg(gpui_kit::black().opacity(0.88))
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    cx.stop_propagation();
                    desk_close_bg.update(cx, |desk, cx| {
                        desk.close_image_lightbox(cx);
                    });
                })
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
                .on_key_down(move |event, _, cx| {
                    cx.stop_propagation();
                    if event.keystroke.key == "escape" {
                        desk_close_key.update(cx, |desk, cx| {
                            desk.close_image_lightbox(cx);
                        });
                    }
                })
                .child(
                    gpui_kit::img(source)
                        .id("image-lightbox-img")
                        .w(gpui_kit::relative(0.92))
                        .h(gpui_kit::relative(0.88))
                        .object_fit(gpui_kit::ObjectFit::Contain),
                )
                .child(toolbar)
                .into_any_element(),
        )
    }

    /// Choice card after a link click. Preview opens the built-in browser.
    fn link_choice_layer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (url, position, focus) = {
            let desk = self.desk.read(cx);
            let choice = desk.link_choice.clone()?;
            (choice.url, choice.position, desk.link_choice_focus.clone())
        };
        window.defer(cx, move |window, cx| {
            if !focus.contains_focused(window, cx) {
                focus.focus(window, cx);
            }
        });
        let desk_close_bg = self.desk.clone();
        let desk_close_key = self.desk.clone();
        let desk_preview = self.desk.clone();
        let desk_browser = self.desk.clone();
        let shown = clip_link_label(&url);

        Some(
            div()
                .id("link-choice")
                .track_focus(&self.desk.read(cx).link_choice_focus)
                .absolute()
                .inset_0()
                .size_full()
                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    cx.stop_propagation();
                    desk_close_bg.update(cx, |desk, cx| {
                        desk.close_link_choice(cx);
                    });
                })
                .on_key_down(move |event, _, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        desk_close_key.update(cx, |desk, cx| {
                            desk.close_link_choice(cx);
                        });
                    }
                })
                .child(
                    anchored()
                        .position(position + point(px(8.), px(8.)))
                        .snap_to_window()
                        .child(
                            div()
                                .id("link-choice-card")
                                .debug_selector(|| "link-choice-card".to_string())
                                .occlude()
                                .w(px(280.))
                                .p_3()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .rounded(cx.theme().radius_lg)
                                .border_1()
                                .border_color(cx.theme().border)
                                .bg(cx.theme().background)
                                .shadow_lg()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .child(
                                    div()
                                        .text_sm()
                                        .text_color(cx.theme().foreground)
                                        .child("Open this link?"),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .overflow_hidden()
                                        .child(shown),
                                )
                                .child(
                                    div()
                                        .debug_selector(|| "link-choice-preview".to_string())
                                        .child(
                                            button("link-choice-preview-btn")
                                                .label("Open in preview")
                                                .small()
                                                .w_full()
                                                .on_click(move |_, _, cx| {
                                                    desk_preview.update(cx, |desk, cx| {
                                                        desk.open_link_in_preview(cx);
                                                    });
                                                }),
                                        ),
                                )
                                .child(
                                    div()
                                        .debug_selector(|| "link-choice-browser".to_string())
                                        .child(
                                            button("link-choice-browser-btn")
                                                .label("Open in default browser")
                                                .small()
                                                .secondary()
                                                .w_full()
                                                .on_click(move |_, _, cx| {
                                                    desk_browser.update(cx, |desk, cx| {
                                                        desk.open_link_in_default_browser(cx);
                                                    });
                                                }),
                                        ),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }
}

fn clip_link_label(url: &str) -> String {
    const MAX: usize = 48;
    if url.chars().count() <= MAX {
        return url.to_string();
    }
    let mut out: String = url.chars().take(MAX.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn lightbox_image_source(url: &str) -> gpui_kit::ImageSource {
    if let Some(decoded) = decode_data_image_url(url) {
        return gpui_kit::ImageSource::Image(decoded);
    }
    gpui_kit::ImageSource::from(gpui_kit::SharedUri::from(url.to_string()))
}

fn decode_data_image_url(url: &str) -> Option<Arc<gpui_kit::Image>> {
    use base64::Engine as _;

    let rest = url
        .strip_prefix("data:")
        .or_else(|| url.strip_prefix("DATA:"))?;
    let (meta, payload) = rest.split_once(',')?;
    let (mime, is_base64) = match meta.strip_suffix(";base64") {
        Some(mime) => (mime, true),
        None => (meta, false),
    };
    let format = gpui_kit::ImageFormat::from_mime_type(mime)?;
    let bytes = if is_base64 {
        base64::engine::general_purpose::STANDARD
            .decode(payload)
            .ok()?
    } else {
        return None;
    };
    Some(Arc::new(gpui_kit::Image::from_bytes(format, bytes)))
}

impl MancerWorkspace {
    fn open_code_surface(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    fn open_terminal_surface(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    fn open_git_surface(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    fn open_browser_surface(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let desk = self.desk.clone();
        self.dock_area.update(cx, |area, cx| {
            open_or_focus_browser(area, &desk, window, cx);
        });
        self.close_surface_menu(cx);
    }

    fn open_diff_surface(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let desk = self.desk.clone();
        self.dock_area.update(cx, |area, cx| {
            open_or_focus_diff(area, &desk, window, cx);
        });
        self.close_surface_menu(cx);
    }

    fn show_surface(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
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

    fn close_surface_menu(&mut self, cx: &mut Context<Self>) {
        self.desk.update(cx, |desk, cx| {
            desk.surface_open = false;
            cx.notify();
        });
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
    let threads = DockLayout::tabs().panel_view(panel_handle(threads_panel), cx);
    let any_ops = flags.reviews || flags.jobs || flags.services;
    let left = if any_ops {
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
        DockLayout::v_split()
            .child(threads, Some(px(THREADS_SPLIT_HEIGHT)))
            .child(ops, Some(px(OPS_SPLIT_HEIGHT)))
    } else {
        threads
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

/// Add a missing tool panel, or remove one the user turned off.
///
/// An existing panel stays where the user dragged it.
fn apply_workspace_panels(
    area: &mut DockArea,
    desk: &Entity<Desk>,
    window: &mut Window,
    cx: &mut Context<DockArea>,
) {
    let (code, git, terminal) = {
        let desk = desk.read(cx);
        (desk.code_open, desk.git_open, desk.terminal_open)
    };
    let desk_files = desk.clone();
    sync_panel(
        area,
        PanelSlot {
            want: code,
            name: FilesPanel::NAME,
            placement: DockPlacement::Right,
            size: px(RIGHT_DOCK_WIDTH),
        },
        move |cx| cx.new(|cx| FilesPanel::new(desk_files.clone(), cx)),
        window,
        cx,
    );
    let desk_git = desk.clone();
    sync_panel(
        area,
        PanelSlot {
            want: git,
            name: GitPanel::NAME,
            placement: DockPlacement::Right,
            size: px(RIGHT_DOCK_WIDTH),
        },
        move |cx| cx.new(|cx| GitPanel::new(desk_git.clone(), cx)),
        window,
        cx,
    );
    let desk_term = desk.clone();
    sync_panel(
        area,
        PanelSlot {
            want: terminal,
            name: TerminalPanel::NAME,
            placement: DockPlacement::Bottom,
            size: px(BOTTOM_DOCK_HEIGHT),
        },
        move |cx| cx.new(|cx| TerminalPanel::new(desk_term.clone(), cx)),
        window,
        cx,
    );
}

struct PanelSlot {
    want: bool,
    name: &'static str,
    placement: DockPlacement,
    size: Pixels,
}

fn sync_panel<P>(
    area: &mut DockArea,
    slot: PanelSlot,
    make: impl FnOnce(&mut Context<DockArea>) -> Entity<P>,
    window: &mut Window,
    cx: &mut Context<DockArea>,
) where
    P: Panel,
{
    let PanelSlot {
        want,
        name,
        placement,
        size,
    } = slot;
    let present = find_panel_by_name(area, name, cx).is_some();
    if want && !present {
        let panel = make(cx);
        let had_dock = area.layout(placement).is_some();
        area.add_panel_view(panel_handle(panel), placement, Some(size), window, cx);
        if !had_dock {
            area.set_dock_size(placement, size, window, cx);
            area.set_dock_collapsible(placement, true, window, cx);
        }
    } else if !want && present {
        let entity = find_panel_by_name(area, name, cx).and_then(|id| {
            area.panel(id)
                .and_then(|panel| panel.view().downcast::<P>().ok())
        });
        if let Some(entity) = entity {
            area.remove_panel(entity, window, cx);
        }
    }
}

/// True when `name` is on screen: the center, or an open dock.
fn panel_is_showing(area: &DockArea, name: &str, cx: &App) -> bool {
    for placement in [
        DockPlacement::Center,
        DockPlacement::Left,
        DockPlacement::Right,
        DockPlacement::Bottom,
    ] {
        let Some(tree) = area.layout(placement) else {
            continue;
        };
        let here = tree.panels().any(|id| {
            area.panel(id)
                .is_some_and(|panel| panel.panel_name(cx) == name)
        });
        if !here {
            continue;
        }
        if placement == DockPlacement::Center || area.is_dock_open(placement) {
            return true;
        }
    }
    false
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
    desk.update(cx, |desk, cx| {
        if desk.section == super::settings::Section::Voice {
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

fn open_or_focus_file(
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

fn find_file_panel(area: &DockArea, path: &str, cx: &App) -> Option<PanelId> {
    for placement in [
        DockPlacement::Center,
        DockPlacement::Left,
        DockPlacement::Right,
        DockPlacement::Bottom,
    ] {
        let Some(tree) = area.layout(placement) else {
            continue;
        };
        for id in tree.panels() {
            let Some(panel) = area.panel(id) else {
                continue;
            };
            let Ok(file) = panel.view().downcast::<FilePanel>() else {
                continue;
            };
            if file.read(cx).path() == path {
                return Some(id);
            }
        }
    }
    None
}

fn file_tab_state(info: &PanelInfo) -> (String, String) {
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

fn open_or_focus_plan(
    area: &mut DockArea,
    desk: &Entity<Desk>,
    window: &mut Window,
    cx: &mut Context<DockArea>,
) {
    if let Some(id) = find_panel_by_name(area, PlanPanel::NAME, cx) {
        area.select_panel(id, window, cx);
        return;
    }
    let panel = cx.new(|cx| PlanPanel::new(desk.clone(), cx));
    area.add_panel_view(panel_handle(panel), DockPlacement::Center, None, window, cx);
}

fn open_or_focus_browser(
    area: &mut DockArea,
    desk: &Entity<Desk>,
    window: &mut Window,
    cx: &mut Context<DockArea>,
) {
    if let Some(id) = find_panel_by_name(area, BrowserPanel::NAME, cx) {
        area.select_panel(id, window, cx);
        return;
    }
    let panel = cx.new(|cx| BrowserPanel::new(desk.clone(), window, cx));
    area.add_panel_view(panel_handle(panel), DockPlacement::Center, None, window, cx);
}

fn open_browser_at(
    area: &mut DockArea,
    desk: &Entity<Desk>,
    url: &str,
    window: &mut Window,
    cx: &mut Context<DockArea>,
) {
    open_or_focus_browser(area, desk, window, cx);
    let Some(panel) = browser_panel_entity(area, cx) else {
        return;
    };
    panel.update(cx, |panel, cx| panel.navigate(url, window, cx));
}

fn browser_panel_entity(area: &DockArea, cx: &App) -> Option<Entity<BrowserPanel>> {
    let id = find_panel_by_name(area, BrowserPanel::NAME, cx)?;
    let panel = area.panel(id)?;
    let handle = PanelHandle::of(panel)?;
    handle.view().downcast::<BrowserPanel>().ok()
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
            .is_droppable()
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
            .when(group.is_panel_closable(panel.panel_id(cx), cx), |this| {
                let panel_id = panel.panel_id(cx);
                let group = group.clone();
                this.child(
                    icon_button(("close-title", ix))
                        .icon(IconName::Close)
                        .xsmall()
                        .ghost()
                        .tab_stop(false)
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            group.close(panel_id, window, cx);
                        }),
                )
            })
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

        let header = cx.theme().tab_bar_segmented;
        let editor = cx.theme().background;
        let border = cx.theme().border;
        let active_fg = cx.theme().tab_active_foreground;
        let inactive_fg = cx.theme().tab_foreground;
        let hover_bg = cx.theme().list_hover;
        let scroll = self.scroll_handle.clone();

        let strip = h_flex()
            .id("editor-tab-bar")
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .items_stretch()
            .overflow_x_scroll()
            .track_scroll(&scroll)
            .children(visible.into_iter().map(|ix| {
                let panel = &group.panels()[ix];
                let handle = PanelHandle::of(panel);
                let drag = group
                    .is_droppable()
                    .then(|| group.drag_panel(ix, cx))
                    .flatten();
                let selected = !collapsed && Some(ix) == displayed_ix;
                let closable = !collapsed && group.is_panel_closable(panel.panel_id(cx), cx);
                let label = match handle.and_then(|handle| handle.tab_name(cx)) {
                    Some(tab_name) => tab_name.into_any_element(),
                    None => Self::panel_title(panel, window, cx),
                };
                let fg = if selected { active_fg } else { inactive_fg };

                h_flex()
                    .id(("editor-tab", ix))
                    .h(px(BAR_HEIGHT))
                    .flex_shrink_0()
                    .px_3()
                    .gap_1()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_sm()
                    .text_color(fg)
                    .border_r_1()
                    .border_color(border)
                    .when(selected, |this| this.bg(editor))
                    .when(!selected, |this| this.hover(|style| style.bg(hover_bg)))
                    .child(label)
                    .when(closable, |this| {
                        let group = group.clone();
                        let panel_id = panel.panel_id(cx);
                        this.child(
                            icon_button(("close-tab", ix))
                                .icon(IconName::Close)
                                .xsmall()
                                .ghost()
                                .tab_stop(false)
                                .on_click(move |_, window, cx| {
                                    cx.stop_propagation();
                                    group.close(panel_id, window, cx);
                                }),
                        )
                    })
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
            .child(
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
            );

        let show_end = suffix.is_some();

        h_flex()
            .relative()
            .w_full()
            .h(px(BAR_HEIGHT))
            .min_h(px(BAR_HEIGHT))
            .flex_shrink_0()
            .items_stretch()
            .bg(header)
            .child(strip)
            .when(show_end, |this| {
                this.child(
                    h_flex()
                        .items_center()
                        .h_full()
                        .flex_shrink_0()
                        .px_2()
                        .gap_1()
                        .children(suffix),
                )
            })
            .child(
                div()
                    .id("editor-tab-border")
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .w_full()
                    .h(px(1.))
                    .bg(border),
            )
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
                    show_bots: desk.features.bots,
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
    PlanPanel,
    panel_name = "mancer-plan",
    closable = true,
    title_bar = true,
    inner_padding = false
);

impl Panel for PlanPanel {
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some("Plan".into())
    }

    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        "Plan"
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }

    fn zoom_control(&self, _: &App) -> Option<PanelControl> {
        None
    }
}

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

pub(super) fn build_prompt(plan: &ThreadPlan) -> String {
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

fn plan_text_view(
    desk: &mut Desk,
    target: Option<&mancer_protocol::TurnSource>,
    body: &str,
    cx: &mut Context<Desk>,
) -> Option<Entity<TextViewState>> {
    let target = target?;
    if body.is_empty() {
        return None;
    }
    let refresh = desk
        .plan_view
        .as_ref()
        .is_none_or(|(source, cached, _)| source != target || cached != body);
    if refresh {
        let rendered = super::transcript::prepare_markdown_links(body);
        let entity = cx.new(|cx| TextViewState::markdown(&rendered, cx));
        desk.plan_view = Some((target.clone(), body.to_string(), entity.clone()));
        return Some(entity);
    }
    desk.plan_view.as_ref().map(|(_, _, entity)| entity.clone())
}

fn plan_pane(
    cx: &mut Context<Desk>,
    plan: &ThreadPlan,
    document: Option<Entity<TextViewState>>,
    combo: Entity<gpui_kit::component::combobox::ComboboxState<SearchableVec<ChoiceItem>>>,
    model_label: String,
    busy: bool,
    has_thread: bool,
) -> AnyElement {
    let can_build = has_thread && !busy && (!plan.body.is_empty() || !plan.steps.is_empty());
    let body = if let Some(document) = document {
        let desk = cx.entity();
        div()
            .id("plan-doc")
            .size_full()
            .bg(cx.theme().background)
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .p_4()
            .gap_4()
            .child(
                div().w_full().min_w(px(0.)).child(
                    TextView::new(&document)
                        .selectable(true)
                        .link(|link, _| super::transcript::safe_text_view_link(link))
                        .on_link_click(move |url, event, _, cx| {
                            if let Some(target) = super::transcript::lightbox_target(url.as_ref()) {
                                desk.update(cx, |desk, cx| {
                                    desk.open_image_lightbox(target, cx);
                                });
                            } else if let Some(clean) =
                                crate::session::safe_browser_url(url.as_ref())
                            {
                                let position = event.position();
                                desk.update(cx, |desk, cx| {
                                    desk.offer_link_choice(clean, position, cx);
                                });
                            }
                        }),
                ),
            )
            .child(plan_rows(&plan.steps, cx, false))
            .into_any_element()
    } else {
        plan_rows(&plan.steps, cx, true)
    };
    div()
        .size_full()
        .flex()
        .flex_col()
        .bg(cx.theme().background)
        .child(plan_footer(cx, combo, model_label, can_build))
        .child(
            div().flex_1().min_h(px(0.)).overflow_hidden().child(
                center_row(
                    thread_column()
                        .h_full()
                        .debug_selector(|| "plan-column".to_string())
                        .child(body),
                )
                .h_full(),
            ),
        )
        .into_any_element()
}

fn plan_footer(
    cx: &mut Context<Desk>,
    combo: Entity<gpui_kit::component::combobox::ComboboxState<SearchableVec<ChoiceItem>>>,
    model_label: String,
    can_build: bool,
) -> AnyElement {
    let fallback: SharedString = if model_label.is_empty() {
        "model".into()
    } else {
        model_label.into()
    };
    h_flex()
        .id("plan-build-bar")
        .w_full()
        .flex_shrink_0()
        .justify_end()
        .items_center()
        .gap_2()
        .px_3()
        .py_2()
        .border_b_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().background)
        .child(
            Combobox::new(&combo)
                .small()
                .appearance(false)
                .p_0()
                .border_0()
                .h_auto()
                .menu_width(px(MODEL_MENU_WIDTH))
                .search_placeholder("Search models...")
                .footer({
                    let desk = cx.entity();
                    move |_, cx| manage_models_link("manage-plan-models", desk.clone(), cx)
                })
                .render_trigger(move |trigger, _, cx| {
                    let label = trigger
                        .selection()
                        .first()
                        .map(|(_, item)| item.label.clone())
                        .unwrap_or_else(|| fallback.clone());
                    chip_trigger(
                        "build-model-chip",
                        label,
                        trigger.is_open(),
                        MODEL_CHIP_LABEL_MAX,
                        cx,
                    )
                }),
        )
        .child(
            button("plan-build")
                .label("Build")
                .xsmall()
                .primary()
                .disabled(!can_build)
                .on_click(cx.listener(|desk, _, _, cx| {
                    desk.build_plan(cx);
                })),
        )
        .into_any_element()
}

fn plan_rows(steps: &[mancer_protocol::PlanStep], cx: &App, fill: bool) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    if steps.is_empty() {
        if !fill {
            return div().into_any_element();
        }
        return div()
            .size_full()
            .bg(cx.theme().background)
            .p_4()
            .text_sm()
            .text_color(muted)
            .child("No plan.")
            .into_any_element();
    }
    let foreground = cx.theme().foreground;
    let active = cx.theme().info;
    let heading = if steps.len() == 1 {
        "1 To-do".to_string()
    } else {
        format!("{} To-dos", steps.len())
    };
    let mut column = div().id("plan-todos").flex().flex_col().gap_3();
    if fill {
        column = column
            .size_full()
            .bg(cx.theme().background)
            .overflow_y_scroll()
            .p_4();
    }
    column = column.child(div().text_sm().text_color(muted).child(heading));
    for (index, step) in steps.iter().enumerate() {
        let (icon, mark, text) = match step.status.as_str() {
            "completed" => (AssetIcon::SquareCheck, muted, muted),
            "in_progress" => (AssetIcon::SquareDot, active, foreground),
            _ => (AssetIcon::Square, foreground, foreground),
        };
        column = column.child(
            h_flex()
                .w_full()
                .items_start()
                .gap_2()
                .line_height(gpui_kit::relative(1.))
                .child(
                    div()
                        .flex_none()
                        .debug_selector(move || format!("plan-todo-check-{index}"))
                        .child(Icon::from(icon).small().text_color(mark)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .text_sm()
                        .text_color(text)
                        .debug_selector(move || format!("plan-todo-label-{index}"))
                        .child(step.content.clone()),
                ),
        );
    }
    column.into_any_element()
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
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some("Settings".into())
    }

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
            div()
                .size_full()
                .flex()
                .flex_col()
                .bg(cx.theme().background)
                .child(settings::view(
                    desk,
                    cx,
                    settings::SettingsState {
                        section: desk.section,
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

define_desk_panel!(
    FilesPanel,
    panel_name = "mancer-files",
    closable = false,
    title_bar = true,
    inner_padding = false
);

impl FilesPanel {
    fn heading(&self, cx: &App) -> String {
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

/// One file, shown as a tab in the center next to the thread and settings.
pub(super) struct FilePanel {
    desk: Entity<Desk>,
    path: String,
    folder: String,
    read_sent: bool,
    focus_handle: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl FilePanel {
    pub(super) const NAME: &'static str = "mancer-file";

    pub(super) fn new(
        desk: Entity<Desk>,
        path: String,
        folder: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor = desk.read(cx).editor.clone();
        let subscriptions = vec![
            cx.observe(&desk, |_, _, cx| cx.notify()),
            cx.observe(&editor, |_, _, cx| cx.notify()),
        ];
        Self {
            desk,
            path,
            folder,
            read_sent: false,
            focus_handle: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }

    pub(super) fn path(&self) -> &str {
        &self.path
    }

    fn ensure_loaded(&mut self, cx: &mut Context<Self>) {
        let path = self.path.clone();
        if path.is_empty() {
            return;
        }
        let known = self.desk.read(cx).editor.read(cx).contains(&path);
        if known {
            return;
        }
        let folder = if self.folder.is_empty() {
            self.desk.read(cx).active_folder().unwrap_or("").to_string()
        } else {
            self.folder.clone()
        };
        if folder.is_empty() || self.read_sent {
            return;
        }
        self.read_sent = true;
        self.desk.update(cx, |desk, _| {
            desk.link.fs_read(folder, path);
        });
    }
}

impl Focusable for FilePanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EventEmitter<PanelEvent> for FilePanel {}

impl BasePanel for FilePanel {
    fn panel_name(&self) -> &'static str {
        Self::NAME
    }

    fn closable(&self, _: &App) -> bool {
        true
    }

    fn zoomable(&self, _: &App) -> bool {
        false
    }

    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(Self::NAME);
        state.info = PanelInfo::panel(serde_json::json!({
            "path": self.path,
            "folder": self.folder,
        }));
        state
    }

    fn set_active(&mut self, active: bool, _: &mut Window, cx: &mut Context<Self>) {
        if !active {
            return;
        }
        self.ensure_loaded(cx);
        let path = self.path.clone();
        self.desk.update(cx, |desk, cx| {
            desk.editor
                .update(cx, |editor, cx| editor.focus_path(&path, cx));
        });
    }

    fn on_removed(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let path = self.path.clone();
        self.desk.update(cx, |desk, cx| {
            desk.editor
                .update(cx, |editor, cx| editor.close_path(&path, cx));
        });
    }
}

impl Panel for FilePanel {
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        let name = self.path.rsplit('/').next().unwrap_or(self.path.as_str());
        if name.is_empty() {
            Some("File".into())
        } else {
            Some(name.to_string().into())
        }
    }

    fn title(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.path.is_empty() {
            return "File".to_string();
        }
        self.desk.read(cx).editor.read(cx).tab_title(&self.path)
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }

    fn zoom_control(&self, _: &App) -> Option<PanelControl> {
        None
    }
}

impl Render for FilePanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let path = self.path.clone();
        let editor = self.desk.read(cx).editor.clone();
        editor.update(cx, |editor, cx| editor.view_for_path(&path, window, cx))
    }
}

define_desk_panel!(
    TerminalPanel,
    panel_name = "mancer-terminal",
    closable = false,
    title_bar = true,
    inner_padding = false
);

impl TerminalPanel {
    /// Shell label and live flag for the single panel header. `None` without a folder.
    fn header_status(&self, cx: &App) -> Option<(SharedString, bool)> {
        let desk = self.desk.read(cx);
        desk.active_folder()?;
        let terminal = desk.terminal.read(cx);
        Some((terminal.chrome_label(), terminal.is_live()))
    }
}

impl Panel for TerminalPanel {
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some("Terminal".into())
    }

    fn title(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let status = self.header_status(cx);
        h_flex()
            .w_full()
            .h_5()
            .min_w(px(0.))
            .items_center()
            .gap_2()
            .child(
                h_flex()
                    .flex_shrink_0()
                    .h_5()
                    .items_center()
                    .child("Terminal"),
            )
            .when_some(status, |this, (label, _)| {
                this.child(
                    h_flex()
                        .flex_1()
                        .h_5()
                        .min_w(px(0.))
                        .items_center()
                        .overflow_hidden()
                        .child(
                            div()
                                .min_w(px(0.))
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .text_color(cx.theme().muted_foreground)
                                .child(label),
                        ),
                )
            })
    }

    fn title_suffix(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (live, dot) = {
            let (_, live) = self.header_status(cx)?;
            let dot = if live {
                cx.theme().green
            } else {
                cx.theme().muted_foreground
            };
            (live, dot)
        };
        Some(
            h_flex()
                .flex_shrink_0()
                .items_center()
                .gap_1()
                .ml_2()
                .child(
                    h_flex()
                        .h_5()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .flex_shrink_0()
                                .size(px(6.))
                                .rounded_full_style(cx)
                                .bg(dot),
                        )
                        .child(
                            div()
                                .text_color(cx.theme().muted_foreground)
                                .child(if live { "live" } else { "idle" }),
                        ),
                )
                .child(
                    icon_button("term-restart")
                        .icon(IconName::RotateCw)
                        .xsmall()
                        .ghost()
                        .tooltip("Restart")
                        .on_click(cx.listener(|panel, _, _, cx| {
                            panel.desk.update(cx, |desk, cx| {
                                desk.terminal
                                    .update(cx, |terminal, cx| terminal.restart(cx));
                            });
                        })),
                )
                .child(
                    icon_button("term-close")
                        .icon(IconName::Close)
                        .xsmall()
                        .ghost()
                        .tooltip("Close")
                        .on_click(cx.listener(|panel, _, _, cx| {
                            panel.desk.update(cx, |desk, cx| {
                                desk.terminal
                                    .update(cx, |terminal, cx| terminal.close_session(cx));
                            });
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

impl Render for TerminalPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (has_folder, terminal) = {
            let desk = self.desk.read(cx);
            (desk.terminal_folder().is_some(), desk.terminal.clone())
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

    fn title_suffix(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        Some(
            icon_button("git-pane-close")
                .icon(IconName::Close)
                .xsmall()
                .ghost()
                .tooltip("Close")
                .on_click(cx.listener(|panel, _, _, cx| {
                    panel.desk.update(cx, |desk, cx| desk.close_git(cx));
                })),
        )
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
        DockArea, DockAreaState, DockPlacement, DockSkin, PanelInfo, PanelState,
    };
    use gpui_kit::{AppContext as _, Entity, px, size};
    use mancer_protocol::{GitRepoInfo, GitRepoKind, PlanStep, ReviewRow};

    use super::{
        DeskGlobal, LAYOUT_VERSION, MancerWorkspace, browser_panel_entity, load_layout_state,
        register_all_panels, save_layout_state,
    };
    use crate::desk::{Desk, DiffSource, ThreadPlan, ToggleCode, ToggleGit, ToggleTerminal};
    use crate::session::Link;

    #[test]
    fn build_prompt_names_the_plan_and_lists_tasks() {
        let plan = ThreadPlan {
            title: "Add the route".to_string(),
            body: "# Add the route\n".to_string(),
            steps: vec![
                PlanStep {
                    content: "Add the route".to_string(),
                    priority: "high".to_string(),
                    status: "pending".to_string(),
                },
                PlanStep {
                    content: "   ".to_string(),
                    priority: "medium".to_string(),
                    status: "pending".to_string(),
                },
            ],
        };
        assert_eq!(
            super::build_prompt(&plan),
            "Implement the plan \"Add the route\".\n- Add the route"
        );
    }

    #[test]
    fn build_prompt_without_a_title_still_lists_tasks() {
        let plan = ThreadPlan {
            title: "  ".to_string(),
            body: String::new(),
            steps: vec![PlanStep {
                content: "Ship it".to_string(),
                priority: "medium".to_string(),
                status: "pending".to_string(),
            }],
        };
        assert_eq!(super::build_prompt(&plan), "Implement the plan.\n- Ship it");
    }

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

        // Without a thread folder (e.g. Chief), ToggleCode stays closed while
        // ToggleTerminal falls back to a host folder and opens the Bottom dock.
        cx.update(|window, cx| {
            desk.update(cx, |desk, cx| {
                desk.toggle_code(&ToggleCode, window, cx);
                desk.toggle_terminal(&ToggleTerminal, window, cx);
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert!(!area.read(cx).is_dock_open(DockPlacement::Right));
            assert!(area.read(cx).is_dock_open(DockPlacement::Bottom));
        });

        // With an active folder, ToggleCode also opens the Right dock.
        cx.update(|window, cx| {
            desk.update(cx, |desk, cx| {
                desk.thread.folder = Some("/tmp/mancer-test".to_string());
                desk.toggle_code(&ToggleCode, window, cx);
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
                    repos: Vec::new(),
                    pr_url: String::new(),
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
            let file = cx.new(|cx| {
                super::FilePanel::new(desk.clone(), "src/main.rs".to_string(), String::new(), cx)
            });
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
            assert!(!file.read(cx).zoomable(cx));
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
            assert!(file.read(cx).zoom_control(cx).is_none());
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
    fn opening_a_plan_adds_a_center_tab_beside_the_chat(cx: &mut TestAppContext) {
        let (desk, workspace, cx) = init_test_workspace(cx);
        let area = workspace.read_with(cx, |ws, _| ws.dock_area.clone());

        cx.update(|_, cx| {
            let left = panel_names(&area, DockPlacement::Left, cx);
            assert!(!left.contains(&"mancer-plan"), "{left:?}");
        });

        cx.update(|_, cx| {
            desk.update(cx, |_desk, cx| {
                cx.emit(super::DeskEvent::OpenPlan);
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let center = panel_names(&area, DockPlacement::Center, cx);
            let left = panel_names(&area, DockPlacement::Left, cx);
            assert!(center.contains(&"mancer-chat"), "{center:?}");
            assert!(center.contains(&"mancer-plan"), "{center:?}");
            assert!(!left.contains(&"mancer-plan"), "{left:?}");
        });

        cx.update(|_, cx| {
            desk.update(cx, |_desk, cx| {
                cx.emit(super::DeskEvent::OpenPlan);
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let center = panel_names(&area, DockPlacement::Center, cx);
            assert_eq!(
                center.iter().filter(|name| **name == "mancer-plan").count(),
                1
            );
        });
    }

    #[gpui_kit::test]
    fn a_document_without_todos_opens_the_plan_tab(cx: &mut TestAppContext) {
        let (desk, workspace, cx) = init_test_workspace(cx);
        let area = workspace.read_with(cx, |ws, _| ws.dock_area.clone());
        let source = mancer_protocol::TurnSource::Agent {
            agent: "claude-code".to_string(),
            thread_id: "t1".to_string(),
        };
        cx.update(|_, cx| {
            desk.update(cx, |desk, cx| {
                desk.thread.target = Some(source.clone());
                desk.apply(
                    vec![crate::session::Note::Notice(
                        mancer_protocol::ServerNotice::Plan {
                            source,
                            entries: Vec::new(),
                            title: "Test plan".to_string(),
                            body: "# Test plan\n\nShip it.\n".to_string(),
                            replace_body: true,
                            replace_steps: false,
                        },
                    )],
                    cx,
                );
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let center = panel_names(&area, DockPlacement::Center, cx);
            assert!(center.contains(&"mancer-plan"), "{center:?}");
        });
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        let bounds = cx
            .debug_bounds("plan-column")
            .unwrap_or_else(|| panic!("plan column is on screen"));
        assert!(
            bounds.size.width <= px(crate::desk::pane::THREAD_COLUMN_WIDTH + 1.),
            "plan width {:?} is wider than the chat column",
            bounds.size.width
        );
        assert!(
            bounds.size.width > px(400.),
            "plan width {:?} is too narrow",
            bounds.size.width
        );
    }

    #[gpui_kit::test]
    fn a_todo_checkbox_sits_inline_with_its_label(cx: &mut TestAppContext) {
        let (desk, _, cx) = init_test_workspace(cx);
        let source = mancer_protocol::TurnSource::Agent {
            agent: "claude-code".to_string(),
            thread_id: "t1".to_string(),
        };
        cx.update(|_, cx| {
            desk.update(cx, |desk, cx| {
                desk.thread.target = Some(source.clone());
                desk.apply(
                    vec![crate::session::Note::Notice(
                        mancer_protocol::ServerNotice::Plan {
                            source,
                            entries: vec![mancer_protocol::PlanStep {
                                content: "Commit the test plan to the registry".to_string(),
                                priority: "medium".to_string(),
                                status: "pending".to_string(),
                            }],
                            title: "Test plan".to_string(),
                            body: "# Test plan\n\n## Goal\n\nShip it.\n".to_string(),
                            replace_body: true,
                            replace_steps: true,
                        },
                    )],
                    cx,
                );
            });
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        let check = cx
            .debug_bounds("plan-todo-check-0")
            .unwrap_or_else(|| panic!("todo checkbox is on screen"));
        let label = cx
            .debug_bounds("plan-todo-label-0")
            .unwrap_or_else(|| panic!("todo label is on screen"));
        let check_mid = check.origin.y + check.size.height / 2.;
        let label_mid = label.origin.y + label.size.height / 2.;
        let delta = if check_mid > label_mid {
            check_mid - label_mid
        } else {
            label_mid - check_mid
        };
        assert!(
            delta <= px(1.),
            "checkbox center {check_mid:?} is not inline with label center {label_mid:?}"
        );
    }

    #[gpui_kit::test]
    fn opening_a_file_adds_a_center_tab_beside_the_thread(cx: &mut TestAppContext) {
        let (desk, workspace, cx) = init_test_workspace(cx);
        let area = workspace.read_with(cx, |ws, _| ws.dock_area.clone());

        cx.update(|window, cx| {
            desk.update(cx, |desk, cx| {
                desk.thread.folder = Some("/tmp/mancer-test".to_string());
                desk.toggle_code(&ToggleCode, window, cx);
                desk.editor.update(cx, |editor, cx| {
                    editor.open_file("src/main.rs", "fn main() {}\n", "v1", cx);
                    editor.set_folder("src/main.rs", "/tmp/mancer-test");
                });
                cx.emit(super::DeskEvent::OpenFile("src/main.rs".into()));
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let center = panel_names(&area, DockPlacement::Center, cx);
            let right = panel_names(&area, DockPlacement::Right, cx);
            assert!(center.contains(&"mancer-chat"), "{center:?}");
            assert!(center.contains(&"mancer-file"), "{center:?}");
            assert!(right.contains(&"mancer-files"), "{right:?}");
            assert!(!right.contains(&"mancer-file"), "{right:?}");
            assert!(!center.contains(&"mancer-files"), "{center:?}");
        });

        // A second open of the same path focuses the tab. It does not add another.
        cx.update(|_, cx| {
            desk.update(cx, |_desk, cx| {
                cx.emit(super::DeskEvent::OpenFile("src/main.rs".into()));
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let center = panel_names(&area, DockPlacement::Center, cx);
            assert_eq!(
                center.iter().filter(|name| **name == "mancer-file").count(),
                1
            );
        });
    }

    fn panel_names(
        area: &Entity<DockArea>,
        placement: DockPlacement,
        cx: &gpui_kit::App,
    ) -> Vec<&'static str> {
        let area = area.read(cx);
        let Some(tree) = area.layout(placement) else {
            return Vec::new();
        };
        tree.panels()
            .filter_map(|id| area.panel(id).map(|panel| panel.panel_name(cx)))
            .collect()
    }

    #[gpui_kit::test]
    fn opening_browser_adds_a_center_tab(cx: &mut TestAppContext) {
        let (_desk, workspace, cx) = init_test_workspace(cx);
        let area = workspace.read_with(cx, |ws, _| ws.dock_area.clone());
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| ws.open_browser_surface(window, cx));
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let center = panel_names(&area, DockPlacement::Center, cx);
            assert!(center.contains(&"mancer-browser"), "{center:?}");
        });
    }

    #[gpui_kit::test]
    fn a_link_click_asks_for_preview_or_the_default_browser(cx: &mut TestAppContext) {
        let (desk, _workspace, cx) = init_test_workspace(cx);
        cx.update(|_, cx| {
            desk.update(cx, |desk, cx| {
                desk.offer_link_choice(
                    "http://127.0.0.1:41000/".to_string(),
                    gpui_kit::point(px(48.), px(96.)),
                    cx,
                );
            });
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        assert!(
            cx.debug_bounds("link-choice-card").is_some(),
            "link choice card is on screen"
        );
        assert!(cx.debug_bounds("link-choice-preview").is_some());
        assert!(cx.debug_bounds("link-choice-browser").is_some());
        cx.update(|_, cx| {
            assert_eq!(
                desk.read(cx)
                    .link_choice
                    .as_ref()
                    .map(|choice| choice.url.as_str()),
                Some("http://127.0.0.1:41000/")
            );
        });
    }

    #[gpui_kit::test]
    fn preview_choice_opens_the_built_in_browser_at_the_link(cx: &mut TestAppContext) {
        let (desk, workspace, cx) = init_test_workspace(cx);
        let area = workspace.read_with(cx, |ws, _| ws.dock_area.clone());
        cx.update(|_, cx| {
            desk.update(cx, |desk, cx| {
                desk.offer_link_choice(
                    "http://127.0.0.1:41000/".to_string(),
                    gpui_kit::point(px(48.), px(96.)),
                    cx,
                );
            });
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        let preview = cx
            .debug_bounds("link-choice-preview")
            .unwrap_or_else(|| panic!("preview choice is on screen"));
        cx.simulate_click(preview.center(), gpui_kit::Modifiers::default());
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        cx.update(|_, cx| {
            assert!(desk.read(cx).link_choice.is_none());
            let center = panel_names(&area, DockPlacement::Center, cx);
            assert!(center.contains(&"mancer-browser"), "{center:?}");
            let panel = browser_panel_entity(area.read(cx), cx)
                .unwrap_or_else(|| panic!("browser panel is open"));
            assert_eq!(panel.read(cx).current_url(), "http://127.0.0.1:41000/");
        });
    }

    #[gpui_kit::test]
    fn default_browser_choice_opens_the_system_browser(cx: &mut TestAppContext) {
        let (desk, _workspace, cx) = init_test_workspace(cx);
        cx.update(|_, cx| {
            desk.update(cx, |desk, cx| {
                desk.offer_link_choice(
                    "https://example.com/docs".to_string(),
                    gpui_kit::point(px(48.), px(96.)),
                    cx,
                );
            });
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        let browser = cx
            .debug_bounds("link-choice-browser")
            .unwrap_or_else(|| panic!("default browser choice is on screen"));
        cx.simulate_click(browser.center(), gpui_kit::Modifiers::default());
        cx.run_until_parked();
        assert_eq!(
            cx.opened_url(),
            Some("https://example.com/docs".to_string())
        );
        cx.update(|_, cx| {
            assert!(desk.read(cx).link_choice.is_none());
        });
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

        cx.update(|window, cx| {
            desk.update(cx, |desk, cx| desk.close_git(cx));
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert!(!desk.read(cx).git_open);
            assert!(!panel_names(&area, DockPlacement::Right, cx).contains(&"mancer-git"));
        });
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

    #[gpui_kit::test]
    fn unfocused_thread_events_post_system_notifications_and_click_opens_thread(
        cx: &mut TestAppContext,
    ) {
        use mancer_protocol::{
            PermissionRequest, RequestId, RequestSource, ServerNotice, ThreadRow, ToolKind,
            TurnSource,
        };

        cx.update(|cx| {
            cx.set_app_identity("mancer", "Mancer");
        });
        let (desk, _workspace, cx) = init_test_workspace(cx);
        let open = TurnSource::Agent {
            agent: "harn".to_string(),
            thread_id: "t-open".to_string(),
        };
        let other = TurnSource::Agent {
            agent: "claude-code".to_string(),
            thread_id: "t-other".to_string(),
        };

        cx.update(|_, cx| {
            desk.update(cx, |desk, cx| {
                desk.window_active = true;
                desk.thread.target = Some(open.clone());
                desk.thread.threads = vec![
                    ThreadRow {
                        target: open.clone(),
                        title: "Open thread".to_string(),
                        updated_at: String::new(),
                        folder: None,
                        busy: false,
                    },
                    ThreadRow {
                        target: other.clone(),
                        title: "Background fix".to_string(),
                        updated_at: String::new(),
                        folder: None,
                        busy: true,
                    },
                ];
                // Initial approvals load must not notify.
                desk.apply(
                    vec![crate::session::Note::Approvals(vec![PermissionRequest {
                        id: RequestId::new("req-init").unwrap_or_else(|error| panic!("{error:?}")),
                        source: RequestSource::Agent {
                            agent: "claude-code".to_string(),
                            thread_id: "t-other".to_string(),
                        },
                        kind: ToolKind::Edit,
                        title: "Edit Cargo.toml".to_string(),
                        command: None,
                        path: None,
                        project: None,
                        resource: None,
                        input: String::new(),
                        expires_unix: None,
                        requires_human: false,
                    }])],
                    cx,
                );
                // Focused thread TurnEnded must not notify.
                desk.apply(
                    vec![crate::session::Note::Notice(ServerNotice::TurnEnded {
                        source: open.clone(),
                    })],
                    cx,
                );
                // Cancelled background turn must not notify on TurnEnded.
                desk.apply(
                    vec![
                        crate::session::Note::Cancelled {
                            target: other.clone(),
                        },
                        crate::session::Note::Notice(ServerNotice::TurnEnded {
                            source: other.clone(),
                        }),
                    ],
                    cx,
                );
            });
        });
        cx.run_until_parked();
        assert!(cx.delivered_system_notifications().is_empty());

        // Start a new background turn, then emit Error + TurnEnded + PromptFailed:
        // only one failure notification should post.
        cx.update(|_, cx| {
            desk.update(cx, |desk, cx| {
                desk.apply(
                    vec![
                        crate::session::Note::Notice(ServerNotice::TurnStarted {
                            source: other.clone(),
                            text: "work".to_string(),
                        }),
                        crate::session::Note::Notice(ServerNotice::Error {
                            source: Some(other.clone()),
                            message: "boom".to_string(),
                        }),
                        crate::session::Note::Notice(ServerNotice::TurnEnded {
                            source: other.clone(),
                        }),
                        crate::session::Note::PromptFailed {
                            target: other.clone(),
                            message: "boom".to_string(),
                        },
                    ],
                    cx,
                );
            });
        });
        cx.run_until_parked();
        let delivered = cx.delivered_system_notifications();
        assert_eq!(delivered.len(), 1);
        assert_eq!(delivered[0].title, "Turn failed");
        assert_eq!(delivered[0].body, "claude-code: Background fix");

        // Clicking the notification switches the pending target to that thread.
        let tag = delivered[0].tag.clone();
        cx.simulate_system_notification_response(gpui::SystemNotificationResponse {
            tag,
            action_id: None,
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let pending = desk.read(cx).thread.pending_target.clone();
            assert_eq!(pending, Some(mancer_protocol::OpenTarget::from(other)));
        });
    }

    #[gpui_kit::test]
    fn notification_click_keeps_a_waiting_question(cx: &mut TestAppContext) {
        use mancer_protocol::{
            QuestionRequest, RequestId, RequestSource, ServerNotice, ThreadRow, TurnSource,
        };

        cx.update(|cx| {
            cx.set_app_identity("mancer", "Mancer");
        });
        let (desk, _workspace, cx) = init_test_workspace(cx);
        let open = TurnSource::Agent {
            agent: "harn".to_string(),
            thread_id: "t-open".to_string(),
        };
        let other = TurnSource::Agent {
            agent: "harn".to_string(),
            thread_id: "t-ask".to_string(),
        };
        let question_id = RequestId::new("q-wait").unwrap_or_else(|error| panic!("{error:?}"));

        cx.update(|_, cx| {
            desk.update(cx, |desk, cx| {
                desk.window_active = true;
                desk.thread.target = Some(open.clone());
                desk.thread.threads = vec![
                    ThreadRow {
                        target: open.clone(),
                        title: "Open thread".to_string(),
                        updated_at: String::new(),
                        folder: None,
                        busy: false,
                    },
                    ThreadRow {
                        target: other.clone(),
                        title: "Fun questions".to_string(),
                        updated_at: String::new(),
                        folder: None,
                        busy: true,
                    },
                ];
                desk.apply(
                    vec![crate::session::Note::Questions(vec![QuestionRequest {
                        id: question_id.clone(),
                        source: RequestSource::Agent {
                            agent: "harn".to_string(),
                            thread_id: "t-ask".to_string(),
                        },
                        prompt: "What is your favorite color?".to_string(),
                        choices: Vec::new(),
                    }])],
                    cx,
                );
            });
        });
        cx.run_until_parked();
        assert!(cx.delivered_system_notifications().is_empty());

        cx.update(|_, cx| {
            desk.update(cx, |desk, cx| {
                desk.apply(
                    vec![crate::session::Note::Notice(
                        ServerNotice::QuestionRequested {
                            request: QuestionRequest {
                                id: question_id.clone(),
                                source: RequestSource::Agent {
                                    agent: "harn".to_string(),
                                    thread_id: "t-ask".to_string(),
                                },
                                prompt: "What is your favorite color?".to_string(),
                                choices: Vec::new(),
                            },
                        },
                    )],
                    cx,
                );
            });
        });
        cx.run_until_parked();
        let delivered = cx.delivered_system_notifications();
        assert_eq!(delivered.len(), 1);
        assert_eq!(delivered[0].title, "Question waiting");
        assert_eq!(delivered[0].body, "harn: Fun questions");
        assert!(!delivered[0].body.contains("favorite"));

        let tag = delivered[0].tag.clone();
        cx.simulate_system_notification_response(gpui::SystemNotificationResponse {
            tag,
            action_id: None,
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let desk = desk.read(cx);
            assert_eq!(
                desk.thread.pending_target.clone(),
                Some(mancer_protocol::OpenTarget::from(other.clone()))
            );
            assert_eq!(desk.questions.len(), 1);
            assert!(
                desk.questions
                    .values()
                    .any(|request| request.id == question_id)
            );
            assert!(desk.answering.is_empty());
        });
    }
}
