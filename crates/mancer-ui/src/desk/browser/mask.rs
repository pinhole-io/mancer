use super::devtool_surface::wayland_surface;
use super::history::load_history;
use super::*;

impl BrowserPanel {
    pub(in super::super) const NAME: &'static str = "mancer-browser";

    pub(in super::super) fn new(
        _desk: Entity<Desk>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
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
        let slot = Rc::new(RefCell::new(PageSlot::new()));
        let devtools_slot = Rc::new(RefCell::new(PageSlot::new()));
        let slot_display = slot.clone();
        let devtools_display = devtools_slot.clone();
        let popup_slot = Rc::new(RefCell::new(PageSlot::new()));
        let popup_display = popup_slot.clone();
        let display_subscription = window.observe_window_display(move |window, cx| {
            let rate = refresh_rate_mhz(window.refresh_interval(cx));
            if let Ok(mut page) = slot_display.try_borrow_mut()
                && let Some(host) = page.host.as_mut()
            {
                host.set_target_refresh_rate(rate);
            }
            if let Ok(mut page) = devtools_display.try_borrow_mut()
                && let Some(host) = page.host.as_mut()
            {
                host.set_target_refresh_rate(rate);
            }
            if let Ok(mut page) = popup_display.try_borrow_mut()
                && let Some(host) = page.host.as_mut()
            {
                host.set_target_refresh_rate(rate);
            }
        });
        let history = history_file_path()
            .map(|path| load_history(&path))
            .unwrap_or_default();
        Self {
            focus_handle: cx.focus_handle(),
            page_focus: cx.focus_handle(),
            devtools_focus: cx.focus_handle(),
            address,
            surface: None,
            devtools_surface: None,
            composition_error: None,
            rejected: None,
            can_go_back: false,
            can_go_forward: false,
            current_url: String::new(),
            history_open: false,
            history,
            devtools_open: false,
            devtools_task: None,
            popup_surface: None,
            popup_focus: cx.focus_handle(),
            popup_title: String::new(),
            prompt: None,
            prompt_focus: cx.focus_handle(),
            handles: PageHandles {
                popup_slot,
                blur_popup: Rc::new(Cell::new(false)),
                popup_target: Rc::new(Cell::new(None)),
                slot,
                notice: Rc::new(RefCell::new(None)),
                devtools_slot,
                devtools_notice: Rc::new(RefCell::new(None)),
                armed: Rc::new(Cell::new(false)),
                driver: Rc::new(RefCell::new(None)),
                panel: Rc::new(RefCell::new(None)),
                blur_page: Rc::new(Cell::new(false)),
                blur_devtools: Rc::new(Cell::new(false)),
            },
            _subscription: subscription,
            _display_subscription: display_subscription,
        }
    }

    pub(super) fn submit(&mut self, raw: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(url) = browser_address(raw) else {
            self.rejected = Some("Enter an http or https address.".into());
            cx.notify();
            return;
        };
        self.open_url(&url, window, cx);
    }

    /// Load `url` in this tab. Ignore a value that is not a clean http or https URL.
    pub(in super::super) fn navigate(
        &mut self,
        url: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(clean) = safe_browser_url(url) else {
            return;
        };
        self.open_url(&clean, window, cx);
    }

    #[cfg(test)]
    pub(in super::super) fn current_url(&self) -> &str {
        &self.current_url
    }

    pub(super) fn open_url(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.rejected = None;
        self.history_open = false;
        self.close_popup(window, cx);
        self.current_url = url.to_string();
        let shown = url.to_string();
        self.address
            .update(cx, |state, cx| state.set_value(shown, window, cx));
        {
            let mut page = self.handles.slot.borrow_mut();
            page.failed = false;
            if let Some(host) = page.host.as_ref() {
                host.load(url);
                page.pending_url = None;
            } else {
                page.pending_url = Some(url.to_string());
            }
        }
        if let Ok(mut notice) = self.handles.notice.try_borrow_mut() {
            *notice = None;
        }
        self.page_focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn go_back(&mut self, cx: &mut Context<Self>) {
        if let Some(host) = self.handles.slot.borrow().host.as_ref() {
            host.go_back();
        }
        cx.notify();
    }

    pub(super) fn go_forward(&mut self, cx: &mut Context<Self>) {
        if let Some(host) = self.handles.slot.borrow().host.as_ref() {
            host.go_forward();
        }
        cx.notify();
    }

    pub(super) fn reload(&mut self, cx: &mut Context<Self>) {
        if let Some(host) = self.handles.slot.borrow().host.as_ref() {
            host.reload();
        }
        cx.notify();
    }
}

pub(super) struct SurfaceSize {
    pub(super) logical: (u32, u32),
    pub(super) device: (i32, i32),
    pub(super) scale: f32,
}

pub(super) fn open_host(
    window: &Window,
    cx: &App,
    surface: &WindowCompositionSurface,
    size: SurfaceSize,
    is_devtools: bool,
    url: &str,
) -> Result<PageHost, String> {
    let display =
        wayland_display(window).ok_or_else(|| "The window cannot host a page.".to_string())?;
    let wl_surface =
        wayland_surface(surface).ok_or_else(|| "The window cannot host a page.".to_string())?;
    let refresh_mhz = refresh_rate_mhz(window.refresh_interval(cx));
    if is_devtools {
        PageHost::open_inspector(
            display,
            wl_surface,
            size.logical,
            size.device,
            size.scale,
            refresh_mhz,
            url,
        )
    } else {
        PageHost::open(
            display,
            wl_surface,
            size.logical,
            size.device,
            size.scale,
            refresh_mhz,
            url,
        )
    }
}

pub(super) fn wayland_display(window: &Window) -> Option<*mut std::ffi::c_void> {
    let handle = window.display_handle().ok()?;
    match handle.as_raw() {
        RawDisplayHandle::Wayland(wayland) => Some(wayland.display.as_ptr()),
        _ => None,
    }
}

pub(super) fn button_code(button: &MouseButton) -> Option<u32> {
    match button {
        MouseButton::Left => Some(1),
        MouseButton::Middle => Some(2),
        MouseButton::Right => Some(3),
        MouseButton::Navigate(_) => None,
    }
}

pub(super) const PIXELS_PER_LINE: f32 = 20.0;

pub(super) fn scroll_deltas_2d(delta: &ScrollDelta) -> (f64, f64) {
    match delta {
        ScrollDelta::Pixels(point) => {
            (f64::from(f32::from(point.x)), f64::from(f32::from(point.y)))
        }
        ScrollDelta::Lines(point) => (
            f64::from(point.x * PIXELS_PER_LINE),
            f64::from(point.y * PIXELS_PER_LINE),
        ),
    }
}

pub(super) const WPE_BUTTON1_MASK: u32 = 1 << 20;

pub(super) const WPE_BUTTON2_MASK: u32 = 1 << 21;

pub(super) const WPE_BUTTON3_MASK: u32 = 1 << 22;

pub(super) fn desk_cursor(cursor: PageCursor) -> CursorStyle {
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
