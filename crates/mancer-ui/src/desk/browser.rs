//! Center Browser tab. The page is a Wayland subsurface of the desk window.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::{
    App, AppContext as _, Bounds, Context, CursorStyle, DispatchEventResult, Entity, EventEmitter,
    FocusHandle, Focusable, InteractiveElement as _, IntoElement, KeyDownEvent, KeyUpEvent,
    Keystroke, Modifiers, MouseButton, ParentElement, Pixels, PlatformInput, Point, Render,
    ScrollDelta, SharedString, Styled, Subscription, Window, WindowComposition,
    WindowCompositionSurface, canvas, div, point, px,
};
use gpui_kit::component::dock::{BasePanel, Panel, PanelControl, PanelEvent};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex};
use raw_window_handle::{HasDisplayHandle as _, RawDisplayHandle, RawWindowHandle};

use super::Desk;
use super::page_host::{PageCursor, PageHost};
use crate::control::button;
use crate::session::safe_browser_url;

/// A typed host becomes `https://`. A scheme that is already present must be http or https.
fn browser_address(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if looks_like_scheme(trimmed) {
        safe_browser_url(trimmed)
    } else {
        safe_browser_url(&format!("https://{trimmed}"))
    }
}

/// `http://...` and `file://...` are schemes. `localhost:3000` is a host and a port.
fn looks_like_scheme(value: &str) -> bool {
    let Some((scheme, rest)) = value.split_once(':') else {
        return false;
    };
    if scheme.is_empty() || !scheme.chars().all(|ch| ch.is_ascii_alphabetic()) {
        return false;
    }
    rest.starts_with("//") || !rest.starts_with(|ch: char| ch.is_ascii_digit())
}

struct PageSlot {
    host: Option<PageHost>,
    pending_url: Option<String>,
    failed: bool,
    origin: Point<Pixels>,
}

pub(super) struct BrowserPanel {
    focus_handle: FocusHandle,
    page_focus: FocusHandle,
    address: Entity<InputState>,
    surface: Option<WindowCompositionSurface>,
    composition_error: Option<String>,
    rejected: Option<String>,
    notice: Rc<RefCell<Option<String>>>,
    slot: Rc<RefCell<PageSlot>>,
    panel: Rc<RefCell<Option<Entity<Self>>>>,
    armed: Rc<Cell<bool>>,
    blur_page: Rc<Cell<bool>>,
    _subscription: Subscription,
}

impl BrowserPanel {
    pub(super) const NAME: &'static str = "mancer-browser";

    pub(super) fn new(_desk: Entity<Desk>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let address = cx.new(|cx| InputState::new(window, cx).placeholder("example.com"));
        let subscription =
            cx.subscribe_in(&address, window, |panel, address, event, window, cx| {
                if let InputEvent::PressEnter {
                    secondary: false,
                    shift: false,
                } = event
                {
                    let text = address.read(cx).value().to_string();
                    panel.submit(&text, window, cx);
                }
            });
        Self {
            focus_handle: cx.focus_handle(),
            page_focus: cx.focus_handle(),
            address,
            surface: None,
            composition_error: None,
            rejected: None,
            notice: Rc::new(RefCell::new(None)),
            slot: Rc::new(RefCell::new(PageSlot {
                host: None,
                pending_url: None,
                failed: false,
                origin: point(px(0.), px(0.)),
            })),
            panel: Rc::new(RefCell::new(None)),
            armed: Rc::new(Cell::new(false)),
            blur_page: Rc::new(Cell::new(false)),
            _subscription: subscription,
        }
    }

    fn submit(&mut self, raw: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(url) = browser_address(raw) else {
            self.rejected = Some("Enter an http or https address.".into());
            cx.notify();
            return;
        };
        self.rejected = None;
        let shown = url.clone();
        self.address
            .update(cx, |state, cx| state.set_value(shown, window, cx));
        {
            let mut page = self.slot.borrow_mut();
            page.failed = false;
            if let Some(host) = page.host.as_ref() {
                host.load(&url);
                page.pending_url = None;
            } else {
                page.pending_url = Some(url);
            }
        }
        if let Ok(mut notice) = self.notice.try_borrow_mut() {
            *notice = None;
        }
        cx.notify();
    }

    fn go_back(&mut self, cx: &mut Context<Self>) {
        if let Some(host) = self.slot.borrow().host.as_ref() {
            host.go_back();
        }
        cx.notify();
    }

    fn go_forward(&mut self, cx: &mut Context<Self>) {
        if let Some(host) = self.slot.borrow().host.as_ref() {
            host.go_forward();
        }
        cx.notify();
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        if let Some(host) = self.slot.borrow().host.as_ref() {
            host.reload();
        }
        cx.notify();
    }

