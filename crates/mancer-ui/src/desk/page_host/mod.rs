//! Present one WPE WebKit page on a `wl_surface` the desk already owns.
//!
//! WPE exports an EGL image. This module binds that image and swaps it onto a
//! `wl_egl_window` for GPUI's subsurface. The pixels are not copied into an `img`.

use std::cell::{Cell, RefCell};
use std::ffi::{CStr, CString, c_char, c_void};
use std::future::Future;
use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::ptr;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex, Once, OnceLock};
use std::task::{Context as TaskContext, Poll, Waker};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

mod glib_poller;
mod mount;
mod page_inspector;
mod program_cursor;
mod pump;
mod shared;
mod types;
mod view;

use glib_poller::GlibPoller;
#[cfg(test)]
use mount::{device_px, frame_is_soft, warm_gio_singletons};
pub(crate) use page_inspector::expose_page_helpers;
pub(super) use page_inspector::{
    history_file_path, inspector_base_url, resolve_inspector_target_url,
};
#[cfg(test)]
use page_inspector::{page_cursor, parse_inspector_target_url};
#[cfg(test)]
use program_cursor::{link_stays_in_dir, timestamp_ms};
pub(super) use program_cursor::{refresh_rate_mhz, unicode_to_keysym};
pub(super) use pump::PageHost;
use types::{AxisEvent, GPollFD, KeyEvent, PointerEvent};
pub(super) use types::{NavSnapshot, PollArm, WakeSignal};

const EGL_NONE: i32 = 0x3038;
const EGL_WINDOW_BIT: i32 = 0x0004;
const EGL_RENDERABLE_TYPE: i32 = 0x3040;
const EGL_OPENGL_ES2_BIT: i32 = 0x0004;
const EGL_RED_SIZE: i32 = 0x3024;
const EGL_GREEN_SIZE: i32 = 0x3023;
const EGL_BLUE_SIZE: i32 = 0x3022;
const EGL_ALPHA_SIZE: i32 = 0x3021;
const EGL_SURFACE_TYPE: i32 = 0x3033;
const EGL_OPENGL_ES_API: u32 = 0x30A0;
const EGL_CONTEXT_CLIENT_VERSION: i32 = 0x3098;
const EGL_PLATFORM_WAYLAND_KHR: u32 = 0x31D8;
const EGL_DRAW: i32 = 0x3059;

const GL_FLOAT: u32 = 0x1406;
const GL_TEXTURE_2D: u32 = 0x0DE1;
const GL_TEXTURE_MIN_FILTER: u32 = 0x2801;
const GL_TEXTURE_MAG_FILTER: u32 = 0x2800;
const GL_NEAREST: i32 = 0x2600;
const GL_CLAMP_TO_EDGE: i32 = 0x812F;
const GL_TEXTURE_WRAP_S: u32 = 0x2802;
const GL_TEXTURE_WRAP_T: u32 = 0x2803;
const GL_TEXTURE_MAX_LEVEL: u32 = 0x813D;
const GL_TRIANGLE_STRIP: u32 = 0x0005;
const GL_ARRAY_BUFFER: u32 = 0x8892;
const GL_STATIC_DRAW: u32 = 0x88E4;
const GL_VERTEX_SHADER: u32 = 0x8B31;
const GL_FRAGMENT_SHADER: u32 = 0x8B30;
const GL_COMPILE_STATUS: u32 = 0x8B81;
const GL_LINK_STATUS: u32 = 0x8B82;

const POINTER_MOTION: u32 = 1;
const POINTER_BUTTON: u32 = 2;
const AXIS_MOTION_SMOOTH: u32 = 2;
const AXIS_MASK_2D: u32 = 1 << 16;
const ACTIVITY_VISIBLE: u32 = 1 << 0;
const ACTIVITY_FOCUSED: u32 = 1 << 1;
const ACTIVITY_IN_WINDOW: u32 = 1 << 2;
const G_SIGNAL_MATCH_DATA: u32 = 1 << 4;
const WEBKIT_LOAD_COMMITTED: i32 = 2;
const WEBKIT_LOAD_FINISHED: i32 = 3;
const MAX_GLIB_TURNS: usize = 32;
const MAX_POST_PRESENT_TURNS: usize = 8;
const DEFAULT_REFRESH_MHZ: u32 = 60_000;

