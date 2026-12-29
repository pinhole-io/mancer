use super::types::PanelSlot;
use super::workspace_prompt::feature_off;
use super::*;

pub(super) fn sync_feature_panels(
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

/// Add a missing tool panel, or remove one the user turned off.
///
/// An existing panel stays where the user dragged it.
pub(super) fn apply_workspace_panels(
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

pub(super) fn sync_panel<P>(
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
pub(super) fn panel_is_showing(area: &DockArea, name: &str, cx: &App) -> bool {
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

pub(super) fn find_panel_by_name(area: &DockArea, name: &str, cx: &App) -> Option<PanelId> {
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

pub(super) fn find_file_panel(area: &DockArea, path: &str, cx: &App) -> Option<PanelId> {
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

pub(super) fn browser_panel_entity(area: &DockArea, cx: &App) -> Option<Entity<BrowserPanel>> {
    let id = find_panel_by_name(area, BrowserPanel::NAME, cx)?;
    let panel = area.panel(id)?;
    let handle = PanelHandle::of(panel)?;
    handle.view().downcast::<BrowserPanel>().ok()
}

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
