//! Workspace files for the open thread folder.
//!
//! Every path is resolved under that folder. A symlink that leaves the folder is refused.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use mancer_protocol::{FsEntry, FsEntryKind, FsFile, FsListing, FsWritten, MAX_FS_BYTES};

const LIST_CAP: usize = 2_000;

pub(crate) enum FsOp {
    List(String),
    Read(String),
    Write {
        path: String,
        text: String,
        expected_version: Option<String>,
    },
}

pub(crate) fn run(root: &Path, op: FsOp) -> Result<serde_json::Value, String> {
    let value = match op {
        FsOp::List(path) => serde_json::to_value(list(root, &path)?),
        FsOp::Read(path) => serde_json::to_value(read(root, &path)?),
        FsOp::Write {
            path,
            text,
            expected_version,
        } => serde_json::to_value(write(root, &path, &text, expected_version.as_deref())?),
    };
    value.map_err(|error| error.to_string())
}

fn list(root: &Path, rel: &str) -> Result<FsListing, String> {
    let root = canonical_root(root)?;
    let dir = resolve(&root, rel, true)?;
    if !dir.is_dir() {
        return Err("the path is not a directory".to_string());
    }
    let mut entries = Vec::new();
    let read = fs::read_dir(&dir).map_err(|_| "the directory cannot be read".to_string())?;
    for item in read.flatten() {
        if entries.len() >= LIST_CAP {
            break;
        }
        let name = item.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if name.contains('\0') || matches!(name, ".git" | "target" | "node_modules") {
            continue;
        }
        let child_rel = if rel.is_empty() {
            name.to_string()
        } else {
            format!("{rel}/{name}")
        };
        let Ok(path) = resolve(&root, &child_rel, true) else {
            continue;
        };
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(_) => continue,
        };
        let kind = if path.is_dir() {
            FsEntryKind::Dir
        } else if path.is_file() {
            FsEntryKind::File
        } else {
            continue;
        };
        entries.push(FsEntry {
            name: name.to_string(),
            path: child_rel,
            kind,
            size: meta.len(),
        });
    }
    entries.sort_by(|left, right| {
        let left_dir = left.kind == FsEntryKind::Dir;
        let right_dir = right.kind == FsEntryKind::Dir;
        right_dir
            .cmp(&left_dir)
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
    });
    Ok(FsListing {
        root: root.display().to_string(),
        path: rel.to_string(),
        entries,
    })
}

fn read(root: &Path, rel: &str) -> Result<FsFile, String> {
    if rel.is_empty() {
        return Err("invalid workspace path".to_string());
    }
    let root = canonical_root(root)?;
    let path = resolve(&root, rel, true)?;
    if !path.is_file() {
        return Err("the path is not a file".to_string());
    }
    let meta = fs::metadata(&path).map_err(|_| "the file cannot be read".to_string())?;
    if meta.len() > MAX_FS_BYTES as u64 {
        return Err("the file is too large".to_string());
    }
    let bytes = fs::read(&path).map_err(|_| "the file cannot be read".to_string())?;
    if bytes.contains(&0) {
        return Err("the file is not text".to_string());
    }
    let text = String::from_utf8(bytes).map_err(|_| "the file is not text".to_string())?;
    Ok(FsFile {
        path: rel.to_string(),
        text,
        version: version_of(&meta),
    })
}

fn write(root: &Path, rel: &str, text: &str, expected: Option<&str>) -> Result<FsWritten, String> {
    if rel.is_empty() || text.len() > MAX_FS_BYTES || text.contains('\0') {
        return Err("the file is too large".to_string());
    }
    let root = canonical_root(root)?;
    let path = resolve(&root, rel, false)?;
    if path.is_dir() {
        return Err("the path is a directory".to_string());
    }
    if let Some(expected) = expected {
        let current = fs::metadata(&path).ok().map(|meta| version_of(&meta));
        if current.as_deref() != Some(expected) {
            return Err("the file changed".to_string());
        }
    }
    let parent = path
        .parent()
        .ok_or_else(|| "invalid workspace path".to_string())?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let temp = parent.join(format!(".mancer-write-{}-{stamp}.tmp", std::process::id()));
    let write_temp: Result<(), String> = (|| {
        let mut file = File::create(&temp).map_err(|_| "the file cannot be written".to_string())?;
        file.write_all(text.as_bytes())
            .map_err(|_| "the file cannot be written".to_string())?;
        file.sync_all()
            .map_err(|_| "the file cannot be written".to_string())?;
        fs::rename(&temp, &path).map_err(|_| "the file cannot be written".to_string())?;
        Ok(())
    })();
    if write_temp.is_err() {
        let _ = fs::remove_file(&temp);
    }
    write_temp?;
    let meta = fs::metadata(&path).map_err(|_| "the file cannot be written".to_string())?;
    Ok(FsWritten {
        path: rel.to_string(),
        version: version_of(&meta),
    })
}

