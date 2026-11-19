use std::fs;
use std::os::unix::fs::FileTypeExt;
use std::path::{Path, PathBuf};

use crate::error::ProtocolError;

pub const MAX_FRAME_BYTES: usize = 1024 * 1024;

pub fn default_socket_dir() -> PathBuf {
    if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR")
        && !runtime.is_empty()
    {
        return PathBuf::from(runtime).join("mancer");
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join(".mancer")
}

pub fn default_socket_path() -> PathBuf {
    default_socket_dir().join("mancerd.sock")
}

/// MCP socket beside the session socket. The same directory keeps the same owner.
pub fn mcp_socket_path(session_socket: &Path) -> PathBuf {
    let parent = session_socket
        .parent()
        .filter(|path| !path.as_os_str().is_empty());
    parent.unwrap_or_else(|| Path::new(".")).join("mcp.sock")
}

/// Remove a leftover socket. A regular file or a symlink stays in place.
pub fn replace_socket(path: &Path) -> Result<(), ProtocolError> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_socket() => {
            fs::remove_file(path).map_err(|source| ProtocolError::Io {
                path: path.to_path_buf(),
                source,
            })
        }
        Ok(_) => Err(ProtocolError::Message(format!(
            "{} is not a socket",
            path.display()
        ))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(ProtocolError::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

pub fn prepare_socket_dir(dir: &Path) -> Result<(), ProtocolError> {
    fs::create_dir_all(dir).map_err(|source| ProtocolError::Io {
        path: dir.to_path_buf(),
        source,
    })?;
    set_mode(dir, 0o700)?;
    Ok(())
}

pub(crate) fn set_mode(path: &Path, mode: u32) -> Result<(), ProtocolError> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).map_err(|source| {
        ProtocolError::Io {
            path: path.to_path_buf(),
            source,
        }
    })
}
