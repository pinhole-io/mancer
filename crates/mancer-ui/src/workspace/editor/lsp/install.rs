//! Download, check, and unpack a pinned language server release.

use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use flate2::read::GzDecoder;
use sha2::{Digest as _, Sha256};

use super::catalog::{Format, Release};

const MAX_REDIRECTS: usize = 5;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const READ_TIMEOUT: Duration = Duration::from_secs(30);
const TOTAL_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const MAX_UNPACKED_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_ENTRIES: usize = 10_000;

/// Why an install failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InstallError {
    NoDataFolder,
    Download,
    TooLarge,
    HashMismatch,
    BadArchive,
    Disk,
}

impl InstallError {
    pub(crate) fn reason(self) -> &'static str {
        match self {
            Self::NoDataFolder => "no data folder",
            Self::Download => "download failed",
            Self::TooLarge => "download too large",
            Self::HashMismatch => "download did not match its checksum",
            Self::BadArchive => "archive could not be unpacked",
            Self::Disk => "could not write to disk",
        }
    }
}

fn disk(_: io::Error) -> InstallError {
    InstallError::Disk
}

fn bad<E>(_: E) -> InstallError {
    InstallError::BadArchive
}

/// The folder that holds downloaded servers.
pub(crate) fn servers_dir() -> Option<PathBuf> {
    let absolute = |name: &str| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute())
    };
    let data = absolute("XDG_DATA_HOME")
        .or_else(|| absolute("HOME").map(|home| home.join(".local/share")))?;
    Some(data.join("mancer").join("servers"))
}

/// Download and install `release` under `root`. `progress` counts received bytes.
/// This blocks, so call it off the main thread.
pub(crate) fn install(
    release: &Release,
    root: &Path,
    progress: &AtomicU64,
) -> Result<(), InstallError> {
    let target = release.dir(root);
    if target.join(release.binary).is_file() {
        return Ok(());
    }
    let parent = target.parent().ok_or(InstallError::NoDataFolder)?;
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent)
        .map_err(disk)?;
    let work = Scratch::new(parent)?;
    let archive = work.0.join("download");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| InstallError::Download)?;
    runtime.block_on(download(release, &archive, progress))?;
    drop(runtime);
    unpack_into(release, &archive, &work.0.join("unpacked"), &target)
}

/// A temporary folder that is removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(parent: &Path) -> Result<Self, InstallError> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let name = format!(
            ".install-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let dir = parent.join(name);
        DirBuilder::new().mode(0o700).create(&dir).map_err(disk)?;
        Ok(Self(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Bytes received so far, bounded by the pinned size.
struct Received<'a> {
    release: &'a Release,
    hash: Sha256,
    bytes: u64,
    out: File,
}

impl Received<'_> {
    fn push(&mut self, chunk: &[u8]) -> Result<(), InstallError> {
        self.bytes += chunk.len() as u64;
        if self.bytes > self.release.size {
            return Err(InstallError::TooLarge);
        }
        self.hash.update(chunk);
        self.out.write_all(chunk).map_err(disk)
    }

    fn finish(self) -> Result<(), InstallError> {
        let digest: String = self
            .hash
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        if self.bytes != self.release.size || digest != self.release.sha256 {
            return Err(InstallError::HashMismatch);
        }
        self.out.sync_all().map_err(disk)
    }
}

async fn download(
    release: &Release,
    archive: &Path,
    progress: &AtomicU64,
) -> Result<(), InstallError> {
    let failed = |_: reqwest::Error| InstallError::Download;
    let client = reqwest::Client::builder()
        .user_agent("mancer")
        .https_only(true)
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(READ_TIMEOUT)
        .timeout(TOTAL_TIMEOUT)
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() > MAX_REDIRECTS || attempt.url().scheme() != "https" {
                attempt.error("redirect refused")
            } else {
                attempt.follow()
            }
        }))
        .build()
        .map_err(failed)?;
    let mut response = client
        .get(release.url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(failed)?;
    if response
        .content_length()
        .is_some_and(|length| length > release.size)
    {
        return Err(InstallError::TooLarge);
    }
    let mut received = Received {
        release,
        hash: Sha256::new(),
        bytes: 0,
        out: create(archive, 0o600)?,
    };
    while let Some(chunk) = response.chunk().await.map_err(failed)? {
        received.push(&chunk)?;
        progress.store(received.bytes, Ordering::Relaxed);
    }
    received.finish()
}

