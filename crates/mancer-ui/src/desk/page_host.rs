//! Present one WPE WebKit page on a `wl_surface` the desk already owns.
//!
//! WPE exports an EGL image. This module binds that image and swaps it onto a
//! `wl_egl_window` for GPUI's subsurface. The pixels are not copied into an `img`.

use std::cell::Cell;
use std::ffi::{CStr, CString, c_char, c_void};
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU8, Ordering};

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
const AXIS_MOTION: u32 = 1;
const ACTIVITY_VISIBLE: u32 = 1 << 0;
const ACTIVITY_FOCUSED: u32 = 1 << 1;
const ACTIVITY_IN_WINDOW: u32 = 1 << 2;

const VERTEX_SHADER: &CStr = c"precision highp float; attribute vec2 a_pos; attribute vec2 a_uv; varying vec2 v_uv; void main() { v_uv = a_uv; gl_Position = vec4(a_pos, 0.0, 1.0); }";
const FRAGMENT_SHADER: &CStr = c"precision highp float; varying vec2 v_uv; uniform sampler2D u_tex; void main() { gl_FragColor = texture2D(u_tex, v_uv); }";

/// Bottom of the quad uses v = 1. WPE images are top-down and GL samples bottom-up.
const QUAD: [f32; 16] = [
    -1.0, -1.0, 0.0, 1.0, 1.0, -1.0, 1.0, 1.0, -1.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0, 0.0,
];

/// Reports the CSS cursor under the pointer. This WebKit build drops that event.
const CURSOR_SCRIPT: &CStr = c"(function(){var last='';function send(name){if(!name||name===last)return;last=name;try{window.webkit.messageHandlers.mancer_cursor.postMessage(name);}catch(e){}}function nameOf(event){var path=event.composedPath?event.composedPath():[];var el=path.length?path[0]:event.target;while(el&&el.nodeType===1){var view=el.ownerDocument&&el.ownerDocument.defaultView;if(!view)break;var cursor=view.getComputedStyle(el).cursor||'auto';if(cursor!=='auto'){var cut=cursor.indexOf(',');return (cut<0?cursor:cursor.slice(0,cut)).trim();}var root=el.getRootNode&&el.getRootNode();el=el.parentElement||(root&&root.host)||null;}return 'default';}function onEvent(event){send(nameOf(event));}addEventListener('mousemove',onEvent,true);addEventListener('mouseover',onEvent,true);}());";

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

#[repr(C)]
struct PointerEvent {
    kind: u32,
    time: u32,
    x: i32,
    y: i32,
    button: u32,
    state: u32,
    modifiers: u32,
}

#[repr(C)]
struct KeyEvent {
    time: u32,
    key_code: u32,
    hardware_key_code: u32,
    pressed: bool,
    modifiers: u32,
}

#[repr(C)]
struct AxisEvent {
    kind: u32,
    time: u32,
    x: i32,
    y: i32,
    axis: u32,
    value: i32,
    modifiers: u32,
}

struct HostInner {
    client: EglClient,
    exportable: AtomicPtr<c_void>,
    pending: AtomicPtr<c_void>,
    /// The image on the GPU. Released on the next present, not in this one.
    displayed: AtomicPtr<c_void>,
    shutting_down: AtomicBool,
    view: *mut c_void,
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
    shown: bool,
    /// True after WebKit owns the exportable destroy notify.
    handed_off: bool,
    cursor: AtomicU8,
    cursor_dirty: AtomicBool,
    /// Pumps to wait before sending the device scale again.
    scale_wait: Cell<u8>,
}

/// One page bound to one composition surface.
pub(super) struct PageHost {
    inner: Box<HostInner>,
}

impl PageHost {
    /// Open `url` on `surface`. `display` is the GPUI `wl_display`.
    ///
    /// Both pointers must stay valid until this value is dropped.
    pub(super) fn open(
        display: *mut c_void,
        surface: *mut c_void,
        logical: (u32, u32),
        device: (i32, i32),
        scale: f32,
        url: &str,
    ) -> Result<Self, String> {
        if display.is_null() || surface.is_null() || logical.0 == 0 || logical.1 == 0 {
            return Err("The window cannot host a page.".into());
        }
        if !page_helpers_ready() {
            return Err("The page engine is not installed.".into());
        }
        prepare_runtime()?;
        let mut inner = Box::new(HostInner::empty());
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
        inner.open_view(url)?;
        // The web process resets the size when it starts, and it drops a scale
        // sent before that. Send both after the view exists.
        inner.apply_geometry();
        inner.set_shown(true);
        Ok(Self { inner })
    }

