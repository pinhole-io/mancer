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

mod adds_tests;
mod click_tests;
mod label_tests;
mod open_tests;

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