    fn forward_key(&self, keystroke: &Keystroke, pressed: bool) {
        let Some(key) = page_key(
            &keystroke.key,
            keystroke.key_char.as_deref(),
            keystroke.modifiers.control,
            keystroke.modifiers.platform,
        ) else {
            return;
        };
        if let Some(host) = self.slot.borrow().host.as_ref() {
            host.key(key, pressed, page_modifiers(&keystroke.modifiers));
        }
    }

    fn ensure_surface(&mut self, window: &mut Window) {
        if self.surface.is_some() || self.composition_error.is_some() {
            return;
        }
        let composition = match window.enable_window_composition() {
            Ok(composition) => composition,
            Err(_) => {
                self.composition_error = Some("The window cannot host a page.".into());
                return;
            }
        };
        self.attach_surface(&composition);
    }

    fn attach_surface(&mut self, composition: &WindowComposition<'_>) {
        let surface = match composition.create_native_surface() {
            Ok(surface) => surface,
            Err(_) => {
                self.composition_error = Some("The window cannot host a page.".into());
                return;
            }
        };
        let slot = self.slot.clone();
        let blur_page = self.blur_page.clone();
        if composition
            .on_input(surface.id(), move |input| {
                dispatch_page_input(&slot, &blur_page, input)
            })
            .is_err()
        {
            self.composition_error = Some("The window cannot host a page.".into());
            let _ = composition.remove_surface(surface.id());
            return;
        }
        self.surface = Some(surface);
    }

    fn detach(&mut self, window: &mut Window) {
        self.armed.set(false);
        self.slot.borrow_mut().host = None;
        let Some(surface) = self.surface.take() else {
            return;
        };
        if let Ok(composition) = window.enable_window_composition() {
            let _ = composition.remove_surface(surface.id());
        }
    }
}

impl Focusable for BrowserPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EventEmitter<PanelEvent> for BrowserPanel {}

impl BasePanel for BrowserPanel {
    fn panel_name(&self) -> &'static str {
        Self::NAME
    }

    fn closable(&self, _: &App) -> bool {
        true
    }

    fn zoomable(&self, _: &App) -> bool {
        false
    }

    fn on_removed(&mut self, window: &mut Window, _: &mut Context<Self>) {
        self.detach(window);
    }

    fn set_active(&mut self, active: bool, window: &mut Window, _: &mut Context<Self>) {
        // A frame that does not redraw the tab is not a tab switch. Idle frames
        // used to unmap the page, so moving the pointer flashed it.
        self.set_page_shown(active, window);
    }
}

impl Panel for BrowserPanel {
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some("Browser".into())
    }

    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        "Browser"
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }

    fn zoom_control(&self, _: &App) -> Option<PanelControl> {
        None
    }
}

impl Render for BrowserPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.blur_page.take() {
            self.page_focus.focus(window, cx);
        }
        self.ensure_surface(window);
        if let Ok(mut panel) = self.panel.try_borrow_mut() {
            *panel = Some(cx.entity());
        }
        let message = self
            .rejected
            .clone()
            .or_else(|| self.composition_error.clone())
            .or_else(|| self.notice.borrow().clone());
        let page = self.surface.clone().map(|surface| {
            let slot = self.slot.clone();
            let notice = self.notice.clone();
            let armed = self.armed.clone();
            let panel = self.panel.clone();
            let slot_paint = self.slot.clone();
            let surface_for_canvas = surface;
            canvas(
                move |bounds, window, _cx| {
                    place_page(
                        &slot,
                        &notice,
                        &armed,
                        &panel,
                        window,
                        &surface_for_canvas,
                        bounds,
                    );
                },
                move |bounds, _, window, _cx| {
                    // The native page blocks the desk hit test, so a cursor on
                    // the page element is never selected. Set it for the window
                    // while the pointer is inside the page.
                    if !bounds.contains(&window.mouse_position()) {
                        return;
                    }
                    let cursor = slot_paint
                        .borrow()
                        .host
                        .as_ref()
                        .map(PageHost::cursor)
                        .unwrap_or(PageCursor::Arrow);
                    window.set_window_cursor_style(desk_cursor(cursor));
                },
            )
            .size_full()
        });

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(cx.theme().background)
            .child(
                h_flex()
                    .w_full()
                    .gap_1()
                    .p_1()
                    .items_center()
                    .child(
                        button("browser-back")
                            .label("Back")
                            .xsmall()
                            .on_click(cx.listener(|this, _, _, cx| this.go_back(cx))),
                    )
                    .child(
                        button("browser-forward")
                            .label("Forward")
                            .xsmall()
                            .on_click(cx.listener(|this, _, _, cx| this.go_forward(cx))),
                    )
                    .child(
                        button("browser-reload")
                            .label("Reload")
                            .xsmall()
                            .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                    )
                    .child(
                        crate::clipboard::primary_input(
                            self.address.clone(),
                            Input::new(&self.address).small().w_full(),
                        )
                        .flex_1()
                        .min_w(px(0.)),
                    ),
            )
            .children(message.map(|text| {
                div()
                    .px_2()
                    .pb_1()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(text)
            }))
            .child(
                div()
                    .id("browser-page")
                    .flex_1()
                    .min_h(px(0.))
                    .track_focus(&self.page_focus)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            this.page_focus.focus(window, cx);
                        }),
                    )
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, _| {
                        this.forward_key(&event.keystroke, true);
                    }))
                    .on_key_up(cx.listener(|this, event: &KeyUpEvent, _, _| {
                        this.forward_key(&event.keystroke, false);
                    }))
                    .children(page),
            )
    }
}