fn create(path: &Path, mode: u32) -> Result<File, InstallError> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(path)
        .map_err(disk)
}

fn unpack_into(
    release: &Release,
    archive: &Path,
    unpacked: &Path,
    target: &Path,
) -> Result<(), InstallError> {
    DirBuilder::new()
        .mode(0o700)
        .create(unpacked)
        .map_err(disk)?;
    let mut unpacker = Unpacker {
        root: unpacked,
        left: MAX_UNPACKED_BYTES,
        entries: 0,
    };
    let file = File::open(archive).map_err(disk)?;
    match release.format {
        Format::Gz => unpacker.file(Path::new(release.binary), GzDecoder::new(file))?,
        Format::TarGz => unpacker.tar(GzDecoder::new(file))?,
        Format::Zip => unpacker.zip(file)?,
    }
    let binary = unpacked.join(release.binary);
    if !binary.symlink_metadata().is_ok_and(|meta| meta.is_file()) {
        return Err(InstallError::BadArchive);
    }
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).map_err(disk)?;
    if target.exists() {
        fs::remove_dir_all(target).map_err(disk)?;
    }
    fs::rename(unpacked, target).map_err(disk)
}

struct Unpacker<'a> {
    root: &'a Path,
    left: u64,
    entries: usize,
}

/// A relative path made only of plain names.
fn safe_path(path: &Path) -> Result<PathBuf, InstallError> {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::Normal(name) => out.push(name),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(InstallError::BadArchive);
            }
        }
    }
    Ok(out)
}

