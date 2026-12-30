use super::link_stays_in_dir;
use std::path::Path;

#[test]
fn a_logical_frame_on_a_scaled_display_is_soft() {
    assert!(super::frame_is_soft(100, 50, (100, 50), 2.0));
    assert!(!super::frame_is_soft(200, 100, (100, 50), 2.0));
    assert!(!super::frame_is_soft(100, 50, (100, 50), 1.0));
}

#[test]
fn page_cursor_names_map_to_the_desk_pointer() {
    assert_eq!(super::page_cursor(b"pointer"), super::PageCursor::Hand);
    assert_eq!(super::page_cursor(b"text"), super::PageCursor::Text);
    assert_eq!(super::page_cursor(b"auto"), super::PageCursor::Arrow);
    assert_eq!(
        super::page_cursor(b"not-allowed"),
        super::PageCursor::NotAllowed
    );
    assert_eq!(super::page_cursor(&[b'x'; 40]), super::PageCursor::Arrow);
}

#[test]
fn pointer_coordinates_use_device_pixels() {
    assert_eq!(super::device_px(100, 40, 2.0), (200, 80));
    assert_eq!(super::device_px(40, 10, 1.0), (40, 10));
    assert_eq!(super::device_px(-1, 4, 2.0), (-1, -1));
}

#[test]
fn library_links_inside_the_directory_stay_links() {
    assert!(link_stays_in_dir(Path::new("libc.so.6")));
    assert!(link_stays_in_dir(Path::new("subdir/libfoo.so")));
    assert!(link_stays_in_dir(Path::new("foo/../libfoo.so")));
}

#[test]
fn library_links_that_leave_the_directory_are_not_links() {
    assert!(!link_stays_in_dir(Path::new("/usr/lib/libfoo.so")));
    assert!(!link_stays_in_dir(Path::new("../libfoo.so")));
    assert!(!link_stays_in_dir(Path::new("foo/../../libfoo.so")));
}

#[test]
fn refresh_rate_mhz_converts_display_intervals() {
    assert_eq!(super::refresh_rate_mhz(None), 60_000);
    assert_eq!(
        super::refresh_rate_mhz(Some(std::time::Duration::ZERO)),
        60_000
    );
    assert_eq!(
        super::refresh_rate_mhz(Some(std::time::Duration::from_micros(16_667))),
        59_999
    );
    assert_eq!(
        super::refresh_rate_mhz(Some(std::time::Duration::from_nanos(6_944_444))),
        144_000
    );
}

#[test]
fn timestamp_ms_is_nonzero_and_clamped() {
    assert_eq!(super::timestamp_ms(std::time::Duration::ZERO), 1);
    assert_eq!(
        super::timestamp_ms(std::time::Duration::from_millis(25)),
        26
    );
    assert_eq!(
        super::timestamp_ms(std::time::Duration::from_millis(u64::from(u32::MAX) + 50)),
        u32::MAX
    );
}

