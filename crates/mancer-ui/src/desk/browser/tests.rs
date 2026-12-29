use gpui::{Modifiers, MouseButton, ScrollDelta, point, px};

use super::{
    WPE_BUTTON1_MASK, WPE_BUTTON2_MASK, WPE_BUTTON3_MASK, page_key, page_modifiers, page_point,
    page_pointer_modifiers, scroll_deltas_2d,
};

#[test]
fn browser_address_adds_https_and_rejects_other_schemes() {
    assert_eq!(
        super::browser_address("google.com").as_deref(),
        Some("https://google.com")
    );
    assert_eq!(
        super::browser_address("  localhost:3000/path ").as_deref(),
        Some("https://localhost:3000/path")
    );
    assert_eq!(
        super::browser_address("http://127.0.0.1").as_deref(),
        Some("http://127.0.0.1")
    );
    assert!(super::browser_address("file:///etc/passwd").is_none());
    assert!(super::browser_address("javascript:alert(1)").is_none());
    assert!(super::browser_address("").is_none());
}

#[test]
fn page_key_maps_typing_named_keys_and_editing_chords() {
    assert_eq!(page_key("a", Some("a"), false, false), Some(u32::from('a')));
    assert_eq!(page_key("enter", None, false, false), Some(0xff0d));
    assert_eq!(page_key("left", None, false, false), Some(0xff51));
    assert_eq!(page_key("backspace", None, false, false), Some(0xff08));
    assert_eq!(page_key("space", None, false, false), Some(0x0020));
    assert_eq!(page_key("space", None, true, false), Some(0x0020));
    assert_eq!(page_key("left", None, true, false), Some(0xff51));
    assert_eq!(page_key("a", Some("a"), true, false), Some(u32::from('a')));
    assert_eq!(page_key("c", None, true, false), Some(u32::from('c')));
    assert_eq!(page_key("b", Some("b"), true, false), None);
    assert_eq!(page_key("a", Some("a"), false, true), None);
    assert_eq!(page_key("f1", None, false, false), None);
    assert_eq!(page_key("€", Some("€"), false, false), Some(0x20ac));
}

#[test]
fn page_point_is_relative_to_the_page_origin() {
    assert_eq!(
        page_point(point(px(30.), px(50.)), point(px(10.), px(20.))),
        (20, 30)
    );
}

#[test]
fn page_modifiers_use_wpe_bits() {
    let modifiers = Modifiers {
        control: true,
        alt: false,
        shift: true,
        platform: true,
        function: false,
    };
    assert_eq!(page_modifiers(&modifiers), 1 | 2 | 8);
    assert_eq!(
        page_pointer_modifiers(&modifiers, Some(MouseButton::Left)),
        1 | 2 | 8 | WPE_BUTTON1_MASK
    );
    assert_eq!(
        page_pointer_modifiers(&Modifiers::default(), Some(MouseButton::Middle)),
        WPE_BUTTON2_MASK
    );
    assert_eq!(
        page_pointer_modifiers(&Modifiers::default(), Some(MouseButton::Right)),
        WPE_BUTTON3_MASK
    );
}

#[test]
fn scroll_deltas_2d_preserves_fractional_pixels_and_scales_lines() {
    let pixels = ScrollDelta::Pixels(point(px(0.25), px(-1.5)));
    assert_eq!(scroll_deltas_2d(&pixels), (0.25, -1.5));

    let lines = ScrollDelta::Lines(point(0.5, -3.0));
    assert_eq!(scroll_deltas_2d(&lines), (10.0, -60.0));
}

#[test]
fn record_history_deduplicates_updates_titles_and_caps_size() {
    let mut history = Vec::new();
    assert!(!super::record_history(
        &mut history,
        "javascript:alert(1)",
        "Bad",
        true
    ));
    assert!(!super::record_history(
        &mut history,
        "https://example.com",
        "Example",
        false
    ));
    assert!(super::record_history(
        &mut history,
        "https://example.com",
        "",
        true
    ));
    assert_eq!(history.len(), 1);
    assert!(super::record_history(
        &mut history,
        "https://example.com",
        "Example Domain",
        false
    ));
    assert_eq!(history[0].title, "Example Domain");
    assert!(super::record_history(
        &mut history,
        "https://youtube.com",
        "YouTube",
        true
    ));
    assert!(super::record_history(
        &mut history,
        "https://example.com",
        "Example Domain",
        true
    ));
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].url, "https://example.com");
    assert_eq!(history[1].url, "https://youtube.com");

    for i in 0..60 {
        let url = format!("https://site-{i}.example.com");
        assert!(super::record_history(&mut history, &url, "Site", true));
    }
    assert_eq!(history.len(), super::MAX_HISTORY);
}
