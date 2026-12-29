use super::mount::{
    drop_process_caps, helper_mount_base, mirror_library, mount_failed, mount_file,
    warm_gio_singletons,
};
use super::program_cursor::{SYSTEM_HELPER_DIR, mount_dir, private_dir};
use super::*;

pub(super) fn page_helpers_ready() -> bool {
    let dir = Path::new(SYSTEM_HELPER_DIR);
    dir.join("WPENetworkProcess").is_file() && dir.join("WPEWebProcess").is_file()
}

pub(super) fn inspector_resources_ready() -> bool {
    Path::new(SYSTEM_HELPER_DIR)
        .join("libWPEWebInspectorResources.so")
        .is_file()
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

pub(super) const MS_BIND: u64 = 4096;

pub(super) const MS_REC: u64 = 16384;

pub(super) const SYS_CAPSET: i64 = 126;

pub(super) const CAP_VERSION_3: u32 = 0x2008_0522;

pub(super) fn mount_page_helpers() -> Result<(), String> {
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

pub(super) fn page_cursor(name: &[u8]) -> PageCursor {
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
    pub(super) fn from_tag(tag: u8) -> Self {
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

pub(super) static INSPECTOR_BASE_URL: OnceLock<Option<String>> = OnceLock::new();

pub(super) fn ensure_inspector_server() -> Option<String> {
    INSPECTOR_BASE_URL
        .get_or_init(|| {
            if !inspector_resources_ready() {
                return None;
            }
            if let Ok(existing) = std::env::var("WEBKIT_INSPECTOR_HTTP_SERVER") {
                let trimmed = existing.trim();
                if !trimmed.is_empty() {
                    return Some(format!("http://{trimmed}"));
                }
            }
            let listener = TcpListener::bind("127.0.0.1:0").ok()?;
            let port = listener.local_addr().ok()?.port();
            drop(listener);
            let addr = format!("127.0.0.1:{port}");
            unsafe {
                // SAFETY: called on the GPUI thread before WebKit initializes its
                // remote inspector server (`InitializeWebKit2`).
                std::env::set_var("WEBKIT_INSPECTOR_HTTP_SERVER", &addr);
            }
            Some(format!("http://{addr}"))
        })
        .clone()
}

pub(in super::super) fn inspector_base_url() -> Option<String> {
    let _ = prepare_runtime();
    ensure_inspector_server()
}

pub(in super::super) fn resolve_inspector_target_url(
    base_url: &str,
    page_url: Option<&str>,
) -> String {
    let fallback = base_url.to_string();
    let Some(host) = base_url
        .strip_prefix("http://")
        .map(|rest| rest.trim_end_matches('/'))
    else {
        return fallback;
    };
    let Ok(addr) = host.parse::<std::net::SocketAddr>() else {
        return fallback;
    };
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(250)) else {
        return fallback;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(250)));
    let request = format!("GET / HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
    if stream.write_all(request.as_bytes()).is_err() {
        return fallback;
    }
    let mut bytes = Vec::with_capacity(4096);
    let mut chunk = [0u8; 2048];
    while bytes.len() < 65_536 {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(read) => bytes.extend_from_slice(&chunk[..read]),
        }
    }
    let html = String::from_utf8_lossy(&bytes);
    parse_inspector_target_url(base_url, &html, page_url).unwrap_or(fallback)
}

pub(super) fn parse_inspector_target_url(
    base_url: &str,
    html: &str,
    page_url: Option<&str>,
) -> Option<String> {
    let base = base_url.trim_end_matches('/');
    let host = base.strip_prefix("http://")?;
    let mut first_socket: Option<&str> = None;
    let mut matched_socket: Option<&str> = None;
    let mut search_from = 0usize;
    while let Some(rel) = html[search_from..].find("'/socket/") {
        let start = search_from + rel + 1;
        let Some(end_rel) = html[start..].find('\'') else {
            break;
        };
        let socket = &html[start..start + end_rel];
        if first_socket.is_none() {
            first_socket = Some(socket);
        }
        if let Some(target) = page_url
            && !target.is_empty()
            && let Some(prev) = html[..start].rsplit("class=\"targeturl\">").next()
            && let Some((row_url, _)) = prev.split_once("</div>")
            && row_url == target
        {
            matched_socket = Some(socket);
            break;
        }
        search_from = start + end_rel;
    }
    let socket = matched_socket.or(first_socket)?;
    let url = format!("{base}/Main.html?ws={host}{socket}");
    crate::session::safe_browser_url(&url)
}

pub(in super::super) fn history_file_path() -> Option<PathBuf> {
    browser_dirs()
        .ok()
        .map(|(data, _)| data.join("history.json"))
}

pub(super) fn prepare_runtime() -> Result<(), String> {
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
    warm_gio_singletons();
    let _ = ensure_inspector_server();
    Ok(())
}

pub(super) fn browser_dirs() -> Result<(PathBuf, PathBuf), String> {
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
