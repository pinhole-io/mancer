use super::mount::{bind_mount, frame_is_soft, mount_failed};
use super::page_inspector::page_cursor;
use super::*;

impl HostInner {
    pub(super) fn make_program(&mut self) -> Result<(), String> {
        let program = link_program()?;
        self.program = program;
        let mut texture = 0;
        let mut buffer = 0;
        unsafe {
            // SAFETY: a GLES context is current. The ids are written by the driver.
            glUseProgram(program);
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

    pub(super) fn install_cursor(&mut self) {
        let manager = unsafe { webkit_web_view_get_user_content_manager(self.view) };
        if manager.is_null() {
            return;
        }
        self.user_content_manager = manager;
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

    pub(super) fn apply_geometry(&self) {
        if self.egl_window.is_null() || self.backend.is_null() {
            return;
        }
        self.viewport_dirty.set(true);
        unsafe {
            // SAFETY: the window and backend were created for this host and are still alive.
            wl_egl_window_resize(self.egl_window, self.device.0, self.device.1, 0, 0);
            wpe_view_backend_dispatch_set_size(self.backend, self.logical.0, self.logical.1);
            wpe_view_backend_dispatch_set_device_scale_factor(self.backend, self.scale);
        }
    }

    /// A frame smaller than `logical * scale` was painted at scale 1 and then stretched.
    pub(super) fn note_frame_size(&self, width: u32, height: u32) {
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

    pub(super) fn set_shown(&mut self, shown: bool) {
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

    pub(super) fn load(&self, url: &str) {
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
}

pub(super) unsafe extern "C" fn on_cursor(
    _manager: *mut c_void,
    result: *mut c_void,
    data: *mut c_void,
) {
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

pub(super) unsafe fn navigation_uri(decision: *mut c_void) -> String {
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

pub(in super::super) fn refresh_rate_mhz(interval: Option<Duration>) -> u32 {
    let Some(interval) = interval else {
        return DEFAULT_REFRESH_MHZ;
    };
    let secs = interval.as_secs_f64();
    if !secs.is_finite() || secs <= 0.0 {
        return DEFAULT_REFRESH_MHZ;
    }
    (1000.0 / secs).round().clamp(1_000.0, 1_000_000.0) as u32
}

pub(in super::super) fn unicode_to_keysym(codepoint: u32) -> u32 {
    unsafe {
        // SAFETY: pure conversion function in `libwpe-1.0`.
        wpe_unicode_to_key_code(codepoint)
    }
}

pub(super) fn timestamp_ms(elapsed: Duration) -> u32 {
    // WebKit treats `time == 0` as unset and substitutes its own clock.
    (elapsed.as_millis().min(u128::from(u32::MAX - 1)) as u32) + 1
}

pub(super) const SYSTEM_HELPER_DIR: &str = "/usr/lib/x86_64-linux-gnu/wpe-webkit-1.1";

/// A library symlink whose target stays inside `/usr/lib/x86_64-linux-gnu`.
///
/// WebKit's sandbox bind-mounts that directory and hides `/run`. A relative
/// link still resolves. A link that leaves the directory does not.
pub(super) fn link_stays_in_dir(target: &Path) -> bool {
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

pub(super) fn mount_dir(src: &Path, dest: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dest).map_err(|_| mount_failed())?;
    bind_mount(src, dest, true)
}

pub(super) fn private_dir(dir: &Path) -> Result<(), String> {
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

pub(super) fn c_path(path: &Path) -> Result<CString, String> {
    CString::new(path.to_string_lossy().as_bytes())
        .map_err(|_| "The page data directory could not be created.".to_string())
}

pub(super) fn platform_display_fn() -> Result<GetPlatformDisplay, String> {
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

pub(super) fn choose_config(display: *mut c_void) -> Result<*mut c_void, String> {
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

pub(super) fn link_program() -> Result<u32, String> {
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

pub(super) unsafe fn compile_shader(kind: u32, source: &CStr) -> Result<u32, String> {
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
