//! Select lists and script dialogs. WebKit asks the host to draw both.

use super::view::cstr_to_string;
use super::*;

const MAX_MENU_ITEMS: u32 = 2_000;
const MAX_LABEL_CHARS: usize = 200;
const MAX_MESSAGE_CHARS: usize = 2_000;
const MAX_PROMPT_CHARS: usize = 2_000;

const DIALOG_ALERT: i32 = 0;
const DIALOG_CONFIRM: i32 = 1;
const DIALOG_PROMPT: i32 = 2;
const DIALOG_BEFORE_UNLOAD: i32 = 3;

#[repr(C)]
struct WebKitRectangle {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

unsafe extern "C" {
    fn g_object_ref(object: *mut c_void) -> *mut c_void;
    fn webkit_option_menu_get_n_items(menu: *mut c_void) -> u32;
    fn webkit_option_menu_get_item(menu: *mut c_void, index: u32) -> *mut c_void;
    fn webkit_option_menu_activate_item(menu: *mut c_void, index: u32);
    fn webkit_option_menu_close(menu: *mut c_void);
    fn webkit_option_menu_item_get_label(item: *mut c_void) -> *const c_char;
    fn webkit_option_menu_item_is_group_label(item: *mut c_void) -> i32;
    fn webkit_option_menu_item_is_group_child(item: *mut c_void) -> i32;
    fn webkit_option_menu_item_is_enabled(item: *mut c_void) -> i32;
    fn webkit_option_menu_item_is_selected(item: *mut c_void) -> i32;
    fn webkit_script_dialog_ref(dialog: *mut c_void) -> *mut c_void;
    fn webkit_script_dialog_unref(dialog: *mut c_void);
    fn webkit_script_dialog_get_dialog_type(dialog: *mut c_void) -> i32;
    fn webkit_script_dialog_get_message(dialog: *mut c_void) -> *const c_char;
    fn webkit_script_dialog_confirm_set_confirmed(dialog: *mut c_void, confirmed: i32);
    fn webkit_script_dialog_prompt_get_default_text(dialog: *mut c_void) -> *const c_char;
    fn webkit_script_dialog_prompt_set_text(dialog: *mut c_void, text: *const c_char);
    fn webkit_script_dialog_close(dialog: *mut c_void);
}

/// One row of a `<select>` list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in super::super) struct MenuItem {
    pub(in super::super) label: String,
    pub(in super::super) enabled: bool,
    pub(in super::super) selected: bool,
    pub(in super::super) group: bool,
    pub(in super::super) nested: bool,
}

/// A `<select>` list and the control it belongs to, in page pixels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in super::super) struct OptionMenu {
    pub(in super::super) items: Vec<MenuItem>,
    pub(in super::super) x: i32,
    pub(in super::super) y: i32,
    pub(in super::super) width: i32,
    pub(in super::super) height: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in super::super) enum DialogKind {
    Alert,
    Confirm,
    Prompt { default_text: String },
    Leave,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in super::super) struct ScriptDialog {
    pub(in super::super) kind: DialogKind,
    pub(in super::super) message: String,
}

/// What the page waits for the user to answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in super::super) enum PagePrompt {
    Menu(OptionMenu),
    Dialog(ScriptDialog),
}

/// The user's answer to a [`PagePrompt`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in super::super) enum PromptAnswer {
    Dismiss,
    Pick(usize),
    Accept,
    Text(String),
}

/// A WebKit object held until the user answers.
enum Held {
    Menu { menu: *mut c_void, count: usize },
    Dialog { dialog: *mut c_void, kind: i32 },
}

#[derive(Default)]
pub(super) struct PromptSlot {
    held: Option<Held>,
    shown: Option<PagePrompt>,
    dirty: bool,
}

impl PromptSlot {
    fn hold(&mut self, held: Held, shown: PagePrompt) {
        self.held = Some(held);
        self.shown = Some(shown);
        self.dirty = true;
    }

    fn take(&mut self) -> Option<Held> {
        let held = self.held.take()?;
        self.shown = None;
        self.dirty = true;
        Some(held)
    }
}

