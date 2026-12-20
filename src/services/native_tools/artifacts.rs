use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use sha2::{Digest, Sha256};

pub use crate::services::native_tools::cache::PRIVATE_MODE;
#[cfg(unix)]
use crate::services::native_tools::cache::current_uid;
use crate::services::native_tools::cache::{cache_directory, cache_failure};
use crate::services::native_tools::downloader::{
    ARTIFACT_LIMIT_IN_BYTES, NativeToolUnavailable, download, unavailable,
};

pub const DOWNLOAD_TIMEOUT_IN_SECONDS: u64 = 60;
pub const SOCKET_TIMEOUT_IN_SECONDS: u64 = 10;
const UNSAFE_ENTRY: &str = "native tool cache entry is unsafe; remove the private cache and retry";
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

fn create_staging_file(temp_path: &Path) -> Result<fs::File, NativeToolUnavailable> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(PRIVATE_MODE);
    }
    options.open(temp_path).map_err(|_| cache_failure())
}

fn write_and_link(
    mut file: fs::File,
    temp_path: &Path,
    target_path: &Path,
    payload: &[u8],
) -> Result<(), NativeToolUnavailable> {
    file.write_all(payload).map_err(|_| cache_failure())?;
    file.sync_all().map_err(|_| cache_failure())?;
    match fs::hard_link(temp_path, target_path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(_) => Err(cache_failure()),
    }
}

fn place_executable(root: &Path, expected: &str, payload: &[u8]) -> Result<(), NativeToolUnavailable> {
    if payload.is_empty() || payload.len() > ARTIFACT_LIMIT_IN_BYTES || digest(payload) != expected {
        return Err(unavailable(
            "native tool release checksum failed; retry from the official release",
        ));
    }
    let identifier = TEMPORARY_ID.fetch_add(1, Ordering::Relaxed);
    let temp_path = root.join(format!(".download-{:08x}{:024x}", std::process::id(), identifier));
    let file = create_staging_file(&temp_path)?;
    let result = write_and_link(file, &temp_path, &root.join(expected), payload);
    match (result, fs::remove_file(&temp_path)) {
        (Ok(()), Ok(())) => Ok(()),
        (Ok(()), Err(error)) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        (Ok(()), Err(_)) => Err(cache_failure()),
        (Err(error), _) => Err(error),
    }
}

fn validate_pin(artifact: &ReleaseArtifact) -> Result<(), NativeToolUnavailable> {
    let hex = |byte: u8| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte);
    (artifact.sha256.len() == 64 && artifact.sha256.bytes().all(hex))
        .then_some(())
        .ok_or_else(|| unavailable("native tool executable pin is invalid"))
}

fn read_payload(path: &Path) -> Result<Vec<u8>, NativeToolUnavailable> {
    let file = fs::File::open(path).map_err(|_| cache_failure())?;
    let mut payload = Vec::new();
    file.take(ARTIFACT_LIMIT_IN_BYTES as u64 + 1)
        .read_to_end(&mut payload)
        .map_err(|_| cache_failure())?;
    Ok(payload)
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
            return Err(unavailable(UNSAFE_ENTRY));
        }
    }
    #[cfg(not(unix))]
    if !metadata.file_type().is_file() {
        return Err(unavailable(UNSAFE_ENTRY));
    }
    if digest(&read_payload(&path)?) != expected {
        return Err(unavailable(
            "native tool cache is corrupt; remove the private cache and retry",
        ));
    }
    Ok(true)
}

pub fn cached_executable<F>(
    artifact: &ReleaseArtifact,
    root: &Path,
    download: F,
) -> Result<String, NativeToolUnavailable>
where
    F: Fn(&str) -> Result<Vec<u8>, NativeToolUnavailable>,
{
    validate_pin(artifact)?;
    cache_directory(root)?;
    let path = root.join(&artifact.sha256).to_string_lossy().into_owned();
    if verified_cache(root, &artifact.sha256)? {
        return Ok(path);
    }
    let payload = download(&artifact.url)?;
    place_executable(root, &artifact.sha256, &payload)?;
    if !verified_cache(root, &artifact.sha256)? {
        return Err(unavailable("native tool cache changed concurrently; retry"));
    }
    Ok(path)
}
