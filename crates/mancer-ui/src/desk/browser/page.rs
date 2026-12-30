use super::mask::{
    SurfaceSize, WPE_BUTTON1_MASK, WPE_BUTTON2_MASK, WPE_BUTTON3_MASK, button_code, desk_cursor,
    open_host, scroll_deltas_2d,
};
use super::*;

pub(super) fn page_canvas(
    handles: &PageHandles,
    kind: PageKind,
    surface: WindowCompositionSurface,
) -> impl IntoElement {
    let handles = handles.clone();
    let slot_paint = handles.slot_for(kind).clone();
    canvas(
        move |bounds, window, cx| {
            place_page(&handles, kind, window, cx, &surface, bounds);
        },
        move |bounds, _, window, _cx| {
            // The native page blocks the desk hit test, so a cursor on
            // the page element is never selected. Set it for the window
            // while the pointer is inside the page.
            if !bounds.contains(&window.mouse_position()) {
                return;
            }
            let cursor = slot_paint
                .try_borrow()
                .ok()
                .and_then(|page| page.host.as_ref().map(PageHost::cursor))
                .unwrap_or(PageCursor::Arrow);
            window.set_window_cursor_style(desk_cursor(cursor));
        },
    )
    .size_full()
}

pub(super) fn place_page(
    handles: &PageHandles,
    kind: PageKind,
    window: &mut Window,
    cx: &App,
    surface: &WindowCompositionSurface,
    bounds: Bounds<Pixels>,
) {
    let scale = window.scale_factor();
    let logical = (
        f32::from(bounds.size.width).round().max(0.0) as u32,
        f32::from(bounds.size.height).round().max(0.0) as u32,
    );
    // The page bitmap is `logical * scale` pixels. The window must be that
    // same size, or the compositor scales it and the text goes soft.
    let mut device_bounds = bounds.to_device_pixels(scale);
    if logical.0 > 0 && logical.1 > 0 {
        device_bounds.size.width =
            gpui::DevicePixels((logical.0 as f32 * scale).round().max(1.0) as i32);
        device_bounds.size.height =
            gpui::DevicePixels((logical.1 as f32 * scale).round().max(1.0) as i32);
    }
    let device = (device_bounds.size.width.0, device_bounds.size.height.0);
    let slot = handles.slot_for(kind);
    let is_devtools = kind == PageKind::Devtools;
    let notice = if is_devtools {
        &handles.devtools_notice
    } else {
        &handles.notice
    };
    let mut page = match slot.try_borrow_mut() {
        Ok(page) => page,
        Err(_) => return,
    };
    page.origin = bounds.origin;
    if page.host.is_none()
        && !page.failed
        && let Some(url) = page.pending_url.clone()
        && logical.0 > 0
        && logical.1 > 0
    {
        let size = SurfaceSize {
            logical,
            device,
            scale,
        };
        match open_host(window, cx, surface, size, is_devtools, &url) {
            Ok(host) => {
                if kind == PageKind::Main
                    && let Some(target) = handles.popup_target.get()
                {
                    host.set_popup_surface(target);
                }
                page.pending_url = None;
                page.host = Some(host);
                if let Ok(mut note) = notice.try_borrow_mut() {
                    *note = None;
                }
            }
            Err(err) => {
                page.failed = true;
                if let Ok(mut note) = notice.try_borrow_mut() {
                    *note = Some(err);
                }
            }
        }
    }
    let show = page.host.is_some();
    if let Some(host) = page.host.as_mut() {
        host.resize(logical, device, scale);
        host.set_shown(true);
    }
    drop(page);
    if let Ok(platform) = surface.platform_surface() {
        if show && platform.bounds() != device_bounds {
            let _ = platform.set_bounds(device_bounds);
        }
        let _ = platform.set_visible(show);
    }
    if show && !handles.armed.get() {
        handles.armed.set(true);
        start_page_driver(handles.clone(), window, cx);
    }
}