impl Unpacker<'_> {
    fn place(&mut self, path: &Path) -> Result<PathBuf, InstallError> {
        self.entries += 1;
        if self.entries > MAX_ENTRIES {
            return Err(InstallError::BadArchive);
        }
        Ok(self.root.join(safe_path(path)?))
    }

    fn dir(&mut self, path: &Path) -> Result<(), InstallError> {
        let dir = self.place(path)?;
        fs::create_dir_all(dir).map_err(disk)
    }

    fn file(&mut self, path: &Path, input: impl Read) -> Result<(), InstallError> {
        let file = self.place(path)?;
        if file == self.root {
            return Err(InstallError::BadArchive);
        }
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent).map_err(disk)?;
        }
        let mut out = create(&file, 0o600)?;
        let copied = io::copy(&mut input.take(self.left + 1), &mut out).map_err(bad)?;
        self.left = self
            .left
            .checked_sub(copied)
            .ok_or(InstallError::BadArchive)?;
        Ok(())
    }

    fn tar(&mut self, input: impl Read) -> Result<(), InstallError> {
        let mut archive = tar::Archive::new(input);
        for entry in archive.entries().map_err(bad)? {
            let entry = entry.map_err(bad)?;
            let path = entry.path().map_err(bad)?.into_owned();
            match entry.header().entry_type() {
                tar::EntryType::Directory => self.dir(&path)?,
                tar::EntryType::Regular | tar::EntryType::Continuous => self.file(&path, entry)?,
                tar::EntryType::XGlobalHeader => {}
                _ => return Err(InstallError::BadArchive),
            }
        }
        Ok(())
    }

    fn zip(&mut self, input: File) -> Result<(), InstallError> {
        let mut archive = zip::ZipArchive::new(io::BufReader::new(input)).map_err(bad)?;
        for index in 0..archive.len() {
            let entry = archive.by_index(index).map_err(bad)?;
            let name = entry.name().to_string();
            if entry.is_symlink() || name.contains('\\') {
                return Err(InstallError::BadArchive);
            }
            let path = Path::new(&name);
            if entry.is_dir() {
                self.dir(path)?;
            } else {
                self.file(path, entry)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use flate2::Compression;
    use flate2::write::GzEncoder;

    use super::super::catalog::sample;
    use super::*;

    fn temp(name: &str) -> Scratch {
        let dir =
            std::env::temp_dir().join(format!("mancer-install-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }

    fn receive(release: &Release, dir: &Path, bytes: &[u8]) -> Result<(), InstallError> {
        let mut received = Received {
            release,
            hash: Sha256::new(),
            bytes: 0,
            out: File::create(dir.join("download")).map_err(disk)?,
        };
        received.push(bytes)?;
        received.finish()
    }

    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    #[test]
    fn downloads_must_match_the_pinned_size_and_hash() {
        let dir = temp("hash");
        let release = sample(Format::Gz, 3, ABC, "bin");
        assert_eq!(receive(&release, &dir.0, b"abc"), Ok(()));
        assert_eq!(
            receive(&release, &dir.0, b"abd"),
            Err(InstallError::HashMismatch)
        );
        assert_eq!(
            receive(&release, &dir.0, b"ab"),
            Err(InstallError::HashMismatch)
        );
        assert_eq!(
            receive(&release, &dir.0, b"abcd"),
            Err(InstallError::TooLarge)
        );
    }

    fn gzip(bytes: &[u8]) -> Vec<u8> {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(bytes).unwrap();
        encoder.finish().unwrap()
    }

    fn tar_with(name: &str, kind: tar::EntryType) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_old();
        header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
        header.set_entry_type(kind);
        header.set_mode(0o644);
        header.set_size(3);
        header.set_cksum();
        builder.append(&header, &b"abc"[..]).unwrap();
        gzip(&builder.into_inner().unwrap())
    }

    fn zip_with(name: &str) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
        writer
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(b"abc").unwrap();
        writer.finish().unwrap().into_inner()
    }

    fn unpack(name: &str, format: Format, bytes: &[u8]) -> Result<Vec<u8>, InstallError> {
        let dir = temp(name);
        let archive = dir.0.join("archive");
        fs::write(&archive, bytes).map_err(disk)?;
        let release = sample(format, 0, ABC, "pkg/bin");
        let target = dir.0.join("target");
        unpack_into(&release, &archive, &dir.0.join("unpacked"), &target)?;
        let binary = target.join("pkg/bin");
        let mode = binary.metadata().map_err(disk)?.permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        fs::read(binary).map_err(disk)
    }

    #[test]
    fn each_format_unpacks_an_executable() {
        assert_eq!(unpack("gz", Format::Gz, &gzip(b"abc")).unwrap(), b"abc");
        let tar = tar_with("pkg/bin", tar::EntryType::Regular);
        assert_eq!(unpack("tar", Format::TarGz, &tar).unwrap(), b"abc");
        assert_eq!(
            unpack("zip", Format::Zip, &zip_with("pkg/bin")).unwrap(),
            b"abc"
        );
    }

    #[test]
    fn unsafe_archive_entries_are_rejected() {
        for (index, (name, kind)) in [
            ("../bin", tar::EntryType::Regular),
            ("/bin", tar::EntryType::Regular),
            ("pkg/bin", tar::EntryType::Symlink),
            ("pkg/bin", tar::EntryType::Link),
        ]
        .into_iter()
        .enumerate()
        {
            let result = unpack(&format!("bad{index}"), Format::TarGz, &tar_with(name, kind));
            assert_eq!(result, Err(InstallError::BadArchive), "{name}");
        }
        assert_eq!(
            unpack("badzip", Format::Zip, &zip_with("../pkg/bin")),
            Err(InstallError::BadArchive)
        );
    }

    #[test]
    fn unpacked_data_is_limited() {
        let dir = temp("limit");
        let mut unpacker = Unpacker {
            root: &dir.0,
            left: 2,
            entries: 0,
        };
        assert_eq!(
            unpacker.file(Path::new("a"), &b"abc"[..]),
            Err(InstallError::BadArchive)
        );
    }
}
