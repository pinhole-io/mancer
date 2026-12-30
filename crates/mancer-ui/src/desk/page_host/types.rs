use super::*;

#[repr(C)]
pub(super) struct PointerEvent {
    pub(super) kind: u32,
    pub(super) time: u32,
    pub(super) x: i32,
    pub(super) y: i32,
    pub(super) button: u32,
    pub(super) state: u32,
    pub(super) modifiers: u32,
}

#[repr(C)]
pub(super) struct KeyEvent {
    pub(super) time: u32,
    pub(super) key_code: u32,
    pub(super) hardware_key_code: u32,
    pub(super) pressed: bool,
    pub(super) modifiers: u32,
}

#[repr(C)]
pub(super) struct AxisEvent {
    pub(super) kind: u32,
    pub(super) time: u32,
    pub(super) x: i32,
    pub(super) y: i32,
    pub(super) axis: u32,
    pub(super) value: i32,
    pub(super) modifiers: u32,
}

#[repr(C)]
pub(super) struct Axis2dEvent {
    pub(super) base: AxisEvent,
    pub(super) x_axis: f64,
    pub(super) y_axis: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct GPollFD {
    pub(super) fd: i32,
    pub(super) events: u16,
    pub(super) revents: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum PollArm {
    Wait,
    Yield,
}

#[derive(Default)]
pub(super) struct WakeState {
    pub(super) ready: bool,
    pub(super) waker: Option<Waker>,
}

/// Coalesces watcher-thread and input wakeups for one foreground driver task.
#[derive(Clone, Default)]
pub(in super::super) struct WakeSignal(pub(super) Arc<Mutex<WakeState>>);

impl WakeSignal {
    pub(in super::super) fn wake(&self) {
        let waker = {
            let mut state = self.0.lock().unwrap_or_else(|err| err.into_inner());
            state.ready = true;
            state.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    /// Drop a wake that the coming pump turn already answers.
    pub(super) fn clear(&self) {
        let mut state = self.0.lock().unwrap_or_else(|err| err.into_inner());
        state.ready = false;
    }

    pub(in super::super) fn wait(&self) -> WakeFuture {
        WakeFuture {
            signal: self.clone(),
        }
    }
}

pub(in super::super) struct WakeFuture {
    pub(super) signal: WakeSignal,
}

impl Future for WakeFuture {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<()> {
        let mut state = self.signal.0.lock().unwrap_or_else(|err| err.into_inner());
        if state.ready {
            state.ready = false;
            state.waker = None;
            Poll::Ready(())
        } else {
            state.waker = Some(cx.waker().clone());
            Poll::Pending
        }
    }
}

pub(super) enum PollRequest {
    Idle,
    Poll { fds: Vec<GPollFD>, timeout_ms: i32 },
    Polling,
    Done { fds: Vec<GPollFD> },
    Shutdown,
}

#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub(in super::super) struct NavSnapshot {
    pub(in super::super) uri: String,
    pub(in super::super) title: String,
    pub(in super::super) can_go_back: bool,
    pub(in super::super) can_go_forward: bool,
    pub(in super::super) record_visit: bool,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct CapHeader {
    pub(super) version: u32,
    pub(super) pid: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct CapData {
    pub(super) effective: u32,
    pub(super) permitted: u32,
    pub(super) inheritable: u32,
}