/// Drive WebKit on demand from GLib fd readiness while the Browser tab is active.
pub(super) fn start_page_driver(handles: PageHandles, window: &Window, cx: &App) {
    let driver = handles.driver.clone();
    let background = cx.background_executor().clone();
    let task = window.spawn(cx, async move |async_cx| {
        enum Step {
            Wait(WakeSignal),
            Yield,
            Stop,
        }
        loop {
            if !handles.armed.get() {
                break;
            }
            let mut turn = Turn::default();
            for (kind, flag) in [
                (PageKind::Main, &handles.blur_page),
                (PageKind::Devtools, &handles.blur_devtools),
                (PageKind::Popup, &handles.blur_popup),
            ] {
                if flag.take() {
                    turn.focus = Some(kind);
                }
            }
            let step = match (
                handles.slot.try_borrow(),
                handles.devtools_slot.try_borrow(),
                handles.popup_slot.try_borrow(),
            ) {
                (Ok(page), Ok(devtools), Ok(popup)) => {
                    let shown: Vec<(PageKind, &PageHost)> = [
                        (PageKind::Main, &page),
                        (PageKind::Devtools, &devtools),
                        (PageKind::Popup, &popup),
                    ]
                    .into_iter()
                    .filter_map(|(kind, slot)| slot.host.as_ref().map(|host| (kind, host)))
                    .collect();
                    if let Some((_, first)) = shown.first().copied() {
                        let hosts: Vec<&PageHost> = shown.iter().map(|(_, host)| *host).collect();
                        let poll_arm = PageHost::pump_hosts(&hosts);
                        for (kind, host) in shown {
                            turn.cursor_changed |= host.cursor_changed();
                            if let Some(change) = host.take_prompt_change() {
                                turn.prompts.push((kind, change));
                            }
                            match kind {
                                PageKind::Main => {
                                    turn.nav = host.take_nav_snapshot();
                                    turn.popup = host.take_popup();
                                }
                                PageKind::Popup => {
                                    turn.popup_nav = host.take_nav_snapshot();
                                    turn.popup_closed = host.take_close_request();
                                }
                                PageKind::Devtools => {}
                            }
                        }
                        match poll_arm {
                            PollArm::Wait => Step::Wait(first.wake_signal()),
                            PollArm::Yield => Step::Yield,
                        }
                    } else {
                        Step::Stop
                    }
                }
                _ => Step::Yield,
            };
            if !turn.is_empty() {
                let entity = handles.panel.borrow().clone();
                if let Some(entity) = entity {
                    let _ = async_cx.update(|window, cx| {
                        entity.update(cx, |this, cx| this.apply_turn(turn, window, cx));
                    });
                }
            }
            match step {
                Step::Stop => break,
                // Yield through the background timer so calloop dispatches Wayland
                // frames and input before the next WebKit pump runs.
                Step::Yield => background.timer(Duration::from_millis(1)).await,
                Step::Wait(signal) => signal.wait().await,
            }
        }
        handles.armed.set(false);
    });
    if let Ok(mut slot) = driver.try_borrow_mut() {
        *slot = Some(task);
    }
}

/// What one pump turn changed for the panel.
#[derive(Default)]
pub(super) struct Turn {
    pub(super) focus: Option<PageKind>,
    pub(super) cursor_changed: bool,
    pub(super) nav: Option<NavSnapshot>,
    pub(super) popup: Option<PageHost>,
    pub(super) popup_nav: Option<NavSnapshot>,
    pub(super) popup_closed: bool,
    pub(super) prompts: Vec<(PageKind, Option<PagePrompt>)>,
}

impl Turn {
    fn is_empty(&self) -> bool {
        self.focus.is_none()
            && !self.cursor_changed
            && self.nav.is_none()
            && self.popup.is_none()
            && self.popup_nav.is_none()
            && !self.popup_closed
            && self.prompts.is_empty()
    }
}

