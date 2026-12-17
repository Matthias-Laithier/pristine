use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::services::native_tools::downloader::{ARTIFACT_LIMIT_IN_BYTES, NativeToolUnavailable, download};
use crate::services::native_tools::processes::run_process;

pub const DOWNLOAD_TIMEOUT_IN_SECONDS: u64 = 60;
pub const SOCKET_TIMEOUT_IN_SECONDS: u64 = 10;
pub const PRIVATE_MODE: u32 = 0o700;
const CACHE_FAILURE: &str = "native tool lookup or cache failed; repair PATH or remove private cache and retry";
static TEMPORARY_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseArtifact {
    pub system: String,
    pub machine: String,
    pub url: String,
    pub sha256: String,
}

impl ReleaseArtifact {
    pub fn new(
        system: impl Into<String>,
        machine: impl Into<String>,
        url: impl Into<String>,
        sha256: impl Into<String>,
    ) -> Self {
        Self {
            system: system.into(),
            machine: machine.into(),
            url: url.into(),
            sha256: sha256.into(),
        }
    }
}

fn cache_failure() -> NativeToolUnavailable {
    NativeToolUnavailable(CACHE_FAILURE.to_string())
}

fn digest(payload: &[u8]) -> String {
    format!("{:x}", Sha256::digest(payload))
}

pub fn download_artifact(url: &str) -> Result<Vec<u8>, NativeToolUnavailable> {
    download(
        url,
        Duration::from_secs(SOCKET_TIMEOUT_IN_SECONDS),
        Duration::from_secs(DOWNLOAD_TIMEOUT_IN_SECONDS),
    )
}

fn downloaded_executable(artifact: &ReleaseArtifact, payload: &[u8]) -> Result<Vec<u8>, NativeToolUnavailable> {
    if payload.len() > ARTIFACT_LIMIT_IN_BYTES || digest(payload) != artifact.sha256 {
        return Err(NativeToolUnavailable(
            "native tool release checksum failed; retry from the official release".to_string(),
        ));
    }
    Ok(payload.to_vec())
}

#[cfg(unix)]
fn current_uid() -> Option<u32> {
    static UID: OnceLock<Option<u32>> = OnceLock::new();
    *UID.get_or_init(|| {
        let result = run_process(&["/usr/bin/id", "-u"], Path::new("/"), 5.0, 64);
        if result.problem.is_some() || result.returncode != Some(0) {
            return None;
        }
        std::str::from_utf8(&result.stdout).ok()?.trim().parse().ok()
    })
}

#[cfg(unix)]
fn owned_directory(path: &Path, private: bool) -> Result<(), NativeToolUnavailable> {
    use std::os::unix::fs::MetadataExt;

    let metadata = fs::symlink_metadata(path).map_err(|_| cache_failure())?;
    let mode = metadata.mode() & 0o777;
    if !metadata.file_type().is_dir() {
        return Err(cache_failure());
    }
    if current_uid() != Some(metadata.uid())
        || mode & 0o022 != 0
        || (private && mode != PRIVATE_MODE)
        || (!private && metadata.file_type().is_symlink())
    {
        return Err(NativeToolUnavailable(
            "native tool cache must be owned and private; repair its permissions and retry".to_string(),
        ));
    }
    Ok(())
}

#[cfg(not(unix))]
fn owned_directory(_path: &Path, _private: bool) -> Result<(), NativeToolUnavailable> {
    Err(cache_failure())
}

#[cfg(unix)]
fn create_cache_directory(root: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().mode(PRIVATE_MODE).create(root)
}

#[cfg(not(unix))]
fn create_cache_directory(root: &Path) -> std::io::Result<()> {
    fs::create_dir(root)
}

fn cache_directory(root: &Path) -> Result<(), NativeToolUnavailable> {
    let parent = root.parent().ok_or_else(cache_failure)?;
    owned_directory(parent, false)?;
    match create_cache_directory(root) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(_) => return Err(cache_failure()),
    }
    owned_directory(root, true)
}

fn verified_cache(root: &Path, expected: &str) -> Result<bool, NativeToolUnavailable> {
    let path = root.join(expected);
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(_) => return Err(cache_failure()),
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.mode() != 0o100000 | PRIVATE_MODE || current_uid() != Some(metadata.uid()) {
            return Err(NativeToolUnavailable(
                "native tool cache entry is unsafe; remove the private cache and retry".to_string(),
            ));
        }
    }
    #[cfg(not(unix))]
    if !metadata.file_type().is_file() {
        return Err(NativeToolUnavailable(
            "native tool cache entry is unsafe; remove the private cache and retry".to_string(),
        ));
    }
    let file = fs::File::open(path).map_err(|_| cache_failure())?;
    let mut payload = Vec::new();
    file.take(ARTIFACT_LIMIT_IN_BYTES as u64 + 1)
        .read_to_end(&mut payload)
        .map_err(|_| cache_failure())?;
    if digest(&payload) != expected {
        return Err(NativeToolUnavailable(
            "native tool cache is corrupt; remove the private cache and retry".to_string(),
        ));
    }
    Ok(true)
}

#[cfg(unix)]
fn temporary_file(root: &Path, name: &str) -> Result<fs::File, NativeToolUnavailable> {
    use std::os::unix::fs::OpenOptionsExt;
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(PRIVATE_MODE)
        .open(root.join(name))
        .map_err(|_| cache_failure())
}

#[cfg(not(unix))]
fn temporary_file(root: &Path, name: &str) -> Result<fs::File, NativeToolUnavailable> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(root.join(name))
        .map_err(|_| cache_failure())
}

fn place_executable(root: &Path, expected: &str, payload: &[u8]) -> Result<(), NativeToolUnavailable> {
    if payload.is_empty() || digest(payload) != expected {
        return Err(NativeToolUnavailable(
            "native tool executable checksum failed; retry from the official release".to_string(),
        ));
    }
    let identifier = TEMPORARY_ID.fetch_add(1, Ordering::Relaxed);
    let name = format!(".download-{:08x}{:024x}", std::process::id(), identifier);
    let temporary = root.join(&name);
    let result = (|| {
        let mut file = temporary_file(root, &name)?;
        file.write_all(payload).map_err(|_| cache_failure())?;
        file.sync_all().map_err(|_| cache_failure())?;
        match fs::hard_link(&temporary, root.join(expected)) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => return Err(cache_failure()),
        }
        Ok(())
    })();
    let _ = fs::remove_file(temporary);
    result
}

pub fn cached_executable<F>(
    artifact: &ReleaseArtifact,
    root: &Path,
    download: F,
) -> Result<String, NativeToolUnavailable>
where
    F: Fn(&str) -> Result<Vec<u8>, NativeToolUnavailable>,
{
    let valid_pin = artifact.sha256.len() == 64
        && artifact
            .sha256
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
    if !valid_pin {
        return Err(NativeToolUnavailable(
            "native tool executable pin is invalid".to_string(),
        ));
    }
    cache_directory(root)?;
    if verified_cache(root, &artifact.sha256)? {
        return Ok(root.join(&artifact.sha256).to_string_lossy().into_owned());
    }
    let payload = download(&artifact.url)?;
    let payload = downloaded_executable(artifact, &payload)?;
    place_executable(root, &artifact.sha256, &payload)?;
    if !verified_cache(root, &artifact.sha256)? {
        return Err(NativeToolUnavailable(
            "native tool cache changed concurrently; retry".to_string(),
        ));
    }
    Ok(root.join(&artifact.sha256).to_string_lossy().into_owned())
}