impl Held {
    /// Finish the request and release the WebKit object.
    fn finish(self, host: *mut c_void, answer: PromptAnswer) {
        match self {
            Held::Menu { menu, count } => unsafe {
                // SAFETY: `menu` is the reference taken in `on_option_menu`.
                disconnect(menu, host);
                if let PromptAnswer::Pick(index) = answer
                    && index < count
                {
                    webkit_option_menu_activate_item(menu, index as u32);
                }
                webkit_option_menu_close(menu);
                g_object_unref(menu);
            },
            Held::Dialog { dialog, kind } => unsafe {
                // SAFETY: `dialog` is the reference taken in `on_script_dialog`.
                match (kind, answer) {
                    (DIALOG_CONFIRM | DIALOG_BEFORE_UNLOAD, answer) => {
                        let yes = matches!(answer, PromptAnswer::Accept);
                        webkit_script_dialog_confirm_set_confirmed(dialog, i32::from(yes));
                    }
                    (DIALOG_PROMPT, PromptAnswer::Text(text)) => {
                        let text: String = text
                            .chars()
                            .filter(|ch| *ch != '\0')
                            .take(MAX_PROMPT_CHARS)
                            .collect();
                        if let Ok(text) = CString::new(text) {
                            webkit_script_dialog_prompt_set_text(dialog, text.as_ptr());
                        }
                    }
                    _ => {}
                }
                webkit_script_dialog_close(dialog);
                webkit_script_dialog_unref(dialog);
            },
        }
    }
}

pub(super) fn clip(text: String, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((end, _)) => {
            let mut text = text;
            text.truncate(end);
            text.push('…');
            text
        }
        None => text,
    }
}

/// # Safety
/// `object` is a live GObject.
pub(super) unsafe fn disconnect(object: *mut c_void, data: *mut c_void) {
    unsafe {
        // SAFETY: the caller holds `object`.
        g_signal_handlers_disconnect_matched(
            object,
            G_SIGNAL_MATCH_DATA,
            0,
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            data,
        );
    }
}

impl HostInner {
    pub(super) fn install_prompts(&mut self) {
        let data = self as *const HostInner as *mut c_void;
        unsafe {
            // SAFETY: each handler matches its signal. `data` is this host,
            // and `shutdown` disconnects both before the host is freed.
            g_signal_connect_data(
                self.view,
                c"show-option-menu".as_ptr(),
                Some(std::mem::transmute::<
                    unsafe extern "C" fn(
                        *mut c_void,
                        *mut c_void,
                        *const WebKitRectangle,
                        *mut c_void,
                    ) -> i32,
                    unsafe extern "C" fn(),
                >(on_option_menu)),
                data,
                None,
                0,
            );
            g_signal_connect_data(
                self.view,
                c"script-dialog".as_ptr(),
                Some(std::mem::transmute::<
                    unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> i32,
                    unsafe extern "C" fn(),
                >(on_script_dialog)),
                data,
                None,
                0,
            );
        }
    }

    pub(super) fn answer_prompt(&self, answer: PromptAnswer) {
        let held = self.prompt.borrow_mut().take();
        if let Some(held) = held {
            held.finish(self as *const HostInner as *mut c_void, answer);
        }
    }
}

impl PageHost {
    /// The new prompt state, once after each change. `Some(None)` means it closed.
    pub(in super::super) fn take_prompt_change(&self) -> Option<Option<PagePrompt>> {
        let mut slot = self.inner.prompt.borrow_mut();
        if !std::mem::take(&mut slot.dirty) {
            return None;
        }
        Some(slot.shown.clone())
    }

    pub(in super::super) fn answer_prompt(&self, answer: PromptAnswer) {
        self.pause_pump();
        self.inner.answer_prompt(answer);
        self.inner.wake_signal.wake();
    }
}

unsafe extern "C" fn on_option_menu(
    _view: *mut c_void,
    menu: *mut c_void,
    rect: *const WebKitRectangle,
    data: *mut c_void,
) -> i32 {
    if menu.is_null() || rect.is_null() || data.is_null() {
        return 0;
    }
    // SAFETY: `data` is the host that connected this handler. `rect` is valid
    // for this call.
    let (host, rect) = unsafe { (&*data.cast::<HostInner>(), &*rect) };
    if host.shutting_down.load(Ordering::Acquire) || !host.shown {
        return 0;
    }
    host.answer_prompt(PromptAnswer::Dismiss);
    let items = unsafe {
        // SAFETY: `menu` is the live WebKitOptionMenu for this signal.
        read_items(menu)
    };
    if items.is_empty() {
        return 0;
    }
    unsafe {
        // SAFETY: the reference is released by `Held::finish` or `on_menu_closed`.
        g_object_ref(menu);
        g_signal_connect_data(
            menu,
            c"close".as_ptr(),
            Some(std::mem::transmute::<
                unsafe extern "C" fn(*mut c_void, *mut c_void),
                unsafe extern "C" fn(),
            >(on_menu_closed)),
            data,
            None,
            0,
        );
    }
    host.prompt.borrow_mut().hold(
        Held::Menu {
            menu,
            count: items.len(),
        },
        PagePrompt::Menu(OptionMenu {
            items,
            x: rect.x,
            y: rect.y,
            width: rect.width,
            height: rect.height,
        }),
    );
    host.wake_signal.wake();
    1
}