#[test]
fn wake_signal_coalesces_multiple_wakes_into_one_ready_poll() {
    use std::future::Future as _;
    use std::pin::Pin;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::task::{Context, Poll, Wake, Waker};

    struct CountWake(AtomicUsize);
    impl Wake for CountWake {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    let counter = Arc::new(CountWake(AtomicUsize::new(0)));
    let waker = Waker::from(Arc::clone(&counter));
    let mut cx = Context::from_waker(&waker);

    let signal = super::WakeSignal::default();
    let mut fut = signal.wait();
    assert_eq!(Pin::new(&mut fut).poll(&mut cx), Poll::Pending);

    signal.wake();
    signal.wake();
    assert_eq!(counter.0.load(Ordering::SeqCst), 1);
    assert_eq!(Pin::new(&mut fut).poll(&mut cx), Poll::Ready(()));
    assert_eq!(Pin::new(&mut fut).poll(&mut cx), Poll::Pending);
}

#[test]
fn parse_inspector_target_url_prefers_matching_page_url() {
    let html = concat!(
        r#"<div class="targeturl">https://example.com/</div>"#,
        r#"<input type="button" onclick="window.open('Main.html?ws=' + window.location.host + '/socket/1/2/WebPage', '_blank');">"#,
        r#"<div class="targeturl">https://youtube.com/</div>"#,
        r#"<input type="button" onclick="window.open('Main.html?ws=' + window.location.host + '/socket/1/5/WebPage', '_blank');">"#,
    );
    assert_eq!(
        super::parse_inspector_target_url(
            "http://127.0.0.1:43210",
            html,
            Some("https://youtube.com/")
        )
        .as_deref(),
        Some("http://127.0.0.1:43210/Main.html?ws=127.0.0.1:43210/socket/1/5/WebPage")
    );
    assert_eq!(
        super::parse_inspector_target_url(
            "http://127.0.0.1:43210",
            html,
            Some("https://other.invalid/")
        )
        .as_deref(),
        Some("http://127.0.0.1:43210/Main.html?ws=127.0.0.1:43210/socket/1/2/WebPage")
    );
    assert_eq!(
        super::parse_inspector_target_url("http://127.0.0.1:43210", "empty", None),
        None
    );
}

/// One thread at a time can own the default GLib context.
static GLIB_CONTEXT: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn glib_poller_wakes_and_shuts_down_while_worker_polls() {
    let _context = GLIB_CONTEXT.lock().unwrap_or_else(|err| err.into_inner());
    let mut poller = match super::GlibPoller::new() {
        Ok(poller) => poller,
        Err(err) => panic!("failed to start GlibPoller: {err}"),
    };
    let mut armed = false;
    for _ in 0..16 {
        if poller.arm_next(false) == super::PollArm::Wait {
            armed = true;
            break;
        }
        unsafe {
            super::g_main_context_iteration(std::ptr::null_mut(), 0);
        }
    }
    assert!(armed, "expected GlibPoller to enter Wait state");
    // Let poll_worker transition from Poll -> Polling inside g_poll.
    std::thread::sleep(std::time::Duration::from_millis(20));
    let started = std::time::Instant::now();
    poller.shutdown();
    assert!(
        started.elapsed() < std::time::Duration::from_secs(1),
        "GlibPoller::shutdown blocked while worker was polling"
    );
}

#[test]
fn cancelled_poll_does_not_wake_the_next_wait() {
    use std::future::Future as _;
    use std::pin::Pin;
    use std::task::{Context, Poll, Waker};

    let _context = GLIB_CONTEXT.lock().unwrap_or_else(|err| err.into_inner());
    let mut poller = match super::GlibPoller::new() {
        Ok(poller) => poller,
        Err(err) => panic!("failed to start GlibPoller: {err}"),
    };
    let mut armed = false;
    for _ in 0..16 {
        if poller.arm_next(false) == super::PollArm::Wait {
            armed = true;
            break;
        }
        unsafe {
            super::g_main_context_iteration(std::ptr::null_mut(), 0);
        }
    }
    assert!(armed, "expected GlibPoller to enter Wait state");

    // An outside wake ends the wait while the worker still polls.
    let signal = poller.wake_signal();
    let mut cx = Context::from_waker(Waker::noop());
    signal.wake();
    assert_eq!(Pin::new(&mut signal.wait()).poll(&mut cx), Poll::Ready(()));

    poller.begin_turn();
    // Give a late wake from the worker time to land.
    std::thread::sleep(std::time::Duration::from_millis(20));
    assert_eq!(
        Pin::new(&mut signal.wait()).poll(&mut cx),
        Poll::Pending,
        "the cancelled poll left a stale wake"
    );
}

#[test]
fn warm_gio_singletons_completes_without_deadlock() {
    let started = std::time::Instant::now();
    super::warm_gio_singletons();
    super::warm_gio_singletons();
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "warm_gio_singletons blocked"
    );
}