pub(super) fn dispatch_page_input(
    slot: &Rc<RefCell<PageSlot>>,
    blur_page: &Rc<Cell<bool>>,
    input: &PlatformInput,
) -> DispatchEventResult {
    let forward = DispatchEventResult {
        propagate: true,
        default_prevented: false,
    };
    let Ok(page) = slot.try_borrow() else {
        return forward;
    };
    let Some(host) = page.host.as_ref() else {
        return forward;
    };
    match input {
        PlatformInput::MouseMove(event) => {
            let (x, y) = page_point(event.position, page.origin);
            let button = event
                .pressed_button
                .as_ref()
                .and_then(button_code)
                .unwrap_or(0);
            let mods = page_pointer_modifiers(&event.modifiers, event.pressed_button);
            host.pointer(true, x, y, button, false, mods);
        }
        PlatformInput::MouseExited(_) => {
            // A point outside the page clears the hover state.
            host.pointer(true, -1, -1, 0, false, 0);
            host.clear_cursor();
        }
        PlatformInput::MouseDown(event) => {
            match event.button {
                MouseButton::Navigate(NavigationDirection::Back) => {
                    host.go_back();
                    return forward;
                }
                MouseButton::Navigate(NavigationDirection::Forward) => {
                    host.go_forward();
                    return forward;
                }
                _ => {}
            }
            let Some(button) = button_code(&event.button) else {
                return forward;
            };
            if !blur_page.replace(true) {
                host.wake_signal().wake();
            }
            let (x, y) = page_point(event.position, page.origin);
            let move_mods = page_modifiers(&event.modifiers);
            let press_mods = page_pointer_modifiers(&event.modifiers, Some(event.button));
            host.pointer(true, x, y, 0, false, move_mods);
            host.pointer(false, x, y, button, true, press_mods);
        }
        PlatformInput::MouseUp(event) => {
            let Some(button) = button_code(&event.button) else {
                return forward;
            };
            let (x, y) = page_point(event.position, page.origin);
            host.pointer(false, x, y, button, false, page_modifiers(&event.modifiers));
        }
        PlatformInput::Scroll(event) => {
            let (x, y) = page_point(event.position, page.origin);
            let (dx, dy) = scroll_deltas_2d(&event.delta);
            let mods = page_modifiers(&event.modifiers);
            host.scroll_2d(x, y, dx, dy, mods);
        }
        // This gpui-fast build delivers pointer events here. Keys go to the
        // focused element, so the address field keeps them while it is focused.
        _ => {}
    }
    forward
}

/// Map a GPUI key to a WPE keysym. Super chords and non-editing control chords
/// stay with the desk.
pub(super) fn page_key(
    key: &str,
    key_char: Option<&str>,
    control: bool,
    platform: bool,
) -> Option<u32> {
    if platform {
        return None;
    }
    if !control
        && let Some(text) = key_char
        && let Some(ch) = text.chars().next()
        && text.chars().nth(1).is_none()
        && !ch.is_control()
    {
        let code = u32::from(ch);
        return Some(if code <= 0xff {
            code
        } else {
            unicode_to_keysym(code)
        });
    }
    if control && matches!(key, "a" | "c" | "v" | "x" | "z" | "y") {
        return key.chars().next().map(u32::from);
    }
    Some(match key {
        "space" => 0x0020,
        "backspace" => 0xff08,
        "tab" => 0xff09,
        "enter" => 0xff0d,
        "escape" => 0xff1b,
        "delete" => 0xffff,
        "home" => 0xff50,
        "left" => 0xff51,
        "up" => 0xff52,
        "right" => 0xff53,
        "down" => 0xff54,
        "pageup" => 0xff55,
        "pagedown" => 0xff56,
        "end" => 0xff57,
        _ => return None,
    })
}

pub(super) fn page_pointer_modifiers(
    modifiers: &Modifiers,
    pressed_button: Option<MouseButton>,
) -> u32 {
    let mut bits = page_modifiers(modifiers);
    match pressed_button {
        Some(MouseButton::Left) => bits |= WPE_BUTTON1_MASK,
        Some(MouseButton::Middle) => bits |= WPE_BUTTON2_MASK,
        Some(MouseButton::Right) => bits |= WPE_BUTTON3_MASK,
        _ => {}
    }
    bits
}

pub(super) fn page_point(position: Point<Pixels>, origin: Point<Pixels>) -> (i32, i32) {
    let x = f32::from(position.x - origin.x).round();
    let y = f32::from(position.y - origin.y).round();
    (x as i32, y as i32)
}

pub(super) fn page_modifiers(modifiers: &Modifiers) -> u32 {
    let mut bits = 0;
    if modifiers.control {
        bits |= 1;
    }
    if modifiers.shift {
        bits |= 1 << 1;
    }
    if modifiers.alt {
        bits |= 1 << 2;
    }
    if modifiers.platform {
        bits |= 1 << 3;
    }
    bits
}