const VERTEX_SHADER: &CStr = c"precision highp float; attribute vec2 a_pos; attribute vec2 a_uv; varying vec2 v_uv; void main() { v_uv = a_uv; gl_Position = vec4(a_pos, 0.0, 1.0); }";
const FRAGMENT_SHADER: &CStr = c"precision highp float; varying vec2 v_uv; uniform sampler2D u_tex; void main() { gl_FragColor = texture2D(u_tex, v_uv); }";

/// Bottom of the quad uses v = 1. WPE images are top-down and GL samples bottom-up.
const QUAD: [f32; 16] = [
    -1.0, -1.0, 0.0, 1.0, 1.0, -1.0, 1.0, 1.0, -1.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0, 0.0,
];

/// Reports the CSS cursor under the pointer. This WebKit build drops that event.
///
/// Uses passive listeners and `requestAnimationFrame` coalescing so rapid
/// pointer moves do not force synchronous style recalculation per event.
const CURSOR_SCRIPT: &CStr = c"(function(){var last='';var target=null;var scheduled=false;function send(name){if(!name||name===last)return;last=name;try{window.webkit.messageHandlers.mancer_cursor.postMessage(name);}catch(e){}}function isTextInput(el){if(el.tagName==='TEXTAREA'||el.isContentEditable)return true;if(el.tagName!=='INPUT')return false;var t=(el.type||'text').toLowerCase();return t==='text'||t==='search'||t==='url'||t==='email'||t==='password'||t==='tel'||t==='number';}function resolve(event){var el=event.target;if(el&&el.shadowRoot&&event.composedPath){var path=event.composedPath();if(path.length)el=path[0];}while(el&&el.nodeType!==1)el=el.parentElement;return el;}function flush(){scheduled=false;var el=target;if(!el||!el.isConnected)return;var view=el.ownerDocument&&el.ownerDocument.defaultView;if(!view)return;var cursor=view.getComputedStyle(el).cursor||'auto';if(cursor==='auto'){send(isTextInput(el)?'text':'default');return;}var cut=cursor.indexOf(',');send((cut<0?cursor:cursor.slice(0,cut)).trim());}function onEvent(event){target=resolve(event);if(!scheduled){scheduled=true;requestAnimationFrame(flush);}}var opts={capture:true,passive:true};addEventListener('mousemove',onEvent,opts);addEventListener('mouseover',onEvent,opts);}());";

/// The cursor the page wants. The desk maps this onto its own pointer.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PageCursor {
    Arrow = 0,
    Hand = 1,
    Text = 2,
    Crosshair = 3,
    OpenHand = 4,
    ClosedHand = 5,
    ResizeColumn = 6,
    ResizeRow = 7,
    ResizeLeftRight = 8,
    ResizeUpDown = 9,
    ResizeUpLeftDownRight = 10,
    ResizeUpRightDownLeft = 11,
    NotAllowed = 12,
    Alias = 13,
    Copy = 14,
    Menu = 15,
    VerticalText = 16,
}

type ImageTarget = unsafe extern "C" fn(u32, *mut c_void);
type GetPlatformDisplay = unsafe extern "C" fn(u32, *mut c_void, *const i32) -> *mut c_void;

#[repr(C)]
struct EglClient {
    export_egl_image: Option<unsafe extern "C" fn(*mut c_void, *mut c_void)>,
    export_fdo_egl_image: Option<unsafe extern "C" fn(*mut c_void, *mut c_void)>,
    export_shm_buffer: Option<unsafe extern "C" fn(*mut c_void, *mut c_void)>,
    reserved0: Option<unsafe extern "C" fn()>,
    reserved1: Option<unsafe extern "C" fn()>,
}

