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

mod bar;
mod desk_toggle;
mod diff_view;
mod file_panel;
mod layer;
mod layout;
mod panel;
mod panel_diff;
mod plan;
mod surface_list;
mod tab_group;
mod terminal;
mod types;
mod workspace_prompt;

use desk_toggle::file_tab_state;
pub(super) use file_panel::FilePanel;
#[cfg(test)]
use layout::{load_layout_state, save_layout_state};
#[cfg(test)]
use panel::browser_panel_entity;
use surface_list::SurfaceList;
pub(super) use types::SettingsPanel;
pub(super) use workspace_prompt::build_prompt;
use workspace_prompt::set_dock_open;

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

define_desk_panel!(
    ThreadsPanel,
    panel_name = "mancer-threads",
    closable = false,
    title_bar = false,
    inner_padding = false
);

define_desk_panel!(
    ReviewsPanel,
    panel_name = "mancer-reviews",
    closable = false,
    title_bar = true,
    inner_padding = false
);

define_desk_panel!(
    JobsPanel,
    panel_name = "mancer-jobs",
    closable = false,
    title_bar = true,
    inner_padding = false
);

define_desk_panel!(
    ServicesPanel,
    panel_name = "mancer-services",
    closable = false,
    title_bar = true,
    inner_padding = false
);

define_desk_panel!(
    PlanPanel,
    panel_name = "mancer-plan",
    closable = true,
    title_bar = true,
    inner_padding = false
);

define_desk_panel!(
    ChatPanel,
    panel_name = "mancer-chat",
    closable = false,
    title_bar = false,
    inner_padding = false
);

define_desk_panel!(
    DiffPanel,
    panel_name = "mancer-diff",
    closable = true,
    title_bar = true,
    inner_padding = false
);

define_desk_panel!(
    FilesPanel,
    panel_name = "mancer-files",
    closable = false,
    title_bar = true,
    inner_padding = false
);

define_desk_panel!(
    TerminalPanel,
    panel_name = "mancer-terminal",
    closable = false,
    title_bar = true,
    inner_padding = false
);

define_desk_panel!(
    GitPanel,
    panel_name = "mancer-git",
    closable = false,
    title_bar = true,
    inner_padding = false
);

#[cfg(test)]
mod tests;
