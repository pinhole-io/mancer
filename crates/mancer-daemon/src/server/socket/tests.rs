use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixListener;
use std::path::PathBuf;

use super::bind_socket;

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Result<Self, String> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|error| error.to_string())?
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "mancer-bind-{label}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
        Ok(Self(dir))
    }

    fn socket(&self) -> PathBuf {
        self.0.join("mancerd.sock")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_live_socket_is_left_in_place() -> Result<(), String> {
    let dir = TempDir::new("live")?;
    let path = dir.socket();
    let listener = UnixListener::bind(&path).map_err(|error| error.to_string())?;
    let before = std::fs::symlink_metadata(&path)
        .map_err(|error| error.to_string())?
        .ino();
    let error = bind_socket(&path).err().ok_or("live socket was replaced")?;
    if !error.to_string().contains("already listening") {
        return Err(error.to_string());
    }
    let after = std::fs::symlink_metadata(&path)
        .map_err(|error| error.to_string())?
        .ino();
    if before != after {
        return Err("the live socket inode changed".to_string());
    }
    drop(listener);
    Ok(())
}

#[test]
fn a_stale_socket_is_replaced() -> Result<(), String> {
    let dir = TempDir::new("stale")?;
    let path = dir.socket();
    let listener = UnixListener::bind(&path).map_err(|error| error.to_string())?;
    drop(listener);
    if !path.exists() {
        return Err("the stale socket file is missing".to_string());
    }
    let bound = bind_socket(&path).map_err(|error| error.to_string())?;
    std::os::unix::net::UnixStream::connect(&path).map_err(|error| error.to_string())?;
    drop(bound);
    Ok(())
}