    pub(super) fn resize(&mut self, logical: (u32, u32), device: (i32, i32), scale: f32) {
        if logical.0 == 0 || logical.1 == 0 || device.0 <= 0 || device.1 <= 0 {
            return;
        }
        let same = self.inner.logical == logical
            && self.inner.device == device
            && self.inner.scale == scale;
        if same {
            return;
        }
        self.inner.logical = logical;
        self.inner.device = device;
        self.inner.scale = scale;
        self.inner.scale_wait.set(0);
        self.inner.apply_geometry();
    }

    pub(super) fn cursor(&self) -> PageCursor {
        PageCursor::from_tag(self.inner.cursor.load(Ordering::Acquire))
    }

    /// True once, after the page asks for a different pointer.
    pub(super) fn cursor_changed(&self) -> bool {
        self.inner.cursor_dirty.swap(false, Ordering::AcqRel)
    }

    pub(super) fn clear_cursor(&self) {
        let previous = self
            .inner
            .cursor
            .swap(PageCursor::Arrow as u8, Ordering::AcqRel);
        if previous != PageCursor::Arrow as u8 {
            self.inner.cursor_dirty.store(true, Ordering::Release);
        }
    }

    pub(super) fn pump(&self) {
        unsafe {
            // SAFETY: one non-blocking glib turn on the GPUI thread. WebKit
            // created this context on that thread.
            g_main_context_iteration(ptr::null_mut(), 0);
        }
        let image = self.inner.pending.swap(ptr::null_mut(), Ordering::AcqRel);
        if !image.is_null() {
            self.inner.present(image);
        }
    }

    pub(super) fn set_shown(&mut self, shown: bool) {
        self.inner.set_shown(shown);
    }

    pub(super) fn load(&self, url: &str) {
        self.inner.load(url);
    }

    pub(super) fn go_back(&self) {
        self.inner.view_call(webkit_web_view_go_back);
    }

    pub(super) fn go_forward(&self) {
        self.inner.view_call(webkit_web_view_go_forward);
    }

    pub(super) fn reload(&self) {
        self.inner.view_call(webkit_web_view_reload);
    }

