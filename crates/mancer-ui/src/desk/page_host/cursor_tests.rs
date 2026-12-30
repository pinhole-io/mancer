use std::ffi::{CStr, CString, c_char, c_void};

unsafe extern "C" {
    fn jsc_context_new() -> *mut c_void;
    fn jsc_context_evaluate(
        context: *mut c_void,
        code: *const c_char,
        length: isize,
    ) -> *mut c_void;
}

/// A small stand-in for the page. `hover` fires one event at an element.
const FAKE_PAGE: &str = r#"
var sent = [];
var listeners = {};
var window = { webkit: { messageHandlers: { mancer_cursor: {
  postMessage: function (name) { sent.push(name); }
} } } };
function addEventListener(kind, fn) { (listeners[kind] = listeners[kind] || []).push(fn); }
function requestAnimationFrame(fn) { fn(); }
var view = { getComputedStyle: function (el) { return { cursor: el.cursor }; } };
function element(tag, cursor, parent, href) {
  var el = {
    tagName: tag, cursor: cursor, nodeType: 1, isConnected: true,
    parentElement: parent || null, ownerDocument: { defaultView: view },
    hasAttribute: function (name) { return name === 'href' && !!href; },
    closest: function () {
      for (var at = this; at; at = at.parentElement) {
        if ((at.tagName === 'A' || at.tagName === 'AREA') && at.hasAttribute('href')) return at;
      }
      return null;
    }
  };
  return el;
}
function fire(kind, el, related) {
  (listeners[kind] || []).forEach(function (fn) { fn({ type: kind, target: el, relatedTarget: related || null }); });
}
"#;

fn run_cursor_script(steps: &str) -> String {
    let script = super::CURSOR_SCRIPT.to_string_lossy();
    let source = CString::new(format!("{FAKE_PAGE}\n{script}\n{steps}\nsent.join(',')"))
        .unwrap_or_else(|err| panic!("{err}"));
    unsafe {
        // SAFETY: the context and value are owned here and released below.
        // `source` is nul-terminated, and -1 reads up to that terminator.
        let context = jsc_context_new();
        let value = jsc_context_evaluate(context, source.as_ptr(), -1);
        let text = super::jsc_value_to_string(value);
        let out = CStr::from_ptr(text).to_string_lossy().into_owned();
        super::g_free(text.cast());
        super::g_object_unref(value);
        super::g_object_unref(context);
        out
    }
}

#[test]
fn cursor_script_shows_the_hand_over_a_link_with_an_auto_cursor() {
    let sent = run_cursor_script(
        "var link = element('A', 'auto', null, true);
         fire('mouseover', element('SPAN', 'auto', link));",
    );
    assert_eq!(sent, "pointer");
}

#[test]
fn cursor_script_keeps_an_explicit_cursor_on_a_link() {
    let sent = run_cursor_script("fire('mouseover', element('A', 'default', null, true));");
    assert_eq!(sent, "default");
}

#[test]
fn cursor_script_resends_the_cursor_when_the_pointer_returns() {
    let sent = run_cursor_script(
        "var button = element('BUTTON', 'pointer');
         fire('mouseover', button);
         fire('mouseout', button);
         fire('mouseover', button);",
    );
    assert_eq!(sent, "pointer,pointer");
}

#[test]
fn cursor_script_uses_the_fallback_after_an_image_cursor() {
    let sent = run_cursor_script("fire('mouseover', element('DIV', 'url(a.png) 2 2, pointer'));");
    assert_eq!(sent, "pointer");
}
