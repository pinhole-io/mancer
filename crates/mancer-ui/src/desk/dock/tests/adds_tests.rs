use super::*;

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
            cx.emit(super::super::DeskEvent::OpenFile("src/main.rs".into()));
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
            cx.emit(super::super::DeskEvent::OpenFile("src/main.rs".into()));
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
