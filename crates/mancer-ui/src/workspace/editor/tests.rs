use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::TestAppContext;
use gpui_kit::base::Root;
use gpui_kit::{AppContext as _, Entity, px, size};

use super::{CodeEditor, EditorEvent, FileTab, TabCut, close_tabs, language_from_path, tab_name};

#[gpui_kit::test]
fn editor_tab_open_edit_save_and_conflict_flow(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::theme::apply_mancer_theme(cx);
    });

    let saved: Rc<RefCell<Vec<(String, String)>>> = Rc::new(RefCell::new(Vec::new()));
    let editor_holder: Rc<RefCell<Option<Entity<CodeEditor>>>> = Rc::new(RefCell::new(None));
    let editor_slot = editor_holder.clone();

    let (_, cx) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(CodeEditor::new);
        *editor_slot.borrow_mut() = Some(editor.clone());
        Root::new(editor, window, cx)
    });
    cx.simulate_resize(size(px(900.), px(600.)));
    cx.run_until_parked();

    let Some(editor) = editor_holder.borrow_mut().take() else {
        panic!("editor was not initialized");
    };

    let _keep_sub = cx.update(|_, cx| {
        let saved_ref = saved.clone();
        cx.subscribe(&editor, move |_, event: &EditorEvent, _| {
            if let EditorEvent::Save { path, text, .. } = event {
                saved_ref.borrow_mut().push((path.clone(), text.clone()));
            }
        })
    });

    // Open file and sync tabs via frame draw.
    cx.update(|window, cx| {
        editor.update(cx, |ed, cx| {
            ed.open_file("src/main.rs", "fn main() {}\n", "v1", cx);
            ed.sync_tabs(window, cx);
        });
        window.draw(cx).clear(cx);
    });
    cx.run_until_parked();

    cx.update(|_, cx| {
        let ed = editor.read(cx);
        assert_eq!(ed.tabs.len(), 1);
        assert!(!ed.tabs[0].dirty);
        assert_eq!(ed.tabs[0].current_text(cx), "fn main() {}\n");
    });

    // Edit EditorState via user input (`insert`) -> emits InputEvent::Change and marks tab dirty.
    cx.update(|window, cx| {
        let state = editor.read(cx).tabs[0].state.clone();
        let Some(state) = state else {
            panic!("EditorState was not created");
        };
        state.update(cx, |s, cx| {
            s.insert("// edited\n", window, cx);
        });
    });
    cx.run_until_parked();

    cx.update(|_, cx| {
        assert!(editor.read(cx).tabs[0].dirty);
    });

    // Save emits EditorEvent::Save with updated text.
    cx.update(|_, cx| {
        editor.update(cx, |ed, cx| ed.save_path("src/main.rs", false, cx));
    });
    cx.run_until_parked();
    assert_eq!(
        saved.borrow().as_slice(),
        [(
            "src/main.rs".to_string(),
            "// edited\nfn main() {}\n".to_string()
        )]
    );

    // External update while dirty triggers conflict banner; forced reload clears it.
    cx.update(|window, cx| {
        editor.update(cx, |ed, cx| {
            ed.open_file("src/main.rs", "fn main() { /* disk */ }\n", "v2", cx);
        });
        window.draw(cx).clear(cx);
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        assert_eq!(editor.read(cx).conflict.as_deref(), Some("src/main.rs"));
    });

    cx.update(|window, cx| {
        editor.update(cx, |ed, cx| {
            ed.force.push("src/main.rs".to_string());
            ed.open_file("src/main.rs", "fn main() { /* disk */ }\n", "v2", cx);
            ed.sync_tabs(window, cx);
        });
        window.draw(cx).clear(cx);
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        assert!(editor.read(cx).conflict.is_none());
        assert_eq!(
            editor.read(cx).tabs[0].current_text(cx),
            "fn main() { /* disk */ }\n"
        );
    });
}

#[test]
fn close_one_keeps_the_other_files() {
    let mut tabs = vec![
        FileTab::open("a.rs", "a\n", "0"),
        FileTab::open("b.rs", "b\n", "0"),
        FileTab::open("c.rs", "c\n", "0"),
    ];
    let mut active = 0;
    assert!(close_tabs(&mut tabs, &mut active, 1, TabCut::One));
    assert_eq!(
        tabs.iter().map(|tab| tab.path.as_str()).collect::<Vec<_>>(),
        ["a.rs", "c.rs"]
    );
    assert_eq!(active, 0);
}

#[test]
fn language_from_path_maps_supported_extensions() {
    assert_eq!(language_from_path("src/main.rs"), "rust");
    assert_eq!(language_from_path("app.tsx"), "tsx");
    assert_eq!(language_from_path("Cargo.toml"), "toml");
    assert_eq!(language_from_path("README.md"), "markdown");
    assert_eq!(language_from_path("notes.txt"), "text");
    assert_eq!(tab_name("crates/mancer-ui/src/main.rs"), "main.rs");
}

#[gpui_kit::test]
fn editor_shows_syntax_errors_and_clears_them_after_a_fix(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::theme::apply_mancer_theme(cx);
    });
    let holder: Rc<RefCell<Option<Entity<CodeEditor>>>> = Rc::new(RefCell::new(None));
    let slot = holder.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(CodeEditor::new);
        *slot.borrow_mut() = Some(editor.clone());
        Root::new(editor, window, cx)
    });
    let editor = holder.borrow_mut().take().unwrap();
    let count = |cx: &mut gpui_kit::VisualTestContext| {
        cx.run_until_parked();
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        cx.update(|_, cx| {
            let state = editor.read(cx).tabs[0].state.clone().unwrap();
            state.read(cx).diagnostics().map_or(0, |set| set.len())
        })
    };
    cx.update(|window, cx| {
        editor.update(cx, |ed, cx| {
            ed.open_file("main.rs", "fn main( {\n", "v1", cx);
            ed.sync_tabs(window, cx);
        });
    });
    assert!(count(cx) > 0);
    cx.update(|window, cx| {
        editor.update(cx, |ed, cx| {
            ed.open_file("main.rs", "fn main() {}\n", "v2", cx);
            ed.sync_tabs(window, cx);
        });
    });
    assert_eq!(count(cx), 0);
}