fn place_page(
    slot: &Rc<RefCell<PageSlot>>,
    notice: &Rc<RefCell<Option<String>>>,
    armed: &Rc<Cell<bool>>,
    panel: &Rc<RefCell<Option<Entity<BrowserPanel>>>>,
    window: &mut Window,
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
    let mut page = match slot.try_borrow_mut() {
        Ok(page) => page,
        Err(_) => return,
    };
    page.origin = bounds.origin;
    if page.host.is_none() && !page.failed {
        if let Some(url) = page.pending_url.clone()
            && logical.0 > 0
            && logical.1 > 0
        {
            match open_host(window, surface, logical, device, scale, &url) {
                Ok(host) => {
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
    if show && !armed.get() {
        armed.set(true);
        arm_page(
            window,
            armed.clone(),
            surface.clone(),
            slot.clone(),
            panel.clone(),
        );
    }
}

fn open_host(
    window: &Window,
    surface: &WindowCompositionSurface,
    logical: (u32, u32),
    device: (i32, i32),
    scale: f32,
    url: &str,
) -> Result<PageHost, String> {
    let display =
        wayland_display(window).ok_or_else(|| "The window cannot host a page.".to_string())?;
    let wl_surface =
        wayland_surface(surface).ok_or_else(|| "The window cannot host a page.".to_string())?;
    PageHost::open(display, wl_surface, logical, device, scale, url)
}

fn wayland_display(window: &Window) -> Option<*mut std::ffi::c_void> {
    let handle = window.display_handle().ok()?;
    match handle.as_raw() {
        RawDisplayHandle::Wayland(wayland) => Some(wayland.display.as_ptr()),
        _ => None,
    }
}

fn wayland_surface(surface: &WindowCompositionSurface) -> Option<*mut std::ffi::c_void> {
    let platform = surface.platform_surface().ok()?;
    let boxed = platform.platform_handle().ok()?;
    let handle = boxed.downcast::<RawWindowHandle>().ok()?;
    match *handle {
        RawWindowHandle::Wayland(wayland) => Some(wayland.surface.as_ptr()),
        _ => None,
    }
}

/// Pump WebKit while the Browser tab is the selected tab.
///
/// An idle frame does not draw the canvas. That is not a tab change.
fn arm_page(
    window: &Window,
    armed: Rc<Cell<bool>>,
    surface: WindowCompositionSurface,
    slot: Rc<RefCell<PageSlot>>,
    panel: Rc<RefCell<Option<Entity<BrowserPanel>>>>,
) {
    let armed_next = armed.clone();
    let surface_next = surface.clone();
    let slot_next = slot.clone();
    let panel_next = panel.clone();
    window.on_next_frame(move |window, cx| {
        if !armed_next.get() {
            return;
        }
        let cursor_changed = if let Ok(page) = slot_next.try_borrow() {
            if let Some(host) = page.host.as_ref() {
                host.pump();
                host.cursor_changed()
            } else {
                false
            }
        } else {
            false
        };
        if cursor_changed {
            let entity = panel_next.borrow().clone();
            if let Some(entity) = entity {
                entity.update(cx, |_, cx| cx.notify());
            }
        }
        if armed_next.get() {
            arm_page(window, armed_next, surface_next, slot_next, panel_next);
        }
    });
}

impl BrowserPanel {
    fn set_page_shown(&mut self, shown: bool, window: &mut Window) {
        if !shown {
            self.armed.set(false);
        }
        if let Ok(mut page) = self.slot.try_borrow_mut()
            && let Some(host) = page.host.as_mut()
        {
            host.set_shown(shown);
        }
        let Some(surface) = self.surface.clone() else {
            return;
        };
        if let Ok(platform) = surface.platform_surface() {
            let _ = platform.set_visible(shown);
        }
        if shown && !self.armed.get() && self.slot.borrow().host.is_some() {
            self.armed.set(true);
            arm_page(
                window,
                self.armed.clone(),
                surface,
                self.slot.clone(),
                self.panel.clone(),
            );
        }
    }
}

fn dispatch_page_input(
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
            host.pointer(true, x, y, 0, false, page_modifiers(&event.modifiers));
        }
        PlatformInput::MouseExited(_) => {
            // A point outside the page clears the hover state.
            host.pointer(true, -1, -1, 0, false, 0);
            host.clear_cursor();
        }
        PlatformInput::MouseDown(event) => {
            let Some(button) = button_code(&event.button) else {
                return forward;
            };
            blur_page.set(true);
            let (x, y) = page_point(event.position, page.origin);
            let mods = page_modifiers(&event.modifiers);
            host.pointer(true, x, y, 0, false, mods);
            host.pointer(false, x, y, button, true, mods);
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
            let (dx, dy) = scroll_axes(&event.delta);
            let mods = page_modifiers(&event.modifiers);
            host.scroll(x, y, 1, dx, mods);
            host.scroll(x, y, 0, dy, mods);
        }
        // This gpui-fast build delivers pointer events here. Keys go to the
        // focused element, so the address field keeps them while it is focused.
        _ => {}
    }
    forward
}

fn button_code(button: &MouseButton) -> Option<u32> {
    match button {
        MouseButton::Left => Some(1),
        MouseButton::Middle => Some(2),
        MouseButton::Right => Some(3),
        MouseButton::Navigate(_) => None,
    }
}

fn scroll_axes(delta: &ScrollDelta) -> (i32, i32) {
    match delta {
        ScrollDelta::Pixels(point) => (
            f32::from(point.x).round() as i32,
            f32::from(point.y).round() as i32,
        ),
        ScrollDelta::Lines(point) => (
            (point.x * 16.0).round() as i32,
            (point.y * 16.0).round() as i32,
        ),
    }
}

/// Map a GPUI key to a WPE keysym. Control and super chords stay with the desk.
fn page_key(key: &str, key_char: Option<&str>, control: bool, platform: bool) -> Option<u32> {
    if !control
        && !platform
        && let Some(text) = key_char
        && let Some(ch) = text.chars().next()
        && text.chars().nth(1).is_none()
        && !ch.is_control()
    {
        return Some(u32::from(ch));
    }
    Some(match key {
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

fn desk_cursor(cursor: PageCursor) -> CursorStyle {
    match cursor {
        PageCursor::Arrow => CursorStyle::Arrow,
        PageCursor::Hand => CursorStyle::PointingHand,
        PageCursor::Text => CursorStyle::IBeam,
        PageCursor::Crosshair => CursorStyle::Crosshair,
        PageCursor::OpenHand => CursorStyle::OpenHand,
        PageCursor::ClosedHand => CursorStyle::ClosedHand,
        PageCursor::ResizeColumn => CursorStyle::ResizeColumn,
        PageCursor::ResizeRow => CursorStyle::ResizeRow,
        PageCursor::ResizeLeftRight => CursorStyle::ResizeLeftRight,
        PageCursor::ResizeUpDown => CursorStyle::ResizeUpDown,
        PageCursor::ResizeUpLeftDownRight => CursorStyle::ResizeUpLeftDownRight,
        PageCursor::ResizeUpRightDownLeft => CursorStyle::ResizeUpRightDownLeft,
        PageCursor::NotAllowed => CursorStyle::OperationNotAllowed,
        PageCursor::Alias => CursorStyle::DragLink,
        PageCursor::Copy => CursorStyle::DragCopy,
        PageCursor::Menu => CursorStyle::ContextualMenu,
        PageCursor::VerticalText => CursorStyle::IBeamCursorForVerticalLayout,
    }
}

fn page_point(position: Point<Pixels>, origin: Point<Pixels>) -> (i32, i32) {
    let x = f32::from(position.x - origin.x).round();
    let y = f32::from(position.y - origin.y).round();
    (x as i32, y as i32)
}

fn page_modifiers(modifiers: &Modifiers) -> u32 {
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

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, point, px};

    use super::{page_key, page_modifiers, page_point};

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
    fn page_key_maps_typing_and_named_keys() {
        assert_eq!(page_key("a", Some("a"), false, false), Some(u32::from('a')));
        assert_eq!(page_key("enter", None, false, false), Some(0xff0d));
        assert_eq!(page_key("left", None, false, false), Some(0xff51));
        assert_eq!(page_key("backspace", None, false, false), Some(0xff08));
        assert_eq!(page_key("a", Some("a"), true, false), None);
        assert_eq!(page_key("f1", None, false, false), None);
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
    }
}
