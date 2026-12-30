use super::program_cursor::{choose_config, platform_display_fn, timestamp_ms};
use super::types::PollRequest;
use super::*;

pub(super) fn poll_worker(shared: Arc<(Mutex<PollRequest>, Condvar)>, wake: WakeSignal) {
    let (lock, condvar) = &*shared;
    loop {
        let (mut fds, timeout_ms) = {
            let mut guard = lock.lock().unwrap_or_else(|err| err.into_inner());
            loop {
                match &*guard {
                    PollRequest::Idle | PollRequest::Done { .. } | PollRequest::Polling => {
                        guard = condvar.wait(guard).unwrap_or_else(|err| err.into_inner());
                    }
                    PollRequest::Poll { .. } => {
                        if let PollRequest::Poll { fds, timeout_ms } =
                            std::mem::replace(&mut *guard, PollRequest::Polling)
                        {
                            break (fds, timeout_ms);
                        }
                    }
                    PollRequest::Shutdown => return,
                }
            }
        };
        unsafe {
            // SAFETY: `fds` is exclusively owned by this thread while polling;
            // `g_poll` only reads/writes `fds[..nfds]` and never touches GLib state.
            g_poll(fds.as_mut_ptr(), fds.len() as u32, timeout_ms);
        }
        {
            let mut guard = lock.lock().unwrap_or_else(|err| err.into_inner());
            if matches!(*guard, PollRequest::Shutdown) {
                condvar.notify_all();
                return;
            }
            // Wake before `Done` is visible, so `begin_turn` can drop this wake.
            wake.wake();
            *guard = PollRequest::Done { fds };
            condvar.notify_all();
        }
    }
}

pub(super) fn shared_poller() -> Result<Rc<RefCell<GlibPoller>>, String> {
    SHARED_POLLER.with(|slot| {
        if let Some(existing) = slot.borrow().upgrade() {
            return Ok(existing);
        }
        let created = Rc::new(RefCell::new(GlibPoller::new()?));
        *slot.borrow_mut() = Rc::downgrade(&created);
        Ok(created)
    })
}

pub(super) fn pause_shared_poller(dispatch: bool) {
    SHARED_POLLER.with(|slot| {
        if let Some(existing) = slot.borrow().upgrade()
            && let Ok(mut poller) = existing.try_borrow_mut()
        {
            poller.finish_prepared(dispatch);
        }
    });
}

impl Drop for HostInner {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl HostInner {
    pub(super) fn empty(
        wake_signal: WakeSignal,
        poller: Rc<RefCell<GlibPoller>>,
        inspector_view: bool,
    ) -> Self {
        Self {
            client: EglClient {
                export_egl_image: None,
                export_fdo_egl_image: None,
                export_shm_buffer: None,
                reserved0: None,
                reserved1: None,
            },
            exportable: AtomicPtr::new(ptr::null_mut()),
            pending: AtomicPtr::new(ptr::null_mut()),
            displayed: AtomicPtr::new(ptr::null_mut()),
            shutting_down: AtomicBool::new(false),
            view: ptr::null_mut(),
            user_content_manager: ptr::null_mut(),
            backend: ptr::null_mut(),
            display: ptr::null_mut(),
            context: ptr::null_mut(),
            egl_surface: ptr::null_mut(),
            egl_window: ptr::null_mut(),
            image_target: None,
            program: 0,
            texture: 0,
            buffer: 0,
            logical: (0, 0),
            device: (0, 0),
            scale: 1.0,
            refresh_mhz: 0,
            shown: false,
            inspector_view,
            handed_off: false,
            cursor: AtomicU8::new(PageCursor::Arrow as u8),
            cursor_dirty: AtomicBool::new(false),
            nav: Mutex::new(NavSnapshot::default()),
            nav_dirty: AtomicBool::new(false),
            prompt: RefCell::default(),
            popup: RefCell::default(),
            close_requested: Cell::new(false),
            scale_wait: Cell::new(0),
            viewport_dirty: Cell::new(true),
            started_at: Instant::now(),
            wake_signal,
            poller: RefCell::new(Some(poller)),
        }
    }

    pub(super) fn event_time_ms(&self) -> u32 {
        timestamp_ms(self.started_at.elapsed())
    }