thread_local! {
    static SHARED_POLLER: RefCell<Weak<RefCell<GlibPoller>>> = const { RefCell::new(Weak::new()) };
}

struct HostInner {
    client: EglClient,
    exportable: AtomicPtr<c_void>,
    pending: AtomicPtr<c_void>,
    /// The image on the GPU. Released on the next present, not in this one.
    displayed: AtomicPtr<c_void>,
    shutting_down: AtomicBool,
    view: *mut c_void,
    user_content_manager: *mut c_void,
    backend: *mut c_void,
    display: *mut c_void,
    context: *mut c_void,
    egl_surface: *mut c_void,
    egl_window: *mut c_void,
    image_target: Option<ImageTarget>,
    program: u32,
    texture: u32,
    buffer: u32,
    logical: (u32, u32),
    device: (i32, i32),
    scale: f32,
    refresh_mhz: u32,
    shown: bool,
    inspector_view: bool,
    /// True after WebKit owns the exportable destroy notify.
    handed_off: bool,
    cursor: AtomicU8,
    cursor_dirty: AtomicBool,
    nav: Mutex<NavSnapshot>,
    nav_dirty: AtomicBool,
    /// Pumps to wait before sending the device scale again.
    scale_wait: Cell<u8>,
    viewport_dirty: Cell<bool>,
    started_at: Instant,
    wake_signal: WakeSignal,
    poller: RefCell<Option<Rc<RefCell<GlibPoller>>>>,
}

unsafe extern "C" {
    fn mount(
        source: *const c_char,
        target: *const c_char,
        fstype: *const c_char,
        flags: u64,
        data: *const c_void,
    ) -> i32;
    fn syscall(number: i64, ...) -> i64;
}

#[cfg(test)]
mod tests;