fn canonical_root(root: &Path) -> Result<PathBuf, String> {
    let root = fs::canonicalize(root).map_err(|_| "the folder is missing".to_string())?;
    if !root.is_dir() {
        return Err("the folder is not a directory".to_string());
    }
    Ok(root)
}

/// Walk each segment. A symlink is followed only when its target stays inside `root`.
fn resolve(root: &Path, rel: &str, must_exist: bool) -> Result<PathBuf, String> {
    if !mancer_protocol::valid_workspace_path(rel) {
        return Err("invalid workspace path".to_string());
    }
    let mut current = root.to_path_buf();
    if rel.is_empty() {
        return Ok(current);
    }
    let parts: Vec<&str> = rel.split('/').filter(|part| !part.is_empty()).collect();
    for (index, part) in parts.iter().enumerate() {
        current.push(part);
        let last = index + 1 == parts.len();
        match fs::symlink_metadata(&current) {
            Ok(meta) if meta.file_type().is_symlink() => {
                let target = fs::canonicalize(&current)
                    .map_err(|_| "the path leaves the folder".to_string())?;
                if !target.starts_with(root) {
                    return Err("the path leaves the folder".to_string());
                }
                current = target;
            }
            Ok(_) => {}
            Err(_) if last && !must_exist => {
                let parent = current
                    .parent()
                    .ok_or_else(|| "invalid workspace path".to_string())?;
                let parent =
                    fs::canonicalize(parent).map_err(|_| "the folder is missing".to_string())?;
                if !parent.starts_with(root) || !parent.is_dir() {
                    return Err("the path leaves the folder".to_string());
                }
                return Ok(parent.join(part));
            }
            Err(_) => return Err("the path is missing".to_string()),
        }
    }
    if !current.starts_with(root) {
        return Err("the path leaves the folder".to_string());
    }
    Ok(current)
}

fn version_of(meta: &fs::Metadata) -> String {
    let (secs, nanos) = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| (duration.as_secs(), duration.subsec_nanos()))
        .unwrap_or((0, 0));
    format!("{secs}:{nanos}:{}", meta.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch() -> Result<PathBuf, String> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!("mancer-fs-{}-{nanos}", std::process::id()));
        fs::create_dir_all(path.join("src")).map_err(|error| error.to_string())?;
        Ok(path)
    }

    #[test]
    fn a_parent_path_and_a_symlink_stay_inside_the_folder() -> Result<(), String> {
        let root = scratch()?;
        let outside = scratch()?;
        fs::write(outside.join("secret.txt"), "nope").map_err(|error| error.to_string())?;
        std::os::unix::fs::symlink(outside.join("secret.txt"), root.join("leak"))
            .map_err(|error| error.to_string())?;
        let listed = list(&root, "")?;
        assert!(listed.entries.iter().any(|entry| entry.name == "src"));
        assert!(read(&root, "../secret").is_err());
        assert!(read(&root, "leak").is_err());
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&outside);
        Ok(())
    }

    #[test]
    fn a_write_is_atomic_and_a_stale_version_is_refused() -> Result<(), String> {
        let root = scratch()?;
        fs::write(root.join("src/main.rs"), "one").map_err(|error| error.to_string())?;
        let first = read(&root, "src/main.rs")?;
        assert_eq!(first.text, "one");
        let written = write(&root, "src/main.rs", "two", Some(&first.version))?;
        assert_eq!(read(&root, "src/main.rs")?.text, "two");
        let stale = write(&root, "src/main.rs", "three", Some(&first.version));
        assert!(stale.is_err());
        assert_eq!(read(&root, "src/main.rs")?.text, "two");
        assert!(!written.version.is_empty());
        fs::write(root.join("src/bin.dat"), [0, 1, 2]).map_err(|error| error.to_string())?;
        assert!(read(&root, "src/bin.dat").is_err());
        let _ = fs::remove_dir_all(&root);
        Ok(())
    }
}