/// # Safety
/// `menu` is a live WebKitOptionMenu.
unsafe fn read_items(menu: *mut c_void) -> Vec<MenuItem> {
    unsafe {
        // SAFETY: each item belongs to `menu` and is read before returning.
        let count = webkit_option_menu_get_n_items(menu).min(MAX_MENU_ITEMS);
        (0..count)
            .map(|index| {
                let item = webkit_option_menu_get_item(menu, index);
                if item.is_null() {
                    return MenuItem {
                        label: String::new(),
                        enabled: false,
                        selected: false,
                        group: false,
                        nested: false,
                    };
                }
                let group = webkit_option_menu_item_is_group_label(item) != 0;
                MenuItem {
                    label: clip(
                        cstr_to_string(webkit_option_menu_item_get_label(item)),
                        MAX_LABEL_CHARS,
                    ),
                    enabled: !group && webkit_option_menu_item_is_enabled(item) != 0,
                    selected: webkit_option_menu_item_is_selected(item) != 0,
                    group,
                    nested: webkit_option_menu_item_is_group_child(item) != 0,
                }
            })
            .collect()
    }
}

/// WebKit closed the list, for example because the page navigated.
unsafe extern "C" fn on_menu_closed(menu: *mut c_void, data: *mut c_void) {
    if menu.is_null() || data.is_null() {
        return;
    }
    // SAFETY: `data` is the host that connected this handler.
    let host = unsafe { &*data.cast::<HostInner>() };
    let mut slot = host.prompt.borrow_mut();
    if !matches!(slot.held, Some(Held::Menu { menu: held, .. }) if held == menu) {
        return;
    }
    slot.take();
    drop(slot);
    unsafe {
        // SAFETY: releases the reference taken in `on_option_menu`.
        disconnect(menu, data);
        g_object_unref(menu);
    }
    host.wake_signal.wake();
}

unsafe extern "C" fn on_script_dialog(
    _view: *mut c_void,
    dialog: *mut c_void,
    data: *mut c_void,
) -> i32 {
    if dialog.is_null() || data.is_null() {
        return 0;
    }
    // SAFETY: `data` is the host that connected this handler.
    let host = unsafe { &*data.cast::<HostInner>() };
    if host.shutting_down.load(Ordering::Acquire) || !host.shown {
        return 0;
    }
    unsafe {
        // SAFETY: `dialog` is live for this call. The reference taken here is
        // released by `Held::finish`.
        let raw = webkit_script_dialog_get_dialog_type(dialog);
        let kind = match raw {
            DIALOG_ALERT => DialogKind::Alert,
            DIALOG_CONFIRM => DialogKind::Confirm,
            DIALOG_PROMPT => DialogKind::Prompt {
                default_text: cstr_to_string(webkit_script_dialog_prompt_get_default_text(dialog))
                    .chars()
                    .take(MAX_PROMPT_CHARS)
                    .collect(),
            },
            DIALOG_BEFORE_UNLOAD => DialogKind::Leave,
            _ => return 0,
        };
        let message = clip(
            cstr_to_string(webkit_script_dialog_get_message(dialog)),
            MAX_MESSAGE_CHARS,
        );
        host.answer_prompt(PromptAnswer::Dismiss);
        webkit_script_dialog_ref(dialog);
        host.prompt.borrow_mut().hold(
            Held::Dialog { dialog, kind: raw },
            PagePrompt::Dialog(ScriptDialog { kind, message }),
        );
    }
    host.wake_signal.wake();
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_cuts_on_a_character_boundary() {
        assert_eq!(clip("abc".into(), 3), "abc");
        assert_eq!(clip("ééé".into(), 2), "éé…");
        assert_eq!(clip(String::new(), 2), "");
    }

    #[test]
    fn prompt_slot_reports_each_change_once() {
        let mut slot = PromptSlot::default();
        assert!(slot.take().is_none());
        assert!(!slot.dirty);
        slot.hold(
            Held::Menu {
                menu: ptr::null_mut(),
                count: 0,
            },
            PagePrompt::Dialog(ScriptDialog {
                kind: DialogKind::Alert,
                message: "hi".into(),
            }),
        );
        assert!(slot.dirty && slot.shown.is_some());
        slot.dirty = false;
        assert!(slot.take().is_some());
        assert!(slot.dirty && slot.shown.is_none());
    }
}