    pub(super) fn set_target_refresh_rate(&mut self, refresh_mhz: u32) {
        let rate = if refresh_mhz == 0 {
            DEFAULT_REFRESH_MHZ
        } else {
            refresh_mhz
        };
        if self.backend.is_null() || self.refresh_mhz == rate {
            return;
        }
        self.refresh_mhz = rate;
        unsafe {
            // SAFETY: `backend` is alive and `rate` is in millihertz.
            wpe_view_backend_set_target_refresh_rate(self.backend, rate);
        }
    }

    pub(super) fn connect_egl(
        &mut self,
        display: *mut c_void,
        surface: *mut c_void,
        device: (i32, i32),
    ) -> Result<(), String> {
        let get_platform = platform_display_fn()?;
        let egl_display = unsafe {
            // SAFETY: `display` is the window's `wl_display`. The attrib list is null.
            get_platform(EGL_PLATFORM_WAYLAND_KHR, display, ptr::null())
        };
        if egl_display.is_null() {
            return Err("The page surface failed to start.".into());
        }
        let started = unsafe {
            // SAFETY: `egl_display` came from eglGetPlatformDisplay. Major and minor are unused.
            eglInitialize(egl_display, ptr::null_mut(), ptr::null_mut())
        };
        if started == 0 {
            return Err("The page surface failed to start.".into());
        }
        self.display = egl_display;
        let bound = unsafe { eglBindAPI(EGL_OPENGL_ES_API) };
        if bound == 0 {
            return Err("The page surface failed to start.".into());
        }
        let config = choose_config(egl_display)?;
        let context_attribs = [EGL_CONTEXT_CLIENT_VERSION, 2, EGL_NONE];
        let context = unsafe {
            // SAFETY: `config` was chosen for this display. The share context is null.
            eglCreateContext(
                egl_display,
                config,
                ptr::null_mut(),
                context_attribs.as_ptr(),
            )
        };
        if context.is_null() {
            return Err("The page surface failed to start.".into());
        }
        self.context = context;
        let window = unsafe {
            // SAFETY: `surface` is the composition `wl_surface`. Width and height are positive.
            wl_egl_window_create(surface, device.0, device.1)
        };
        if window.is_null() {
            return Err("The page surface failed to start.".into());
        }
        self.egl_window = window;
        let egl_surface = unsafe {
            // SAFETY: `window` is a wl_egl_window for this display and config.
            eglCreateWindowSurface(egl_display, config, window, ptr::null())
        };
        if egl_surface.is_null() {
            return Err("The page surface failed to start.".into());
        }
        self.egl_surface = egl_surface;
        let current = unsafe { eglMakeCurrent(egl_display, egl_surface, egl_surface, context) };
        if current == 0 {
            return Err("The page surface failed to start.".into());
        }
        unsafe {
            // SAFETY: `egl_display` is current on this thread. Interval 0 skips
            // the extra vertical blank wait. The desk frame already waits.
            eglSwapInterval(egl_display, 0);
        }
        self.make_program()?;
        let target = unsafe {
            // SAFETY: the pointer is the GLES extension installed with this context.
            eglGetProcAddress(c"glEGLImageTargetTexture2DOES".as_ptr().cast())
        };
        if target.is_null() {
            return Err("The page surface failed to start.".into());
        }
        self.image_target = Some(unsafe {
            // SAFETY: the extension symbol matches `ImageTarget`.
            std::mem::transmute::<*mut c_void, ImageTarget>(target)
        });
        Ok(())
    }

    pub(super) fn init_fdo(&self) -> Result<(), String> {
        static READY: AtomicBool = AtomicBool::new(false);
        if READY.load(Ordering::Acquire) {
            return Ok(());
        }
        let ok = unsafe {
            // SAFETY: `display` is current for this thread. The call runs once.
            wpe_fdo_initialize_for_egl_display(self.display)
        };
        if !ok {
            return Err("The page surface failed to start.".into());
        }
        READY.store(true, Ordering::Release);
        Ok(())
    }

