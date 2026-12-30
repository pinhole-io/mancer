use super::mount::warm_gio_singletons;
use super::page_inspector::browser_dirs;
use super::program_cursor::{c_path, navigation_uri};
use super::pump::ViewSource;
use super::*;

unsafe extern "C" {
    fn webkit_web_view_new_with_related_view(
        backend: *mut c_void,
        related: *mut c_void,
    ) -> *mut c_void;
}

fn new_context() -> Result<*mut c_void, String> {
    let (data_dir, cache_dir) = browser_dirs()?;
    let data = c_path(&data_dir)?;
    let cache = c_path(&cache_dir)?;
    let lib_dir = c_path(Path::new(env!("MANCER_WPE_LIBDIR")))?;
    let manager = unsafe {
        // SAFETY: both paths are nul-terminated and live for this call.
        mancer_page_data_manager(data.as_ptr(), cache.as_ptr())
    };
    if manager.is_null() {
        return Err("The page data directory could not be created.".into());
    }
    let context = unsafe {
        // SAFETY: `manager` is the reference created above.
        let context = webkit_web_context_new_with_website_data_manager(manager);
        g_object_unref(manager.cast());
        context
    };
    if context.is_null() {
        return Err("The page surface failed to start.".into());
    }
    unsafe {
        // SAFETY: the context is a new WebKit context. The sandbox stays on.
        // The library directory is bind-mounted read-only so the web process
        // can load WPE without receiving the daemon socket.
        webkit_web_context_set_sandbox_enabled(context, 1);
        webkit_web_context_add_path_to_sandbox(context, lib_dir.as_ptr(), 1);
    }
    Ok(context)
}

impl HostInner {
    pub(super) fn open_view(&mut self, source: ViewSource<'_>) -> Result<(), String> {
        warm_gio_singletons();
        let context = match source {
            ViewSource::Page(_) | ViewSource::Inspector(_) => new_context()?,
            ViewSource::Related(_) => ptr::null_mut(),
        };
        let exportable = self.exportable.load(Ordering::Acquire);
        let backend = unsafe {
            // SAFETY: WebKit takes the backend. The destroy notify frees the exportable.
            webkit_web_view_backend_new(self.backend, Some(destroy_exportable), exportable)
        };
        if backend.is_null() {
            if !context.is_null() {
                unsafe { g_object_unref(context.cast()) };
            }
            return Err("The page surface failed to start.".into());
        }
        self.handed_off = true;
        let view = match source {
            ViewSource::Related(opener) => unsafe {
                // SAFETY: `opener` is the live view inside its `create` signal.
                // The new view shares its sandboxed context.
                webkit_web_view_new_with_related_view(backend, opener.view)
            },
            ViewSource::Page(_) | ViewSource::Inspector(_) => unsafe {
                // SAFETY: `context` is the reference from `new_context`.
                let view = webkit_web_view_new_with_context(backend, context);
                g_object_unref(context.cast());
                view
            },
        };
        if view.is_null() {
            return Err("The page surface failed to start.".into());
        }
        self.view = view;
        let settings = unsafe {
            // SAFETY: `view` is a valid WebKitWebView created above.
            webkit_web_view_get_settings(view)
        };
        if !settings.is_null() {
            unsafe {
                // SAFETY: `settings` belongs to `view` and is non-null.
                webkit_settings_set_enable_smooth_scrolling(settings, 1);
                webkit_settings_set_enable_dns_prefetching(settings, 1);
                webkit_settings_set_enable_page_cache(settings, 1);
                webkit_settings_set_enable_developer_extras(
                    settings,
                    i32::from(!self.inspector_view),
                );
            }
        }
        let data = self as *const HostInner as *mut c_void;
        unsafe {
            // SAFETY: `on_decide` matches the decide-policy signal. The view stays alive.
            g_signal_connect_data(
                view,
                c"decide-policy".as_ptr(),
                Some(std::mem::transmute::<
                    unsafe extern "C" fn(*mut c_void, *mut c_void, i32, *mut c_void) -> i32,
                    unsafe extern "C" fn(),
                >(on_decide)),
                ptr::null_mut(),
                None,
                0,
            );
            if !self.inspector_view {
                g_signal_connect_data(
                    view,
                    c"notify::uri".as_ptr(),
                    Some(std::mem::transmute::<
                        unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void),
                        unsafe extern "C" fn(),
                    >(on_nav_notify)),
                    data,
                    None,
                    0,
                );
                g_signal_connect_data(
                    view,
                    c"notify::title".as_ptr(),
                    Some(std::mem::transmute::<
                        unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void),
                        unsafe extern "C" fn(),
                    >(on_nav_notify)),
                    data,
                    None,
                    0,
                );
                g_signal_connect_data(
                    view,
                    c"load-changed".as_ptr(),
                    Some(std::mem::transmute::<
                        unsafe extern "C" fn(*mut c_void, i32, *mut c_void),
                        unsafe extern "C" fn(),
                    >(on_load_changed)),
                    data,
                    None,
                    0,
                );
            } else {
                g_signal_connect_data(
                    view,
                    c"create".as_ptr(),
                    Some(std::mem::transmute::<
                        unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> *mut c_void,
                        unsafe extern "C" fn(),
                    >(on_create)),
                    ptr::null_mut(),
                    None,
                    0,
                );
            }
        }
        self.install_cursor();
        self.install_prompts();
        match source {
            ViewSource::Page(url) => {
                self.install_popup_opener();
                self.load(url);
            }
            ViewSource::Inspector(url) => self.load(url),
            // WebKit loads the popup address after `create` returns.
            ViewSource::Related(_) => self.install_popup_close(),
        }
        Ok(())
    }

    pub(super) fn view_call(&self, call: unsafe extern "C" fn(*mut c_void)) {
        if self.view.is_null() {
            return;
        }
        unsafe {
            // SAFETY: `view` is the WebKit view. `call` is a view method that only needs that pointer.
            call(self.view);
        }
    }

    pub(super) fn release(&self, image: *mut c_void) {
        let exportable = self.exportable.load(Ordering::Acquire);
        if exportable.is_null() || image.is_null() {
            return;
        }
        unsafe {
            // SAFETY: `image` was delivered by this exportable and has not been released yet.
            wpe_view_backend_exportable_fdo_egl_dispatch_release_exported_image(exportable, image);
        }
    }

    pub(super) fn frame_complete(&self) {
        let exportable = self.exportable.load(Ordering::Acquire);
        if exportable.is_null() {
            return;
        }
        unsafe {
            // SAFETY: `exportable` is alive. This tells WPE the last frame was shown.
            wpe_view_backend_exportable_fdo_dispatch_frame_complete(exportable);
        }
    }
}

