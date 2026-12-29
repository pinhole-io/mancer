use std::cell::RefCell;
use std::rc::Rc;

use alacritty_terminal::term::TermMode;
use gpui_kit::TestAppContext;
use gpui_kit::base::Root;
use gpui_kit::component::input::{Copy, Paste};
use gpui_kit::{AppContext as _, ClipboardItem, Entity, px, size};

use super::{TerminalEvent, TerminalView, bracket_paste, encode_key, grid_size};

#[test]
fn keys_match_the_terminal_modes() {
    assert_eq!(
        encode_key("a", Some("a"), true, false, false, false).as_deref(),
        Some(&[1][..])
    );
    assert_eq!(
        encode_key("up", None, false, false, false, true).as_deref(),
        Some(&b"\x1bOA"[..])
    );
    assert_eq!(
        encode_key("up", None, false, false, false, false).as_deref(),
        Some(&b"\x1b[A"[..])
    );
    assert_eq!(bracket_paste("hi", true), b"\x1b[200~hi\x1b[201~".to_vec());
}

#[test]
fn the_grid_stays_inside_the_protocol_limits() {
    assert_eq!(grid_size(10_000., 10_000., 8., 16.), (500, 200));
    assert_eq!(grid_size(1., 1., 8., 16.), (2, 2));
    assert_eq!(grid_size(80. * 8., 24. * 16., 8., 16.), (80, 24));
}

#[gpui_kit::test]
fn terminal_copy_and_paste_actions_and_shortcuts_work(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::theme::apply_mancer_theme(cx);
        cx.bind_keys(crate::desk::app_key_bindings(cx));
    });

    let holder: Rc<RefCell<Option<Entity<TerminalView>>>> = Rc::new(RefCell::new(None));
    let slot = holder.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let term = cx.new(TerminalView::new);
        *slot.borrow_mut() = Some(term.clone());
        Root::new(term, window, cx)
    });
    cx.simulate_resize(size(px(800.), px(400.)));
    cx.run_until_parked();

    let Some(term) = holder.borrow_mut().take() else {
        panic!("terminal was not initialized");
    };

    let written: Rc<RefCell<Vec<Vec<u8>>>> = Rc::new(RefCell::new(Vec::new()));
    let written_ref = written.clone();
    let _sub = cx.update(|_, cx| {
        cx.subscribe(&term, move |_, event: &TerminalEvent, _| {
            if let TerminalEvent::Write { data } = event {
                written_ref.borrow_mut().push(data.clone());
            }
        })
    });

    cx.update(|window, cx| {
        term.update(cx, |t, cx| {
            t.mark_open("term-1".to_string(), "/tmp".to_string(), cx);
            t.push_bytes(b"echo ok", cx);
            t.selection = Some(0..7);
            t.focus.focus(window, cx);
        });
        window.draw(cx).clear(cx);
    });
    cx.run_until_parked();

    // Copy via action and Ctrl+Insert.
    cx.update(|window, cx| window.dispatch_action(Box::new(Copy), cx));
    cx.run_until_parked();
    assert_eq!(
        cx.update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text())),
        Some("echo ok".to_string())
    );

    cx.update(|_, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string("ls -la".to_string()));
    });
    cx.simulate_keystrokes("shift-insert");
    cx.run_until_parked();
    assert_eq!(written.borrow().as_slice(), [b"ls -la".to_vec()]);

    // Bracketed paste mode wraps pasted payloads.
    cx.update(|window, cx| {
        term.update(cx, |t, cx| {
            t.push_bytes(b"\x1b[?2004h", cx);
            assert!(t.term.mode().contains(TermMode::BRACKETED_PASTE));
        });
        window.dispatch_action(Box::new(Paste), cx);
    });
    cx.run_until_parked();
    assert_eq!(
        written.borrow().last().cloned(),
        Some(b"\x1b[200~ls -la\x1b[201~".to_vec())
    );

    // Ctrl+C still sends SIGINT (0x03), while Ctrl+Shift+C copies selection.
    cx.simulate_keystrokes("ctrl-c");
    cx.run_until_parked();
    assert_eq!(written.borrow().last().cloned(), Some(vec![3]));
}

#[gpui_kit::test]
fn header_label_follows_the_session(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
    });
    let term = cx.new(TerminalView::new);
    term.update(cx, |term, _| {
        assert_eq!(term.chrome_label().as_ref(), "shell");
        assert!(!term.is_live());
    });
    term.update(cx, |term, cx| {
        term.mark_open("s".into(), "/work".into(), cx);
        assert_eq!(term.chrome_label().as_ref(), "/work");
        assert!(term.is_live());
        term.mark_exit(1, cx);
        assert_eq!(term.chrome_label().as_ref(), "exited 1");
        assert!(!term.is_live());
        term.mark_failed("pty failed".into(), cx);
        assert_eq!(term.chrome_label().as_ref(), "pty failed");
    });
}
