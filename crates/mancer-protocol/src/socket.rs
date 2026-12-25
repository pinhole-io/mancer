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

/// First line a session proxy sends. The folder is the thread directory.
pub const MCP_FOLDER_PREFIX: &str = "MANCER-FOLDER ";

/// Encode the thread folder for one MCP connection.
///
/// The folder must be an absolute host path. A relative folder is omitted.
#[must_use]
pub fn mcp_folder_line(folder: &Path) -> Option<String> {
    let text = folder.to_str()?;
    if !crate::valid_host_folder(text) {
        return None;
    }
    Some(format!("{MCP_FOLDER_PREFIX}{text}\n"))
}

/// Read a thread folder from the first MCP connection line.
#[must_use]
pub fn parse_mcp_folder_line(line: &str) -> Option<PathBuf> {
    let folder = line
        .strip_prefix(MCP_FOLDER_PREFIX)?
        .trim_end_matches(['\r', '\n']);
    if !crate::valid_host_folder(folder) {
        return None;
    }
    Some(PathBuf::from(folder))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_line_round_trips_an_absolute_path() -> Result<(), String> {
        let line = mcp_folder_line(Path::new("/home/nick/Documents/test3"))
            .ok_or_else(|| "the folder line was omitted".to_string())?;
        assert_eq!(
            parse_mcp_folder_line(&line).as_deref(),
            Some(Path::new("/home/nick/Documents/test3"))
        );
        assert!(parse_mcp_folder_line("MANCER-FOLDER relative").is_none());
        assert!(mcp_folder_line(Path::new("relative")).is_none());
        Ok(())
    }
}