    pub(super) fn pointer(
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
            time: 0,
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

    pub(super) fn key(&self, keysym: u32, pressed: bool, modifiers: u32) {
        if self.inner.backend.is_null() {
            return;
        }
        let event = KeyEvent {
            time: 0,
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

    pub(super) fn scroll(&self, x: i32, y: i32, axis: u32, value: i32, modifiers: u32) {
        if self.inner.backend.is_null() || value == 0 {
            return;
        }
        let (x, y) = device_px(x, y, self.inner.scale);
        let event = AxisEvent {
            kind: AXIS_MOTION,
            time: 0,
            x,
            y,
            axis,
            value,
            modifiers,
        };
        unsafe {
            // SAFETY: `backend` belongs to the exportable, which outlives this call.
            wpe_view_backend_dispatch_axis_event(self.inner.backend, &event);
        }
    }
}

impl Drop for HostInner {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl HostInner {
    fn empty() -> Self {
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
            shown: false,
            handed_off: false,
            cursor: AtomicU8::new(PageCursor::Arrow as u8),
            cursor_dirty: AtomicBool::new(false),
            scale_wait: Cell::new(0),
        }
    }

    fn connect_egl(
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

    fn init_fdo(&self) -> Result<(), String> {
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

    fn make_program(&mut self) -> Result<(), String> {
        let program = link_program()?;
        self.program = program;
        let mut texture = 0;
        let mut buffer = 0;
        unsafe {
            // SAFETY: a GLES context is current. The ids are written by the driver.
            glGenTextures(1, &mut texture);
            glBindTexture(GL_TEXTURE_2D, texture);
            // The blit is 1:1. A linear filter softens text.
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
            glGenBuffers(1, &mut buffer);
            glBindBuffer(GL_ARRAY_BUFFER, buffer);
            glBufferData(
                GL_ARRAY_BUFFER,
                std::mem::size_of_val(&QUAD) as isize,
                QUAD.as_ptr().cast(),
                GL_STATIC_DRAW,
            );
            let pos = glGetAttribLocation(program, c"a_pos".as_ptr());
            let uv = glGetAttribLocation(program, c"a_uv".as_ptr());
            if pos < 0 || uv < 0 {
                return Err("The page surface failed to start.".into());
            }
            let stride = 4 * std::mem::size_of::<f32>() as i32;
            glEnableVertexAttribArray(pos as u32);
            glEnableVertexAttribArray(uv as u32);
            glVertexAttribPointer(pos as u32, 2, GL_FLOAT, 0, stride, ptr::null());
            glVertexAttribPointer(
                uv as u32,
                2,
                GL_FLOAT,
                0,
                stride,
                (2 * std::mem::size_of::<f32>()) as *const c_void,
            );
        }
        self.texture = texture;
        self.buffer = buffer;
        Ok(())
    }

    fn open_view(&mut self, url: &str) -> Result<(), String> {
        let (data_dir, cache_dir) = browser_dirs()?;
        let data = c_path(&data_dir)?;
        let cache = c_path(&cache_dir)?;
        let manager = unsafe {
            // SAFETY: both paths are nul-terminated and live for this call.
            mancer_page_data_manager(data.as_ptr(), cache.as_ptr())
        };
        if manager.is_null() {
            return Err("The page data directory could not be created.".into());
        }
        let context = unsafe { webkit_web_context_new_with_website_data_manager(manager) };
        unsafe { g_object_unref(manager.cast()) };
        if context.is_null() {
            return Err("The page surface failed to start.".into());
        }
        let lib_dir = c_path(Path::new(env!("MANCER_WPE_LIBDIR")))?;
        unsafe {
            // SAFETY: the context is a new WebKit context. The sandbox stays on.
            // The library directory is bind-mounted read-only so the web process
            // can load WPE without receiving the daemon socket.
            webkit_web_context_set_sandbox_enabled(context, 1);
            webkit_web_context_add_path_to_sandbox(context, lib_dir.as_ptr(), 1);
        }
        let exportable = self.exportable.load(Ordering::Acquire);
        let backend = unsafe {
            // SAFETY: WebKit takes the backend. The destroy notify frees the exportable.
            webkit_web_view_backend_new(self.backend, Some(destroy_exportable), exportable)
        };
        if backend.is_null() {
            unsafe { g_object_unref(context.cast()) };
            return Err("The page surface failed to start.".into());
        }
        self.handed_off = true;
        let view = unsafe { webkit_web_view_new_with_context(backend, context) };
        unsafe { g_object_unref(context.cast()) };
        if view.is_null() {
            return Err("The page surface failed to start.".into());
        }
        self.view = view;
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
        }
        self.install_cursor();
        self.load(url);
        Ok(())
    }

    fn install_cursor(&self) {
        let manager = unsafe { webkit_web_view_get_user_content_manager(self.view) };
        if manager.is_null() {
            return;
        }
        let data = self as *const HostInner as *mut c_void;
        unsafe {
            // SAFETY: the handler name matches the script. `data` is this host.
            // The callback only stores a cursor id. It does not follow page text.
            webkit_user_content_manager_register_script_message_handler(
                manager,
                c"mancer_cursor".as_ptr(),
            );
            g_signal_connect_data(
                manager,
                c"script-message-received::mancer_cursor".as_ptr(),
                Some(std::mem::transmute::<
                    unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void),
                    unsafe extern "C" fn(),
                >(on_cursor)),
                data,
                None,
                0,
            );
            let script =
                webkit_user_script_new(CURSOR_SCRIPT.as_ptr(), 0, 0, ptr::null(), ptr::null());
            if !script.is_null() {
                webkit_user_content_manager_add_script(manager, script);
                webkit_user_script_unref(script);
            }
        }
    }

    fn apply_geometry(&self) {
        if self.egl_window.is_null() || self.backend.is_null() {
            return;
        }
        unsafe {
            // SAFETY: the window and backend were created for this host and are still alive.
            wl_egl_window_resize(self.egl_window, self.device.0, self.device.1, 0, 0);
            wpe_view_backend_dispatch_set_size(self.backend, self.logical.0, self.logical.1);
            wpe_view_backend_dispatch_set_device_scale_factor(self.backend, self.scale);
        }
    }

    /// A frame smaller than `logical * scale` was painted at scale 1 and then stretched.
    fn note_frame_size(&self, width: u32, height: u32) {
        if !frame_is_soft(width, height, self.logical, self.scale) {
            self.scale_wait.set(0);
            return;
        }
        let wait = self.scale_wait.get();
        if wait > 0 {
            self.scale_wait.set(wait - 1);
            return;
        }
        // The web process can reset the size after it starts. Send the scale
        // again, then wait, so a soft frame does not resize the page every pump.
        self.scale_wait.set(20);
        self.apply_geometry();
    }

    fn set_shown(&mut self, shown: bool) {
        if self.backend.is_null() || self.shown == shown {
            return;
        }
        self.shown = shown;
        let flags = ACTIVITY_VISIBLE | ACTIVITY_FOCUSED | ACTIVITY_IN_WINDOW;
        unsafe {
            // SAFETY: `backend` is alive. The flags are the WPE activity bits.
            if shown {
                wpe_view_backend_add_activity_state(self.backend, flags);
            } else {
                wpe_view_backend_remove_activity_state(
                    self.backend,
                    ACTIVITY_VISIBLE | ACTIVITY_FOCUSED,
                );
            }
        }
    }

    fn load(&self, url: &str) {
        if self.view.is_null() {
            return;
        }
        let Ok(url) = CString::new(url) else {
            return;
        };
        unsafe {
            // SAFETY: `view` is the WebKit view. `url` is nul-terminated.
            webkit_web_view_load_uri(self.view, url.as_ptr());
        }
    }

    fn view_call(&self, call: unsafe extern "C" fn(*mut c_void)) {
        if self.view.is_null() {
            return;
        }
        unsafe {
            // SAFETY: `view` is the WebKit view. `call` is a view method that only needs that pointer.
            call(self.view);
        }
    }

    fn present(&self, image: *mut c_void) {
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
            glViewport(0, 0, self.device.0, self.device.1);
            glUseProgram(self.program);
            glBindTexture(GL_TEXTURE_2D, self.texture);
            target(GL_TEXTURE_2D, egl_image);
            // The image bind can restore a linear filter. Set nearest after it.
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAX_LEVEL, 0);
            glBindBuffer(GL_ARRAY_BUFFER, self.buffer);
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

    fn release(&self, image: *mut c_void) {
        let exportable = self.exportable.load(Ordering::Acquire);
        if exportable.is_null() || image.is_null() {
            return;
        }
        unsafe {
            // SAFETY: `image` was delivered by this exportable and has not been released yet.
            wpe_view_backend_exportable_fdo_egl_dispatch_release_exported_image(exportable, image);
        }
    }

    fn frame_complete(&self) {
        let exportable = self.exportable.load(Ordering::Acquire);
        if exportable.is_null() {
            return;
        }
        unsafe {
            // SAFETY: `exportable` is alive. This tells WPE the last frame was shown.
            wpe_view_backend_exportable_fdo_dispatch_frame_complete(exportable);
        }
    }

    fn shutdown(&mut self) {
        self.shutting_down.store(true, Ordering::SeqCst);
        let pending = self.pending.swap(ptr::null_mut(), Ordering::AcqRel);
        if !pending.is_null() {
            self.release(pending);
        }
        let displayed = self.displayed.swap(ptr::null_mut(), Ordering::AcqRel);
        if !displayed.is_null() {
            self.release(displayed);
        }
        let view = self.view;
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

unsafe extern "C" fn on_exported_image(data: *mut c_void, image: *mut c_void) {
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

unsafe extern "C" fn destroy_exportable(data: *mut c_void) {
    if data.is_null() {
        return;
    }
    // SAFETY: WebKit calls this once with the exportable pointer passed at view creation.
    unsafe { wpe_view_backend_exportable_fdo_destroy(data) };
}

unsafe extern "C" fn on_decide(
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

unsafe extern "C" fn on_cursor(_manager: *mut c_void, result: *mut c_void, data: *mut c_void) {
    if data.is_null() || result.is_null() {
        return;
    }
    let host = unsafe { &*(data as *const HostInner) };
    if host.shutting_down.load(Ordering::Acquire) {
        return;
    }
    let value = unsafe { webkit_javascript_result_get_js_value(result) };
    if value.is_null() {
        return;
    }
    let text = unsafe { jsc_value_to_string(value) };
    if text.is_null() {
        return;
    }
    let bytes = unsafe { CStr::from_ptr(text) }.to_bytes();
    let cursor = page_cursor(bytes);
    let previous = host.cursor.swap(cursor as u8, Ordering::AcqRel);
    if previous != cursor as u8 {
        host.cursor_dirty.store(true, Ordering::Release);
    }
    unsafe { g_free(text.cast()) };
}

unsafe fn navigation_uri(decision: *mut c_void) -> String {
    // SAFETY: `decision` is a navigation policy decision for types 0 and 1.
    let action = unsafe { webkit_navigation_policy_decision_get_navigation_action(decision) };
    if action.is_null() {
        return String::new();
    }
    let request = unsafe { webkit_navigation_action_get_request(action) };
    if request.is_null() {
        return String::new();
    }
    let uri = unsafe { webkit_uri_request_get_uri(request) };
    if uri.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(uri).to_string_lossy().into_owned() }
}

const SYSTEM_HELPER_DIR: &str = "/usr/lib/x86_64-linux-gnu/wpe-webkit-1.1";

fn page_helpers_ready() -> bool {
    let dir = Path::new(SYSTEM_HELPER_DIR);
    dir.join("WPENetworkProcess").is_file() && dir.join("WPEWebProcess").is_file()
}

/// Make the WPE helper binaries visible at the path compiled into this WebKit.
///
/// The Debian build looks only at `/usr/lib/x86_64-linux-gnu/wpe-webkit-1.1`.
/// A missing file there makes WebKit abort the desk. WebKit then starts the
/// helper inside its own sandbox, which hides `/run`. Symlinks into the
/// runtime directory make `exec` fail, so each library is a file mount under
/// `/usr`. The mount needs `CAP_SYS_ADMIN` for this process only. The
/// capability is dropped before the desk starts.
pub(crate) fn expose_page_helpers() {
    if std::env::var_os("MANCER_WPE_SETUP").is_some() {
        let mounted = mount_page_helpers();
        drop_process_caps();
        unsafe {
            // SAFETY: one thread is running, and GPUI has not started.
            // Clearing the flag stops a later exec from mounting again.
            std::env::remove_var("MANCER_WPE_SETUP");
        }
        if let Err(error) = mounted {
            eprintln!("mancer: {error}");
        }
        return;
    }
    if page_helpers_ready() {
        return;
    }
    let lib_dir = PathBuf::from(env!("MANCER_WPE_LIBDIR"));
    if !lib_dir.join("wpe-webkit-1.1/WPENetworkProcess").is_file() {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    // `/usr/bin/bwrap` avoids a different `bwrap` earlier on `PATH`.
    let mut command = std::process::Command::new("/usr/bin/bwrap");
    command
        .arg("--dev-bind")
        .arg("/")
        .arg("/")
        .arg("--cap-add")
        .arg("CAP_SYS_ADMIN")
        .arg("--setenv")
        .arg("MANCER_WPE_SETUP")
        .arg("1")
        .arg(exe);
    for arg in std::env::args_os().skip(1) {
        command.arg(arg);
    }
    use std::os::unix::process::CommandExt as _;
    let error = command.exec();
    eprintln!("mancer: the page helpers could not be mounted: {error}");
}

const MS_BIND: u64 = 4096;
const MS_REC: u64 = 16384;
const SYS_CAPSET: i64 = 126;
const CAP_VERSION_3: u32 = 0x2008_0522;

fn mount_page_helpers() -> Result<(), String> {
    let lib_dir = PathBuf::from(env!("MANCER_WPE_LIBDIR"));
    let merged = helper_mount_base()?;
    let system = Path::new("/usr/lib/x86_64-linux-gnu");
    for entry in std::fs::read_dir(system).map_err(|_| mount_failed())? {
        let entry = entry.map_err(|_| mount_failed())?;
        mirror_library(&entry.path(), &merged.join(entry.file_name()))?;
    }
    mount_dir(
        &lib_dir.join("wpe-webkit-1.1"),
        &merged.join("wpe-webkit-1.1"),
    )?;
    for entry in std::fs::read_dir(&lib_dir).map_err(|_| mount_failed())? {
        let entry = entry.map_err(|_| mount_failed())?;
        if entry.file_name() == "wpe-webkit-1.1" {
            continue;
        }
        let dest = merged.join(entry.file_name());
        if dest.symlink_metadata().is_ok() {
            continue;
        }
        let src = entry.path();
        if src.is_dir() {
            continue;
        }
        let real = std::fs::canonicalize(&src).unwrap_or(src);
        mount_file(&real, &dest)?;
    }
    // Cover the system directory only after every mount point exists.
    mount_dir(&merged, system)
}

fn helper_mount_base() -> Result<PathBuf, String> {
    let root = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    let base = root.join("mancer-wpe");
    if base.exists() {
        let _ = std::fs::remove_dir_all(&base);
    }
    let merged = if base.exists() {
        root.join(format!("mancer-wpe-{}", std::process::id()))
    } else {
        base
    };
    std::fs::create_dir_all(&merged).map_err(|_| mount_failed())?;
    Ok(merged)
}

fn mirror_library(src: &Path, dest: &Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(src).map_err(|_| mount_failed())?;
    if meta.file_type().is_symlink() {
        let target = std::fs::read_link(src).map_err(|_| mount_failed())?;
        if link_stays_in_dir(&target) {
            return std::os::unix::fs::symlink(&target, dest).map_err(|_| mount_failed());
        }
        match std::fs::canonicalize(src) {
            Ok(real) if real.is_dir() => mount_dir(&real, dest),
            Ok(real) => mount_file(&real, dest),
            Err(_) => std::os::unix::fs::symlink(&target, dest).map_err(|_| mount_failed()),
        }
    } else if meta.is_dir() {
        mount_dir(src, dest)
    } else {
        mount_file(src, dest)
    }
}

/// WebKit stores the pointer in CSS pixels. The event arrives in device pixels.
fn device_px(x: i32, y: i32, scale: f32) -> (i32, i32) {
    if x < 0 || y < 0 {
        return (-1, -1);
    }
    (
        (x as f32 * scale).round() as i32,
        (y as f32 * scale).round() as i32,
    )
}

/// The web process painted the logical size. The display then scales that bitmap.
fn frame_is_soft(width: u32, height: u32, logical: (u32, u32), scale: f32) -> bool {
    if scale <= 1.0 || logical.0 == 0 || logical.1 == 0 {
        return false;
    }
    let expected_w = (logical.0 as f32 * scale).round() as u32;
    let expected_h = (logical.1 as f32 * scale).round() as u32;
    width + 1 < expected_w || height + 1 < expected_h
}

fn page_cursor(name: &[u8]) -> PageCursor {
    if name.len() > 32 {
        return PageCursor::Arrow;
    }
    match name {
        b"pointer" | b"hand" => PageCursor::Hand,
        b"text" => PageCursor::Text,
        b"crosshair" => PageCursor::Crosshair,
        b"grab" => PageCursor::OpenHand,
        b"grabbing" => PageCursor::ClosedHand,
        b"col-resize" => PageCursor::ResizeColumn,
        b"row-resize" => PageCursor::ResizeRow,
        b"ew-resize" | b"e-resize" | b"w-resize" => PageCursor::ResizeLeftRight,
        b"ns-resize" | b"n-resize" | b"s-resize" => PageCursor::ResizeUpDown,
        b"nesw-resize" => PageCursor::ResizeUpLeftDownRight,
        b"nwse-resize" => PageCursor::ResizeUpRightDownLeft,
        b"not-allowed" | b"no-drop" => PageCursor::NotAllowed,
        b"alias" => PageCursor::Alias,
        b"copy" => PageCursor::Copy,
        b"context-menu" => PageCursor::Menu,
        b"vertical-text" => PageCursor::VerticalText,
        b"move" | b"all-scroll" => PageCursor::ClosedHand,
        _ => PageCursor::Arrow,
    }
}

impl PageCursor {
    fn from_tag(tag: u8) -> Self {
        match tag {
            1 => Self::Hand,
            2 => Self::Text,
            3 => Self::Crosshair,
            4 => Self::OpenHand,
            5 => Self::ClosedHand,
            6 => Self::ResizeColumn,
            7 => Self::ResizeRow,
            8 => Self::ResizeLeftRight,
            9 => Self::ResizeUpDown,
            10 => Self::ResizeUpLeftDownRight,
            11 => Self::ResizeUpRightDownLeft,
            12 => Self::NotAllowed,
            13 => Self::Alias,
            14 => Self::Copy,
            15 => Self::Menu,
            16 => Self::VerticalText,
            _ => Self::Arrow,
        }
    }
}

/// A library symlink whose target stays inside `/usr/lib/x86_64-linux-gnu`.
///
/// WebKit's sandbox bind-mounts that directory and hides `/run`. A relative
/// link still resolves. A link that leaves the directory does not.
fn link_stays_in_dir(target: &Path) -> bool {
    use std::path::Component;
    if target.is_absolute() {
        return false;
    }
    let mut depth = 0i32;
    for part in target.components() {
        match part {
            Component::Normal(_) => depth += 1,
            Component::CurDir => {}
            Component::ParentDir => {
                if depth == 0 {
                    return false;
                }
                depth -= 1;
            }
            Component::RootDir | Component::Prefix(_) => return false,
        }
    }
    true
}

fn mount_file(src: &Path, dest: &Path) -> Result<(), String> {
    std::fs::File::create(dest).map_err(|_| mount_failed())?;
    bind_mount(src, dest, false)
}

fn mount_dir(src: &Path, dest: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dest).map_err(|_| mount_failed())?;
    bind_mount(src, dest, true)
}

fn bind_mount(src: &Path, dest: &Path, recursive: bool) -> Result<(), String> {
    use std::os::unix::ffi::OsStrExt;
    let source = CString::new(src.as_os_str().as_bytes()).map_err(|_| mount_failed())?;
    let target = CString::new(dest.as_os_str().as_bytes()).map_err(|_| mount_failed())?;
    let flags = MS_BIND | if recursive { MS_REC } else { 0 };
    // SAFETY: both pointers are NUL-terminated paths. `flags` is a bind mount.
    // This runs once, in the private mount namespace, before GPUI starts.
    let rc = unsafe {
        mount(
            source.as_ptr(),
            target.as_ptr(),
            ptr::null(),
            flags,
            ptr::null(),
        )
    };
    if rc == 0 { Ok(()) } else { Err(mount_failed()) }
}

fn mount_failed() -> String {
    "The page library mount failed.".into()
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CapHeader {
    version: u32,
    pid: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CapData {
    effective: u32,
    permitted: u32,
    inheritable: u32,
}

fn drop_process_caps() {
    let header = CapHeader {
        version: CAP_VERSION_3,
        pid: 0,
    };
    let data = [CapData {
        effective: 0,
        permitted: 0,
        inheritable: 0,
    }; 2];
    unsafe {
        // SAFETY: version 3 is the kernel capability ABI. The two words clear
        // the effective, permitted, and inheritable sets for this process.
        // WebKit's sandbox rejects a process that still holds a capability.
        let _ = syscall(SYS_CAPSET, &header, data.as_ptr());
    }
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
mod tests {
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
}

fn prepare_runtime() -> Result<(), String> {
    let lib_dir = PathBuf::from(env!("MANCER_WPE_LIBDIR"));
    let backend = lib_dir.join("libWPEBackend-fdo-1.0.so.1");
    if !backend.is_file() && !lib_dir.join("libWPEBackend-fdo-1.0.so").is_file() {
        return Err("The page engine is not installed.".into());
    }
    let backend = if backend.is_file() {
        backend
    } else {
        lib_dir.join("libWPEBackend-fdo-1.0.so")
    };
    unsafe {
        // SAFETY: runs on the GPUI thread before WebKit spawns a process.
        // The values name libraries we ship. They are not page content.
        std::env::set_var("WPE_BACKEND_LIBRARY", &backend);
        let dir = lib_dir.to_string_lossy();
        match std::env::var("LD_LIBRARY_PATH") {
            Ok(old) if old.split(':').any(|part| part == dir) => {}
            Ok(old) => std::env::set_var("LD_LIBRARY_PATH", format!("{dir}:{old}")),
            Err(_) => std::env::set_var("LD_LIBRARY_PATH", dir.as_ref()),
        }
    }
    Ok(())
}

fn browser_dirs() -> Result<(PathBuf, PathBuf), String> {
    let base = if let Some(dir) = std::env::var_os("MANCER_HOME") {
        PathBuf::from(dir)
    } else if let Some(home) = std::env::var_os("HOME") {
        PathBuf::from(home).join(".mancer")
    } else {
        return Err("The page data directory could not be created.".into());
    };
    let data = base.join("browser");
    let cache = data.join("cache");
    private_dir(&data)?;
    private_dir(&cache)?;
    Ok((data, cache))
}

fn private_dir(dir: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
        if !dir.exists() {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)
                .map_err(|_| "The page data directory could not be created.".to_string())?;
        }
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
            .map_err(|_| "The page data directory could not be created.".to_string())?;
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(dir)
            .map_err(|_| "The page data directory could not be created.".to_string())?;
    }
    Ok(())
}

fn c_path(path: &Path) -> Result<CString, String> {
    CString::new(path.to_string_lossy().as_bytes())
        .map_err(|_| "The page data directory could not be created.".to_string())
}

fn platform_display_fn() -> Result<GetPlatformDisplay, String> {
    let symbol = unsafe { eglGetProcAddress(c"eglGetPlatformDisplay".as_ptr().cast()) };
    let symbol = if symbol.is_null() {
        unsafe { eglGetProcAddress(c"eglGetPlatformDisplayEXT".as_ptr().cast()) }
    } else {
        symbol
    };
    if symbol.is_null() {
        return Err("The page surface failed to start.".into());
    }
    Ok(unsafe {
        // SAFETY: the symbol is eglGetPlatformDisplay from libEGL.
        std::mem::transmute::<*mut c_void, GetPlatformDisplay>(symbol)
    })
}

fn choose_config(display: *mut c_void) -> Result<*mut c_void, String> {
    let attribs = [
        EGL_SURFACE_TYPE,
        EGL_WINDOW_BIT,
        EGL_RENDERABLE_TYPE,
        EGL_OPENGL_ES2_BIT,
        EGL_RED_SIZE,
        8,
        EGL_GREEN_SIZE,
        8,
        EGL_BLUE_SIZE,
        8,
        EGL_ALPHA_SIZE,
        8,
        EGL_NONE,
    ];
    let mut config = ptr::null_mut();
    let mut count = 0;
    let ok = unsafe {
        // SAFETY: `display` is initialized. `config` receives one EGLConfig.
        eglChooseConfig(display, attribs.as_ptr(), &mut config, 1, &mut count)
    };
    if ok == 0 || count == 0 || config.is_null() {
        return Err("The page surface failed to start.".into());
    }
    Ok(config)
}

fn link_program() -> Result<u32, String> {
    unsafe {
        // SAFETY: a GLES context is current. Shader sources are constant C strings.
        let vertex = compile_shader(GL_VERTEX_SHADER, VERTEX_SHADER)?;
        let fragment = compile_shader(GL_FRAGMENT_SHADER, FRAGMENT_SHADER)?;
        let program = glCreateProgram();
        glAttachShader(program, vertex);
        glAttachShader(program, fragment);
        glLinkProgram(program);
        glDeleteShader(vertex);
        glDeleteShader(fragment);
        let mut status = 0;
        glGetProgramiv(program, GL_LINK_STATUS, &mut status);
        if status == 0 {
            return Err("The page surface failed to start.".into());
        }
        Ok(program)
    }
}

unsafe fn compile_shader(kind: u32, source: &CStr) -> Result<u32, String> {
    // SAFETY: caller holds a current GLES context. `source` is nul-terminated.
    let shader = unsafe { glCreateShader(kind) };
    let text = source.as_ptr();
    unsafe {
        glShaderSource(shader, 1, &text, ptr::null());
        glCompileShader(shader);
    }
    let mut status = 0;
    unsafe { glGetShaderiv(shader, GL_COMPILE_STATUS, &mut status) };
    if status == 0 {
        return Err("The page surface failed to start.".into());
    }
    Ok(shader)
}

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
    fn wpe_view_backend_add_activity_state(backend: *mut c_void, flags: u32);
    fn wpe_view_backend_remove_activity_state(backend: *mut c_void, flags: u32);
    fn wpe_view_backend_dispatch_pointer_event(backend: *mut c_void, event: *const PointerEvent);
    fn wpe_view_backend_dispatch_keyboard_event(backend: *mut c_void, event: *const KeyEvent);
    fn wpe_view_backend_dispatch_axis_event(backend: *mut c_void, event: *const AxisEvent);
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
    fn webkit_navigation_policy_decision_get_navigation_action(
        decision: *mut c_void,
    ) -> *mut c_void;
    fn webkit_navigation_action_get_request(action: *mut c_void) -> *mut c_void;
    fn webkit_uri_request_get_uri(request: *mut c_void) -> *const c_char;
    fn webkit_policy_decision_use(decision: *mut c_void);
    fn webkit_policy_decision_ignore(decision: *mut c_void);
    fn g_object_unref(object: *mut c_void);
    fn g_signal_connect_data(
        instance: *mut c_void,
        signal: *const c_char,
        handler: Option<unsafe extern "C" fn()>,
        data: *mut c_void,
        destroy: Option<unsafe extern "C" fn(*mut c_void)>,
        flags: u32,
    ) -> u64;
    fn g_main_context_iteration(context: *mut c_void, may_block: i32) -> i32;
}
