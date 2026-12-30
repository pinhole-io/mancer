use super::shared::poll_worker;
use super::types::PollRequest;
use super::*;

pub(super) struct GlibPoller {
    pub(super) ctx: *mut c_void,
    pub(super) open_prepare: Option<i32>,
    pub(super) fd_buf: Vec<GPollFD>,
    pub(super) wake: WakeSignal,
    pub(super) shared: Arc<(Mutex<PollRequest>, Condvar)>,
    pub(super) thread: Option<JoinHandle<()>>,
}

impl GlibPoller {
    pub(super) fn new() -> Result<Self, String> {
        let ctx = unsafe {
            // SAFETY: returns GLib's global default context, which is always valid.
            g_main_context_default()
        };
        if ctx.is_null() {
            return Err("The page surface failed to start.".into());
        }
        let wake = WakeSignal::default();
        let shared = Arc::new((Mutex::new(PollRequest::Idle), Condvar::new()));
        let worker_wake = wake.clone();
        let worker_shared = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("mancer-wpe-poll".into())
            .spawn(move || poll_worker(worker_shared, worker_wake))
            .map_err(|_| "The page surface failed to start.".to_string())?;
        Ok(Self {
            ctx,
            open_prepare: None,
            fd_buf: Vec::with_capacity(16),
            wake,
            shared,
            thread: Some(thread),
        })
    }

    pub(super) fn wake_signal(&self) -> WakeSignal {
        self.wake.clone()
    }

    pub(super) fn finish_prepared(&mut self, dispatch: bool) {
        let Some(max_priority) = self.open_prepare.take() else {
            return;
        };
        let (lock, condvar) = &*self.shared;
        let mut guard = lock.lock().unwrap_or_else(|err| err.into_inner());
        if matches!(*guard, PollRequest::Poll { .. } | PollRequest::Polling) {
            unsafe {
                // SAFETY: `ctx` is the default GMainContext; wakeup is thread-safe
                // and unblocks `g_poll` via GLib's internal wakeup fd.
                g_main_context_wakeup(self.ctx);
            }
        }
        while matches!(*guard, PollRequest::Poll { .. } | PollRequest::Polling) {
            guard = condvar.wait(guard).unwrap_or_else(|err| err.into_inner());
        }
        let state = std::mem::replace(&mut *guard, PollRequest::Idle);
        drop(guard);
        if let PollRequest::Done { fds } = state {
            self.fd_buf = fds;
        }
        unsafe {
            // SAFETY: this thread acquired `ctx` when `open_prepare` was set.
            let ready = g_main_context_check(
                self.ctx,
                max_priority,
                self.fd_buf.as_ptr(),
                self.fd_buf.len() as i32,
            ) != 0;
            if dispatch && ready {
                g_main_context_dispatch(self.ctx);
            }
            g_main_context_release(self.ctx);
        }
    }

    pub(super) fn arm_next(&mut self, has_pending: bool) -> PollArm {
        if self.open_prepare.is_some() {
            self.begin_turn();
        }
        let acquired = unsafe {
            // SAFETY: called on the GPUI main thread for the default context.
            g_main_context_acquire(self.ctx) != 0
        };
        if !acquired {
            return PollArm::Yield;
        }
        let mut max_priority = 0i32;
        let ready = unsafe {
            // SAFETY: `ctx` is acquired on this thread.
            g_main_context_prepare(self.ctx, &mut max_priority) != 0
        };
        let mut timeout_ms = 0i32;
        loop {
            let cap = self.fd_buf.len().max(8);
            if self.fd_buf.len() < cap {
                self.fd_buf.resize(
                    cap,
                    GPollFD {
                        fd: 0,
                        events: 0,
                        revents: 0,
                    },
                );
            }
            let needed = unsafe {
                // SAFETY: `ctx` is acquired and `fd_buf` holds at least `cap` elements.
                g_main_context_query(
                    self.ctx,
                    max_priority,
                    &mut timeout_ms,
                    self.fd_buf.as_mut_ptr(),
                    self.fd_buf.len() as i32,
                )
            };
            let needed = needed.max(0) as usize;
            if needed <= self.fd_buf.len() {
                self.fd_buf.truncate(needed);
                break;
            }
            self.fd_buf.resize(
                needed,
                GPollFD {
                    fd: 0,
                    events: 0,
                    revents: 0,
                },
            );
        }
        if ready || has_pending || timeout_ms == 0 {
            for fd in &mut self.fd_buf {
                fd.revents = 0;
            }
            unsafe {
                // SAFETY: closes the open prepare cycle before yielding so
                // `g_main_context_iteration` or shutdown can run cleanly.
                let _ = g_main_context_check(
                    self.ctx,
                    max_priority,
                    self.fd_buf.as_ptr(),
                    self.fd_buf.len() as i32,
                );
                g_main_context_release(self.ctx);
            }
            return PollArm::Yield;
        }
        let fds = std::mem::take(&mut self.fd_buf);
        self.open_prepare = Some(max_priority);
        let (lock, condvar) = &*self.shared;
        let mut guard = lock.lock().unwrap_or_else(|err| err.into_inner());
        *guard = PollRequest::Poll { fds, timeout_ms };
        condvar.notify_one();
        PollArm::Wait
    }

    /// Close the open poll cycle before a pump turn.
    ///
    /// The worker wakes the driver when its poll ends. A wake left over from
    /// that poll would end the next wait at once and spin the main thread.
    pub(super) fn begin_turn(&mut self) {
        self.finish_prepared(true);
        self.wake.clear();
    }

    pub(super) fn pause(&mut self) {
        self.finish_prepared(true);
    }

    pub(super) fn shutdown(&mut self) {
        self.finish_prepared(false);
        let (lock, condvar) = &*self.shared;
        {
            let mut guard = lock.lock().unwrap_or_else(|err| err.into_inner());
            *guard = PollRequest::Shutdown;
            condvar.notify_one();
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for GlibPoller {
    fn drop(&mut self) {
        self.shutdown();
    }
}
