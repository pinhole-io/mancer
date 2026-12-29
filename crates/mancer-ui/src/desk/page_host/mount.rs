use super::page_inspector::{CAP_VERSION_3, MS_BIND, MS_REC, SYS_CAPSET};
use super::program_cursor::{link_stays_in_dir, mount_dir};
use super::types::{CapData, CapHeader};
use super::*;

pub(super) fn helper_mount_base() -> Result<PathBuf, String> {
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

pub(super) fn mirror_library(src: &Path, dest: &Path) -> Result<(), String> {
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
pub(super) fn device_px(x: i32, y: i32, scale: f32) -> (i32, i32) {
    if x < 0 || y < 0 {
        return (-1, -1);
    }
    (
        (x as f32 * scale).round() as i32,
        (y as f32 * scale).round() as i32,
    )
}

/// The web process painted the logical size. The display then scales that bitmap.
pub(super) fn frame_is_soft(width: u32, height: u32, logical: (u32, u32), scale: f32) -> bool {
    if scale <= 1.0 || logical.0 == 0 || logical.1 == 0 {
        return false;
    }
    let expected_w = (logical.0 as f32 * scale).round() as u32;
    let expected_h = (logical.1 as f32 * scale).round() as u32;
    width + 1 < expected_w || height + 1 < expected_h
}

pub(super) fn mount_file(src: &Path, dest: &Path) -> Result<(), String> {
    std::fs::File::create(dest).map_err(|_| mount_failed())?;
    bind_mount(src, dest, false)
}

pub(super) fn bind_mount(src: &Path, dest: &Path, recursive: bool) -> Result<(), String> {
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

pub(super) fn mount_failed() -> String {
    "The page library mount failed.".into()
}

pub(super) fn drop_process_caps() {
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

/// Pre-initialize GIO's proxy resolver, VFS, and DNS resolver outside GObject's
/// `class_init_rec_mutex`.
///
/// With `WEBKIT_INSPECTOR_HTTP_SERVER` set, WPEWebKit starts its remote
/// inspector server from `WebKitWebsiteDataManager`'s `class_init` while
/// holding `class_init_rec_mutex`. That startup calls
/// `g_socket_client_connect_to_host_async` -> `g_proxy_resolver_get_default` ->
/// `libproxy`, which spawns `dconf worker` (`g_bus_get_sync` ->
/// `g_type_class_ref`, waiting on `class_init_rec_mutex`) while the main thread
/// calls `g_vfs_get_default` -> `g_bus_get_sync` (waiting on the `g_once` lock
/// held by `dconf worker`), causing an AB-BA deadlock.
pub(super) fn warm_gio_singletons() {
    static WARMED: Once = Once::new();
    WARMED.call_once(|| unsafe {
        // SAFETY: `g_proxy_resolver_get_default` and `g_vfs_get_default` return
        // transfer-none process singletons; `g_resolver_get_default` returns a
        // new reference that we release immediately.
        let _ = g_proxy_resolver_get_default();
        let _ = g_vfs_get_default();
        let resolver = g_resolver_get_default();
        if !resolver.is_null() {
            g_object_unref(resolver);
        }
    });
}