unsafe extern "C" {
    fn mancer_page_data_manager(data: *const c_char, cache: *const c_char) -> *mut c_void;
    fn eglGetProcAddress(name: *const c_char) -> *mut c_void;
    fn eglInitialize(display: *mut c_void, major: *mut i32, minor: *mut i32) -> u32;
    fn eglBindAPI(api: u32) -> u32;
    fn eglChooseConfig(
        display: *mut c_void,
        attribs: *const i32,
        configs: *mut *mut c_void,
        count: i32,
        chosen: *mut i32,
    ) -> u32;
    fn eglCreateContext(
        display: *mut c_void,
        config: *mut c_void,
        share: *mut c_void,
        attribs: *const i32,
    ) -> *mut c_void;
    fn eglCreateWindowSurface(
        display: *mut c_void,
        config: *mut c_void,
        window: *mut c_void,
        attribs: *const i32,
    ) -> *mut c_void;
    fn eglMakeCurrent(
        display: *mut c_void,
        draw: *mut c_void,
        read: *mut c_void,
        context: *mut c_void,
    ) -> u32;
    fn eglGetCurrentContext() -> *mut c_void;
    fn eglGetCurrentSurface(readdraw: i32) -> *mut c_void;
    fn eglSwapBuffers(display: *mut c_void, surface: *mut c_void) -> u32;
    fn eglSwapInterval(display: *mut c_void, interval: i32) -> u32;
    fn eglDestroySurface(display: *mut c_void, surface: *mut c_void) -> u32;
    fn eglDestroyContext(display: *mut c_void, context: *mut c_void) -> u32;
    fn wl_egl_window_create(surface: *mut c_void, width: i32, height: i32) -> *mut c_void;
    fn wl_egl_window_resize(window: *mut c_void, width: i32, height: i32, dx: i32, dy: i32);
    fn wl_egl_window_destroy(window: *mut c_void);
    fn glCreateShader(kind: u32) -> u32;
    fn glShaderSource(shader: u32, count: i32, source: *const *const c_char, length: *const i32);
    fn glCompileShader(shader: u32);
    fn glGetShaderiv(shader: u32, pname: u32, value: *mut i32);
    fn glCreateProgram() -> u32;
    fn glAttachShader(program: u32, shader: u32);
    fn glLinkProgram(program: u32);
    fn glGetProgramiv(program: u32, pname: u32, value: *mut i32);
    fn glDeleteShader(shader: u32);
    fn glGenTextures(count: i32, textures: *mut u32);
    fn glBindTexture(target: u32, texture: u32);
    fn glTexParameteri(target: u32, pname: u32, value: i32);
    fn glGenBuffers(count: i32, buffers: *mut u32);
    fn glBindBuffer(target: u32, buffer: u32);
    fn glBufferData(target: u32, size: isize, data: *const c_void, usage: u32);
    fn glGetAttribLocation(program: u32, name: *const c_char) -> i32;
    fn glEnableVertexAttribArray(index: u32);
    fn glVertexAttribPointer(
        index: u32,
        size: i32,
        kind: u32,
        normalized: u8,
        stride: i32,
        pointer: *const c_void,
    );
    fn glUseProgram(program: u32);
    fn glViewport(x: i32, y: i32, width: i32, height: i32);
    fn glDrawArrays(mode: u32, first: i32, count: i32);
    fn wpe_fdo_initialize_for_egl_display(display: *mut c_void) -> bool;
    fn wpe_view_backend_exportable_fdo_egl_create(
        client: *const EglClient,
        data: *mut c_void,
        width: u32,
        height: u32,
    ) -> *mut c_void;
    fn wpe_view_backend_exportable_fdo_get_view_backend(exportable: *mut c_void) -> *mut c_void;
    fn wpe_view_backend_exportable_fdo_destroy(exportable: *mut c_void);
    fn wpe_view_backend_exportable_fdo_dispatch_frame_complete(exportable: *mut c_void);
    fn wpe_view_backend_exportable_fdo_egl_dispatch_release_exported_image(
        exportable: *mut c_void,
        image: *mut c_void,
    );
    fn wpe_fdo_egl_exported_image_get_egl_image(image: *mut c_void) -> *mut c_void;
    fn wpe_fdo_egl_exported_image_get_width(image: *mut c_void) -> u32;
    fn wpe_fdo_egl_exported_image_get_height(image: *mut c_void) -> u32;
    fn wpe_view_backend_dispatch_set_size(backend: *mut c_void, width: u32, height: u32);
    fn wpe_view_backend_dispatch_set_device_scale_factor(backend: *mut c_void, scale: f32);
    fn wpe_view_backend_set_target_refresh_rate(backend: *mut c_void, rate: u32);
    fn wpe_view_backend_add_activity_state(backend: *mut c_void, flags: u32);
    fn wpe_view_backend_remove_activity_state(backend: *mut c_void, flags: u32);
    fn wpe_view_backend_dispatch_pointer_event(backend: *mut c_void, event: *const PointerEvent);
    fn wpe_view_backend_dispatch_keyboard_event(backend: *mut c_void, event: *const KeyEvent);
    fn wpe_view_backend_dispatch_axis_event(backend: *mut c_void, event: *const AxisEvent);
    fn wpe_unicode_to_key_code(unicode: u32) -> u32;
    fn webkit_web_context_new_with_website_data_manager(manager: *mut c_void) -> *mut c_void;
    fn webkit_web_context_set_sandbox_enabled(context: *mut c_void, enabled: i32);
    fn webkit_web_context_add_path_to_sandbox(
        context: *mut c_void,
        path: *const c_char,
        read_only: i32,
    );
    fn webkit_web_view_backend_new(
        backend: *mut c_void,
        notify: Option<unsafe extern "C" fn(*mut c_void)>,
        data: *mut c_void,
    ) -> *mut c_void;
    fn webkit_web_view_new_with_context(backend: *mut c_void, context: *mut c_void) -> *mut c_void;
    fn webkit_web_view_get_settings(view: *mut c_void) -> *mut c_void;
    fn webkit_settings_set_enable_smooth_scrolling(settings: *mut c_void, enabled: i32);
    fn webkit_settings_set_enable_dns_prefetching(settings: *mut c_void, enabled: i32);
    fn webkit_settings_set_enable_page_cache(settings: *mut c_void, enabled: i32);
    fn webkit_settings_set_enable_developer_extras(settings: *mut c_void, enabled: i32);
    fn webkit_web_view_get_user_content_manager(view: *mut c_void) -> *mut c_void;
    fn webkit_user_content_manager_register_script_message_handler(
        manager: *mut c_void,
        name: *const c_char,
    ) -> i32;
    fn webkit_user_content_manager_add_script(manager: *mut c_void, script: *mut c_void);
    fn webkit_user_script_new(
        source: *const c_char,
        frames: i32,
        time: i32,
        allow_list: *const *const c_char,
        block_list: *const *const c_char,
    ) -> *mut c_void;
    fn webkit_user_script_unref(script: *mut c_void);
    fn webkit_javascript_result_get_js_value(result: *mut c_void) -> *mut c_void;
    fn jsc_value_to_string(value: *mut c_void) -> *mut c_char;
    fn g_free(memory: *mut c_void);
    fn webkit_web_view_load_uri(view: *mut c_void, uri: *const c_char);
    fn webkit_web_view_go_back(view: *mut c_void);
    fn webkit_web_view_go_forward(view: *mut c_void);
    fn webkit_web_view_reload(view: *mut c_void);
    fn webkit_web_view_get_uri(view: *mut c_void) -> *const c_char;
    fn webkit_web_view_get_title(view: *mut c_void) -> *const c_char;
    fn webkit_web_view_can_go_back(view: *mut c_void) -> i32;
    fn webkit_web_view_can_go_forward(view: *mut c_void) -> i32;
    fn webkit_web_view_is_loading(view: *mut c_void) -> i32;
    fn webkit_navigation_policy_decision_get_navigation_action(
        decision: *mut c_void,
    ) -> *mut c_void;
    fn webkit_navigation_action_get_request(action: *mut c_void) -> *mut c_void;
    fn webkit_uri_request_get_uri(request: *mut c_void) -> *const c_char;
    fn webkit_policy_decision_use(decision: *mut c_void);
    fn webkit_policy_decision_ignore(decision: *mut c_void);
    fn g_object_unref(object: *mut c_void);
    fn g_proxy_resolver_get_default() -> *mut c_void;
    fn g_vfs_get_default() -> *mut c_void;
    fn g_resolver_get_default() -> *mut c_void;
    fn g_signal_connect_data(
        instance: *mut c_void,
        signal: *const c_char,
        handler: Option<unsafe extern "C" fn()>,
        data: *mut c_void,
        destroy: Option<unsafe extern "C" fn(*mut c_void)>,
        flags: u32,
    ) -> u64;
    fn g_signal_handlers_disconnect_matched(
        instance: *mut c_void,
        mask: u32,
        signal_id: u32,
        detail: u32,
        closure: *mut c_void,
        func: *mut c_void,
        data: *mut c_void,
    ) -> u32;
    fn g_main_context_default() -> *mut c_void;
    fn g_main_context_acquire(context: *mut c_void) -> i32;
    fn g_main_context_release(context: *mut c_void);
    fn g_main_context_prepare(context: *mut c_void, priority: *mut i32) -> i32;
    fn g_main_context_query(
        context: *mut c_void,
        max_priority: i32,
        timeout: *mut i32,
        fds: *mut GPollFD,
        n_fds: i32,
    ) -> i32;
    fn g_main_context_check(
        context: *mut c_void,
        max_priority: i32,
        fds: *const GPollFD,
        n_fds: i32,
    ) -> i32;
    fn g_main_context_dispatch(context: *mut c_void);
    fn g_main_context_wakeup(context: *mut c_void);
    fn g_main_context_iteration(context: *mut c_void, may_block: i32) -> i32;
    fn g_poll(fds: *mut GPollFD, nfds: u32, timeout: i32) -> i32;
}
