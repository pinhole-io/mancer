use super::*;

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
            cx.emit(super::super::DeskEvent::OpenDiff);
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
