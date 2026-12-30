use super::mount::device_px;
use super::page_inspector::{page_helpers_ready, prepare_runtime};
use super::shared::{pause_shared_poller, shared_poller};
use super::types::Axis2dEvent;
use super::view::on_exported_image;
use super::*;

/// How a new view starts.
#[derive(Clone, Copy)]
pub(super) enum ViewSource<'a> {
    Page(&'a str),
    Inspector(&'a str),
    /// A popup that shares the process and opener of this live page.
    Related(&'a HostInner),
}

/// One page bound to one composition surface.
pub(in super::super) struct PageHost {
    pub(super) inner: Box<HostInner>,
}

impl PageHost {
    /// Open `url` on `surface`. `display` is the GPUI `wl_display`.
    ///
    /// Both pointers must stay valid until this value is dropped.
    pub(in super::super) fn open(
        display: *mut c_void,
        surface: *mut c_void,
        logical: (u32, u32),
        device: (i32, i32),
        scale: f32,
        refresh_mhz: u32,
        url: &str,
    ) -> Result<Self, String> {
        Self::open_with_kind(
            display,
            surface,
            logical,
            device,
            scale,
            refresh_mhz,
            ViewSource::Page(url),
        )
    }

    /// Open a DevTools inspector page bound to `surface`.
    pub(in super::super) fn open_inspector(
        display: *mut c_void,
        surface: *mut c_void,
        logical: (u32, u32),
        device: (i32, i32),
        scale: f32,
        refresh_mhz: u32,
        url: &str,
    ) -> Result<Self, String> {
        Self::open_with_kind(
            display,
            surface,
            logical,
            device,
            scale,
            refresh_mhz,
            ViewSource::Inspector(url),
        )
    }

    pub(super) fn open_with_kind(
        display: *mut c_void,
        surface: *mut c_void,
        logical: (u32, u32),
        device: (i32, i32),
        scale: f32,
        refresh_mhz: u32,
        source: ViewSource<'_>,
    ) -> Result<Self, String> {
        let inspector_view = matches!(source, ViewSource::Inspector(_));
        if display.is_null() || surface.is_null() || logical.0 == 0 || logical.1 == 0 {
            return Err("The window cannot host a page.".into());
        }
        if !page_helpers_ready() {
            return Err("The page engine is not installed.".into());
        }
        let (poller, wake_signal) = if let ViewSource::Related(opener) = source {
            // `create` can run while the poller is borrowed for a dispatch.
            let poller = opener
                .poller
                .borrow()
                .clone()
                .ok_or_else(|| "The page surface failed to start.".to_string())?;
            (poller, opener.wake_signal.clone())
        } else {
            prepare_runtime()?;
            let poller = shared_poller()?;
            pause_shared_poller(true);
            let wake_signal = poller.borrow().wake_signal();
            (poller, wake_signal)
        };
        let mut inner = Box::new(HostInner::empty(wake_signal, poller, inspector_view));
        inner.connect_egl(display, surface, device)?;
        inner.init_fdo()?;
        let data = inner.as_mut() as *mut HostInner;
        inner.client.export_fdo_egl_image = Some(on_exported_image);
        let exportable = unsafe {
            // SAFETY: `client` stays inside this box. `data` is that same box.
            // WPE copies the client or reads it during this call.
            wpe_view_backend_exportable_fdo_egl_create(
                &inner.client,
                data.cast(),
                logical.0,
                logical.1,
            )
        };
        if exportable.is_null() {
            return Err("The page surface failed to start.".into());
        }
        inner.exportable.store(exportable, Ordering::Release);
        let backend = unsafe {
            // SAFETY: `exportable` was just created and is not null.
            wpe_view_backend_exportable_fdo_get_view_backend(exportable)
        };
        if backend.is_null() {
            return Err("The page surface failed to start.".into());
        }
        inner.backend = backend;
        inner.logical = logical;
        inner.device = device;
        inner.scale = scale;
        inner.open_view(source)?;
        // The web process resets the size when it starts, and it drops a scale
        // sent before that. Send both after the view exists.
        inner.apply_geometry();
        inner.set_target_refresh_rate(refresh_mhz);
        inner.set_shown(true);
        Ok(Self { inner })
    }

    pub(in super::super) fn resize(&mut self, logical: (u32, u32), device: (i32, i32), scale: f32) {
        if logical.0 == 0 || logical.1 == 0 || device.0 <= 0 || device.1 <= 0 {
            return;
        }
        let same = self.inner.logical == logical
            && self.inner.device == device
            && self.inner.scale == scale;
        if same {
            return;
        }
        self.pause_pump();
        self.inner.logical = logical;
        self.inner.device = device;
        self.inner.scale = scale;
        self.inner.scale_wait.set(0);
        self.inner.apply_geometry();
        self.inner.wake_signal.wake();
    }

    pub(in super::super) fn set_target_refresh_rate(&mut self, refresh_mhz: u32) {
        self.inner.set_target_refresh_rate(refresh_mhz);
    }

    pub(in super::super) fn cursor(&self) -> PageCursor {
        PageCursor::from_tag(self.inner.cursor.load(Ordering::Acquire))
    }

    /// True once, after the page asks for a different pointer.
    pub(in super::super) fn cursor_changed(&self) -> bool {
        self.inner.cursor_dirty.swap(false, Ordering::AcqRel)
    }

    pub(in super::super) fn take_nav_snapshot(&self) -> Option<NavSnapshot> {
        if !self.inner.nav_dirty.swap(false, Ordering::AcqRel) {
            return None;
        }
        Some(
            self.inner
                .nav
                .lock()
                .unwrap_or_else(|err| err.into_inner())
                .clone(),
        )
    }

    pub(in super::super) fn clear_cursor(&self) {
        let previous = self
            .inner
            .cursor
            .swap(PageCursor::Arrow as u8, Ordering::AcqRel);
        if previous != PageCursor::Arrow as u8 {
            self.inner.cursor_dirty.store(true, Ordering::Release);
        }
    }

    pub(in super::super) fn wake_signal(&self) -> WakeSignal {
        self.inner.wake_signal.clone()
    }

    pub(in super::super) fn pump_hosts(hosts: &[&PageHost]) -> PollArm {
        let Some(first) = hosts.first() else {
            return PollArm::Wait;
        };
        let poller = first.inner.poller.borrow().clone();
        if let Some(poller_rc) = poller.as_ref()
            && let Ok(mut poller) = poller_rc.try_borrow_mut()
        {
            poller.begin_turn();
        }
        for _ in 0..MAX_GLIB_TURNS {
            let dispatched = unsafe {
                // SAFETY: non-blocking glib turn on the GPUI main thread.
                g_main_context_iteration(ptr::null_mut(), 0)
            };
            if dispatched == 0 {
                break;
            }
        }
        let mut any_presented = false;
        for host in hosts {
            let image = host.inner.pending.swap(ptr::null_mut(), Ordering::AcqRel);
            if !image.is_null() {
                host.inner.present(image);
                any_presented = true;
            }
        }
        if any_presented {
            // Flush `frame_complete` and buffer release messages immediately.
            for _ in 0..MAX_POST_PRESENT_TURNS {
                let dispatched = unsafe {
                    // SAFETY: bounded non-blocking flush on the GPUI main thread.
                    g_main_context_iteration(ptr::null_mut(), 0)
                };
                if dispatched == 0 {
                    break;
                }
            }
        }
        let has_pending = hosts
            .iter()
            .any(|host| !host.inner.pending.load(Ordering::Acquire).is_null());
        if let Some(poller_rc) = poller.as_ref()
            && let Ok(mut poller) = poller_rc.try_borrow_mut()
        {
            return poller.arm_next(has_pending);
        }
        PollArm::Yield
    }

    pub(in super::super) fn pause_pump(&self) {
        if let Ok(slot) = self.inner.poller.try_borrow()
            && let Some(poller_rc) = slot.as_ref()
            && let Ok(mut poller) = poller_rc.try_borrow_mut()
        {
            poller.pause();
        }
    }

    pub(in super::super) fn set_shown(&mut self, shown: bool) {
        if self.inner.shown == shown {
            return;
        }
        self.pause_pump();
        if !shown {
            self.inner.answer_prompt(PromptAnswer::Dismiss);
        }
        self.inner.set_shown(shown);
        if shown {
            self.inner.wake_signal.wake();
        }
    }

    pub(in super::super) fn load(&self, url: &str) {
        self.pause_pump();
        self.inner.load(url);
        self.inner.wake_signal.wake();
    }

    pub(in super::super) fn go_back(&self) {
        self.pause_pump();
        self.inner.view_call(webkit_web_view_go_back);
        self.inner.wake_signal.wake();
    }

    pub(in super::super) fn go_forward(&self) {
        self.pause_pump();
        self.inner.view_call(webkit_web_view_go_forward);
        self.inner.wake_signal.wake();
    }

    pub(in super::super) fn reload(&self) {
        self.pause_pump();
        self.inner.view_call(webkit_web_view_reload);
        self.inner.wake_signal.wake();
    }

    pub(in super::super) fn pointer(
        &self,
        motion: bool,
        x: i32,
        y: i32,
        button: u32,
        pressed: bool,
        modifiers: u32,
    ) {
        if self.inner.backend.is_null() {
            return;
        }
        // WebKit divides these coordinates by the device scale. Send device pixels.
        let (x, y) = device_px(x, y, self.inner.scale);
        let event = PointerEvent {
            kind: if motion {
                POINTER_MOTION
            } else {
                POINTER_BUTTON
            },
            time: self.inner.event_time_ms(),
            x,
            y,
            button,
            state: u32::from(pressed),
            modifiers,
        };
        unsafe {
            // SAFETY: `backend` belongs to the exportable, which outlives this call.
            wpe_view_backend_dispatch_pointer_event(self.inner.backend, &event);
        }
    }

    pub(in super::super) fn key(&self, keysym: u32, pressed: bool, modifiers: u32) {
        if self.inner.backend.is_null() {
            return;
        }
        let event = KeyEvent {
            time: self.inner.event_time_ms(),
            key_code: keysym,
            hardware_key_code: 0,
            pressed,
            modifiers,
        };
        unsafe {
            // SAFETY: `backend` belongs to the exportable, which outlives this call.
            wpe_view_backend_dispatch_keyboard_event(self.inner.backend, &event);
        }
    }

    pub(in super::super) fn scroll_2d(&self, x: i32, y: i32, dx: f64, dy: f64, modifiers: u32) {
        if self.inner.backend.is_null() || (dx == 0.0 && dy == 0.0) {
            return;
        }
        let (px_x, px_y) = device_px(x, y, self.inner.scale);
        let scale = f64::from(self.inner.scale.max(0.05));
        let event = Axis2dEvent {
            base: AxisEvent {
                kind: AXIS_MOTION_SMOOTH | AXIS_MASK_2D,
                time: self.inner.event_time_ms(),
                x: px_x,
                y: px_y,
                axis: 0,
                value: 0,
                modifiers,
            },
            x_axis: dx * scale,
            y_axis: dy * scale,
        };
        unsafe {
            // SAFETY: `backend` belongs to the exportable, which outlives this call.
            // `Axis2dEvent` starts with `AxisEvent` (`#[repr(C)]`), and WPE reads
            // `x_axis`/`y_axis` when `AXIS_MASK_2D` is set in `base.kind`.
            wpe_view_backend_dispatch_axis_event(self.inner.backend, (&raw const event).cast());
        }
    }
}