    pub(super) fn present(&self, image: *mut c_void) {
        if self.shutting_down.load(Ordering::Acquire)
            || self.image_target.is_none()
            || self.device.0 <= 0
            || self.device.1 <= 0
        {
            self.release(image);
            self.frame_complete();
            return;
        }
        let (image_w, image_h) = unsafe {
            (
                wpe_fdo_egl_exported_image_get_width(image),
                wpe_fdo_egl_exported_image_get_height(image),
            )
        };
        self.note_frame_size(image_w, image_h);
        let egl_image = unsafe { wpe_fdo_egl_exported_image_get_egl_image(image) };
        if egl_image.is_null() {
            self.release(image);
            self.frame_complete();
            return;
        }
        let Some(target) = self.image_target else {
            self.release(image);
            return;
        };
        unsafe {
            // SAFETY: the EGL context is the one created for this surface, on this thread.
            let already_current = eglGetCurrentContext() == self.context
                && eglGetCurrentSurface(EGL_DRAW) == self.egl_surface;
            if !already_current {
                if eglMakeCurrent(
                    self.display,
                    self.egl_surface,
                    self.egl_surface,
                    self.context,
                ) == 0
                {
                    self.release(image);
                    self.frame_complete();
                    return;
                }
                glUseProgram(self.program);
                glBindBuffer(GL_ARRAY_BUFFER, self.buffer);
                self.viewport_dirty.set(true);
            }
            if self.viewport_dirty.replace(false) {
                glViewport(0, 0, self.device.0, self.device.1);
            }
            glBindTexture(GL_TEXTURE_2D, self.texture);
            target(GL_TEXTURE_2D, egl_image);
            // The image bind can restore a linear filter. Set nearest after it.
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAX_LEVEL, 0);
            glDrawArrays(GL_TRIANGLE_STRIP, 0, 4);
            eglSwapBuffers(self.display, self.egl_surface);
        }
        // The GPU may still be reading this image. Release the previous one.
        let previous = self.displayed.swap(image, Ordering::AcqRel);
        if !previous.is_null() {
            self.release(previous);
        }
        self.frame_complete();
    }

    pub(super) fn shutdown(&mut self) {
        self.shutting_down.store(true, Ordering::SeqCst);
        pause_shared_poller(false);
        self.answer_prompt(PromptAnswer::Dismiss);
        self.drop_pending_popup();
        let self_ptr = self as *mut HostInner as *mut c_void;
        let manager = self.user_content_manager;
        self.user_content_manager = ptr::null_mut();
        if !manager.is_null() {
            unsafe {
                // SAFETY: `manager` belongs to `view`, which is still alive here.
                g_signal_handlers_disconnect_matched(
                    manager,
                    G_SIGNAL_MATCH_DATA,
                    0,
                    0,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    self_ptr,
                );
            }
        }
        let view = self.view;
        if !view.is_null() {
            unsafe {
                // SAFETY: disconnect `HostInner` callbacks before releasing `view`.
                g_signal_handlers_disconnect_matched(
                    view,
                    G_SIGNAL_MATCH_DATA,
                    0,
                    0,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    self_ptr,
                );
            }
        }
        pause_shared_poller(false);
        if let Ok(mut poller) = self.poller.try_borrow_mut() {
            poller.take();
        }
        let pending = self.pending.swap(ptr::null_mut(), Ordering::AcqRel);
        if !pending.is_null() {
            self.release(pending);
        }
        let displayed = self.displayed.swap(ptr::null_mut(), Ordering::AcqRel);
        if !displayed.is_null() {
            self.release(displayed);
        }
        self.view = ptr::null_mut();
        self.backend = ptr::null_mut();
        if !view.is_null() {
            unsafe {
                // SAFETY: `view` is the owned WebKit view. Unref runs the exportable destroy notify.
                // The notify may run before this call returns. It only frees the exportable.
                g_object_unref(view);
            }
        } else if !self.handed_off {
            let exportable = self.exportable.swap(ptr::null_mut(), Ordering::AcqRel);
            if !exportable.is_null() {
                unsafe { wpe_view_backend_exportable_fdo_destroy(exportable) };
            }
        }
        self.exportable.store(ptr::null_mut(), Ordering::Release);
        if !self.display.is_null() {
            unsafe {
                // SAFETY: drop our context and surface only. Do not terminate a shared display.
                eglMakeCurrent(
                    self.display,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                );
            }
        }
        if !self.egl_surface.is_null() {
            unsafe { eglDestroySurface(self.display, self.egl_surface) };
            self.egl_surface = ptr::null_mut();
        }
        if !self.context.is_null() {
            unsafe { eglDestroyContext(self.display, self.context) };
            self.context = ptr::null_mut();
        }
        if !self.egl_window.is_null() {
            unsafe { wl_egl_window_destroy(self.egl_window) };
            self.egl_window = ptr::null_mut();
        }
    }
}