pub(super) unsafe extern "C" fn on_exported_image(data: *mut c_void, image: *mut c_void) {
    if data.is_null() || image.is_null() {
        return;
    }
    // SAFETY: `data` is the HostInner box. It stays alive until the exportable is destroyed.
    let host = unsafe { &*data.cast::<HostInner>() };
    let previous = host.pending.swap(image, Ordering::AcqRel);
    if !previous.is_null() {
        host.release(previous);
    }
}

pub(super) unsafe extern "C" fn destroy_exportable(data: *mut c_void) {
    if data.is_null() {
        return;
    }
    // SAFETY: WebKit calls this once with the exportable pointer passed at view creation.
    unsafe { wpe_view_backend_exportable_fdo_destroy(data) };
}

pub(super) unsafe extern "C" fn on_decide(
    _view: *mut c_void,
    decision: *mut c_void,
    decision_type: i32,
    _data: *mut c_void,
) -> i32 {
    if decision.is_null() {
        return 0;
    }
    // Navigation and new-window actions. Response decisions are subresources.
    if decision_type == 0 || decision_type == 1 {
        let uri = unsafe { navigation_uri(decision) };
        if crate::session::safe_browser_url(&uri).is_none() {
            unsafe { webkit_policy_decision_ignore(decision) };
        } else {
            unsafe { webkit_policy_decision_use(decision) };
        }
        return 1;
    }
    if decision_type == 2 {
        unsafe { webkit_policy_decision_use(decision) };
        return 1;
    }
    unsafe { webkit_policy_decision_ignore(decision) };
    1
}

pub(super) unsafe extern "C" fn on_create(
    view: *mut c_void,
    navigation_action: *mut c_void,
    _data: *mut c_void,
) -> *mut c_void {
    if view.is_null() || navigation_action.is_null() {
        return ptr::null_mut();
    }
    let request = unsafe { webkit_navigation_action_get_request(navigation_action) };
    if request.is_null() {
        return ptr::null_mut();
    }
    let uri = unsafe { webkit_uri_request_get_uri(request) };
    if uri.is_null() {
        return ptr::null_mut();
    }
    let text = unsafe { CStr::from_ptr(uri).to_string_lossy() };
    if let Some(clean) = crate::session::safe_browser_url(&text)
        && let Ok(c_url) = CString::new(clean)
    {
        unsafe { webkit_web_view_load_uri(view, c_url.as_ptr()) };
    }
    ptr::null_mut()
}

pub(super) unsafe extern "C" fn on_nav_notify(
    view: *mut c_void,
    _pspec: *mut c_void,
    data: *mut c_void,
) {
    if view.is_null() || data.is_null() {
        return;
    }
    let host = unsafe { &*(data as *const HostInner) };
    if host.shutting_down.load(Ordering::Acquire) {
        return;
    }
    let loading = unsafe { webkit_web_view_is_loading(view) != 0 };
    sync_nav_state(host, view, !loading);
}

pub(super) unsafe extern "C" fn on_load_changed(
    view: *mut c_void,
    load_event: i32,
    data: *mut c_void,
) {
    if view.is_null() || data.is_null() {
        return;
    }
    let host = unsafe { &*(data as *const HostInner) };
    if host.shutting_down.load(Ordering::Acquire) {
        return;
    }
    let record_visit = matches!(load_event, WEBKIT_LOAD_COMMITTED | WEBKIT_LOAD_FINISHED);
    sync_nav_state(host, view, record_visit);
}

pub(super) fn sync_nav_state(host: &HostInner, view: *mut c_void, record_visit: bool) {
    let uri = unsafe { cstr_to_string(webkit_web_view_get_uri(view)) };
    let title = unsafe { cstr_to_string(webkit_web_view_get_title(view)) };
    let can_go_back = unsafe { webkit_web_view_can_go_back(view) != 0 };
    let can_go_forward = unsafe { webkit_web_view_can_go_forward(view) != 0 };
    {
        let mut nav = host.nav.lock().unwrap_or_else(|err| err.into_inner());
        let same_payload = nav.uri == uri
            && nav.title == title
            && nav.can_go_back == can_go_back
            && nav.can_go_forward == can_go_forward
            && (!record_visit || nav.record_visit);
        if same_payload {
            return;
        }
        nav.uri = uri;
        nav.title = title;
        nav.can_go_back = can_go_back;
        nav.can_go_forward = can_go_forward;
        nav.record_visit = nav.record_visit || record_visit;
    }
    host.nav_dirty.store(true, Ordering::Release);
    host.wake_signal.wake();
}

pub(super) unsafe fn cstr_to_string(ptr: *const c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(ptr).to_string_lossy().into_owned() }
}
