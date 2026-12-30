//! A page that another page opens with `window.open()` or `target="_blank"`.
//!
//! WebKit needs the new view before `create` returns, so the opener keeps a
//! spare surface ready and builds the related view on it at once.

use super::pump::ViewSource;
use super::view::cstr_to_string;
use super::*;

unsafe extern "C" {
    fn webkit_navigation_action_is_user_gesture(action: *mut c_void) -> i32;
}

/// The spare `wl_surface` a popup draws on.
#[derive(Clone, Copy)]
pub(in super::super) struct PopupSurface {
    pub(in super::super) display: *mut c_void,
    pub(in super::super) surface: *mut c_void,
}

#[derive(Default)]
pub(super) struct PopupLink {
    surface: Option<PopupSurface>,
    pending: Option<PageHost>,
    /// True while the desk shows a popup from this page.
    open: bool,
}

impl PopupLink {
    fn free_surface(&self) -> Option<PopupSurface> {
        if self.open || self.pending.is_some() {
            return None;
        }
        self.surface
    }
}

/// A popup may start blank, as `window.open()` does, or at a web address.
pub(super) fn popup_target_allowed(uri: &str) -> bool {
    uri.is_empty() || uri == "about:blank" || crate::session::safe_browser_url(uri).is_some()
}

impl HostInner {
    pub(super) fn install_popup_opener(&mut self) {
        let data = self as *const HostInner as *mut c_void;
        unsafe {
            // SAFETY: `on_popup` matches `create`. `shutdown` disconnects it.
            g_signal_connect_data(
                self.view,
                c"create".as_ptr(),
                Some(std::mem::transmute::<
                    unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> *mut c_void,
                    unsafe extern "C" fn(),
                >(on_popup)),
                data,
                None,
                0,
            );
        }
    }

    pub(super) fn install_popup_close(&mut self) {
        let data = self as *const HostInner as *mut c_void;
        unsafe {
            // SAFETY: `on_close` matches `close`. `shutdown` disconnects it.
            g_signal_connect_data(
                self.view,
                c"close".as_ptr(),
                Some(std::mem::transmute::<
                    unsafe extern "C" fn(*mut c_void, *mut c_void),
                    unsafe extern "C" fn(),
                >(on_close)),
                data,
                None,
                0,
            );
        }
    }

    pub(super) fn drop_pending_popup(&self) {
        let pending = self.popup.borrow_mut().pending.take();
        drop(pending);
    }
}

impl PageHost {
    /// Let this page open one popup on `surface`.
    ///
    /// The surface must stay valid until this page and its popup are dropped.
    pub(in super::super) fn set_popup_surface(&self, surface: PopupSurface) {
        self.inner.popup.borrow_mut().surface = Some(surface);
    }

    /// The popup this page just opened.
    pub(in super::super) fn take_popup(&self) -> Option<PageHost> {
        let mut link = self.inner.popup.borrow_mut();
        let popup = link.pending.take()?;
        link.open = true;
        Some(popup)
    }

    /// Allow the next popup after the desk dropped the last one.
    pub(in super::super) fn popup_closed(&self) {
        self.inner.popup.borrow_mut().open = false;
    }

    /// True once, after this popup called `window.close()`.
    pub(in super::super) fn take_close_request(&self) -> bool {
        self.inner.close_requested.replace(false)
    }
}

unsafe extern "C" fn on_popup(
    view: *mut c_void,
    action: *mut c_void,
    data: *mut c_void,
) -> *mut c_void {
    if view.is_null() || action.is_null() || data.is_null() {
        return ptr::null_mut();
    }
    // SAFETY: `data` is the host that connected this handler.
    let host = unsafe { &*data.cast::<HostInner>() };
    if host.shutting_down.load(Ordering::Acquire) || !host.shown {
        return ptr::null_mut();
    }
    let Some(target) = host.popup.borrow().free_surface() else {
        return ptr::null_mut();
    };
    let uri = unsafe {
        // SAFETY: `action` is live for this call.
        if webkit_navigation_action_is_user_gesture(action) == 0 {
            return ptr::null_mut();
        }
        let request = webkit_navigation_action_get_request(action);
        if request.is_null() {
            String::new()
        } else {
            cstr_to_string(webkit_uri_request_get_uri(request))
        }
    };
    if !popup_target_allowed(&uri) {
        return ptr::null_mut();
    }
    let Ok(popup) = PageHost::open_with_kind(
        target.display,
        target.surface,
        host.logical,
        host.device,
        host.scale,
        host.refresh_mhz,
        ViewSource::Related(host),
    ) else {
        return ptr::null_mut();
    };
    let created = popup.inner.view;
    host.popup.borrow_mut().pending = Some(popup);
    host.wake_signal.wake();
    created
}

unsafe extern "C" fn on_close(_view: *mut c_void, data: *mut c_void) {
    if data.is_null() {
        return;
    }
    // SAFETY: `data` is the host that connected this handler.
    let host = unsafe { &*data.cast::<HostInner>() };
    host.close_requested.set(true);
    host.wake_signal.wake();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popup_target_allows_blank_and_web_addresses_only() {
        assert!(popup_target_allowed(""));
        assert!(popup_target_allowed("about:blank"));
        assert!(popup_target_allowed(
            "http://localhost:41000/admin/?_popup=1"
        ));
        assert!(!popup_target_allowed("file:///etc/passwd"));
        assert!(!popup_target_allowed("javascript:alert(1)"));
    }

    #[test]
    fn popup_link_offers_its_surface_only_when_free() {
        let mut link = PopupLink::default();
        assert!(link.free_surface().is_none());
        link.surface = Some(PopupSurface {
            display: ptr::null_mut(),
            surface: ptr::null_mut(),
        });
        assert!(link.free_surface().is_some());
        link.open = true;
        assert!(link.free_surface().is_none());
    }
}
